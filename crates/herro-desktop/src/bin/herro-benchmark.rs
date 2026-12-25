//! Real visible-app benchmark. This binary is a measurement harness, not a product entry point.
//! All launched processes belong to a fresh kill-on-close Job and all profile writes are copies.

#[cfg(not(windows))]
fn main() {
    eprintln!("Herro's real desktop benchmark requires Windows");
    std::process::exit(1);
}

#[cfg(windows)]
mod native {
    use herro_desktop::supervisor::Job;
    use rusqlite::{Connection, OpenFlags, types::ValueRef};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use std::os::windows::process::CommandExt;
    use std::{
        collections::{BTreeMap, HashMap, HashSet},
        fs::{self, File},
        io::{BufWriter, Read, Seek, SeekFrom, Write},
        path::{Path, PathBuf},
        process::{Child, Command, Stdio},
        thread,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };
    use windows::{
        Win32::{
            Foundation::{CloseHandle, FILETIME, HANDLE, HGLOBAL, WAIT_OBJECT_0},
            System::{
                Com::IDataObject,
                DataExchange::{
                    CloseClipboard, GetClipboardData, GetClipboardOwner,
                    GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW,
                },
                Diagnostics::ToolHelp::{
                    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                    TH32CS_SNAPPROCESS,
                },
                Memory::{GlobalLock, GlobalSize, GlobalUnlock},
                Ole::{
                    OleFlushClipboard, OleGetClipboard, OleInitialize, OleSetClipboard,
                    OleUninitialize,
                },
                Threading::{
                    GetActiveProcessorCount, GetCurrentProcess, GetProcessTimes, OpenProcess,
                    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
                    QueryFullProcessImageNameW, WaitForSingleObject,
                },
            },
            UI::WindowsAndMessaging::{
                DispatchMessageW, GetWindowThreadProcessId, MSG, PM_REMOVE, PeekMessageW,
                TranslateMessage,
            },
        },
        core::w,
    };

    const SAMPLE_INTERVAL: Duration = Duration::from_millis(25);
    const DISCOVERY_INTERVAL: Duration = Duration::from_millis(100);
    const STARTUP_LIMIT: Duration = Duration::from_secs(600);
    const CLIP_LIMIT: Duration = Duration::from_secs(180);

    // Documented PROCESS_MEMORY_COUNTERS_EX layout; local binding avoids adding
    // Windows crate features or relinking the production Herro executable.
    #[repr(C)]
    #[derive(Default)]
    struct ProcessMemoryCountersEx {
        cb: u32,
        page_fault_count: u32,
        peak_working_set: usize,
        working_set: usize,
        peak_paged_pool: usize,
        paged_pool: usize,
        peak_nonpaged_pool: usize,
        nonpaged_pool: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
        private_usage: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryPerformanceCounter(value: *mut i64) -> i32;
        fn QueryPerformanceFrequency(value: *mut i64) -> i32;
        fn K32GetProcessMemoryInfo(
            process: *mut std::ffi::c_void,
            counters: *mut ProcessMemoryCountersEx,
            bytes: u32,
        ) -> i32;
    }

    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: each Handle exclusively owns a successful Win32 open/snapshot.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    #[derive(Clone)]
    struct Options {
        project: PathBuf,
        legacy: PathBuf,
        rust_before: Option<PathBuf>,
        rust_reference: Option<PathBuf>,
        template: PathBuf,
        probe: PathBuf,
        sample: PathBuf,
        output: PathBuf,
        runs: usize,
        clips: usize,
        start_session: usize,
        idle_seconds: f64,
        pilot: bool,
        rust_only: bool,
        speech_model: String,
    }

    impl Options {
        fn parse() -> Result<Self, String> {
            let mut values = HashMap::new();
            let mut pilot = false;
            let mut rust_only = false;
            let mut args = std::env::args().skip(1);
            while let Some(key) = args.next() {
                if key == "--pilot" {
                    pilot = true;
                    continue;
                }
                if key == "--rust-only" {
                    rust_only = true;
                    continue;
                }
                if key == "--help" {
                    println!(
                        "herro-benchmark --project-root PATH --legacy-root PATH [--rust-before-root PATH] --profile-template PATH --probe-dir PATH --sample WAV --output JSON_OR_DIR [--runs 6 --clips 5 --idle-seconds 15] [--speech-model bark_pro|bark_pro_int8] [--rust-only] [--pilot]"
                    );
                    std::process::exit(0);
                }
                if ![
                    "--project-root",
                    "--legacy-root",
                    "--rust-before-root",
                    "--rust-reference-root",
                    "--profile-template",
                    "--probe-dir",
                    "--sample",
                    "--output",
                    "--runs",
                    "--clips",
                    "--start-session",
                    "--idle-seconds",
                    "--speech-model",
                ]
                .contains(&key.as_str())
                {
                    return Err(format!("unknown argument: {key}"));
                }
                let value = args
                    .next()
                    .ok_or_else(|| format!("{key} requires a value"))?;
                if values.insert(key.clone(), value).is_some() {
                    return Err(format!("duplicate argument: {key}"));
                }
            }
            let path = |key: &str| -> Result<PathBuf, String> {
                values
                    .get(key)
                    .map(PathBuf::from)
                    .ok_or_else(|| format!("missing {key}"))
            };
            let mut result = Self {
                project: fs::canonicalize(path("--project-root")?).map_err(|e| e.to_string())?,
                legacy: fs::canonicalize(path("--legacy-root")?).map_err(|e| e.to_string())?,
                rust_before: values
                    .get("--rust-before-root")
                    .map(|path| fs::canonicalize(path).map_err(|e| e.to_string()))
                    .transpose()?,
                rust_reference: values
                    .get("--rust-reference-root")
                    .map(|path| fs::canonicalize(path).map_err(|e| e.to_string()))
                    .transpose()?,
                template: fs::canonicalize(path("--profile-template")?)
                    .map_err(|e| e.to_string())?,
                probe: fs::canonicalize(path("--probe-dir")?).map_err(|e| e.to_string())?,
                sample: fs::canonicalize(path("--sample")?).map_err(|e| e.to_string())?,
                output: path("--output")?,
                runs: values
                    .get("--runs")
                    .map_or(Ok(6), |v| v.parse::<usize>())
                    .map_err(|e| e.to_string())?,
                clips: values
                    .get("--clips")
                    .map_or(Ok(5), |v| v.parse::<usize>())
                    .map_err(|e| e.to_string())?,
                start_session: values
                    .get("--start-session")
                    .map_or(Ok(1), |v| v.parse::<usize>())
                    .map_err(|e| e.to_string())?,
                idle_seconds: values
                    .get("--idle-seconds")
                    .map_or(Ok(15.0), |v| v.parse::<f64>())
                    .map_err(|e| e.to_string())?,
                pilot,
                rust_only,
                speech_model: values
                    .get("--speech-model")
                    .cloned()
                    .unwrap_or_else(|| "bark_pro".to_owned()),
            };
            if result.rust_only && result.rust_before.is_none() {
                return Err("--rust-only requires --rust-before-root".into());
            }
            if result.rust_reference.is_some() && !result.rust_only {
                return Err(
                    "--rust-reference-root requires --rust-only and --rust-before-root".into(),
                );
            }
            if !["bark_pro", "bark_pro_int8"].contains(&result.speech_model.as_str()) {
                return Err("--speech-model must be bark_pro or bark_pro_int8".into());
            }
            if result.pilot {
                result.runs = 1;
                result.clips = 2;
                result.idle_seconds = 3.0;
            }
            if result.start_session == 0
                || result.runs == 0
                || result.runs > 20
                || result.clips == 0
                || result.clips > 20
                || !result.idle_seconds.is_finite()
                || !(1.0..=120.0).contains(&result.idle_seconds)
            {
                return Err("runs/clips must be1-20 and idle-seconds1-120".into());
            }
            if result.rust_before.is_some() && !result.pilot && !result.runs.is_multiple_of(6) {
                return Err("three-variant full runs must be a multiple of6 for balanced rotated/reversed ordering; use --pilot for one session per variant".into());
            }
            for file in [
                result.project.join(".venv/Scripts/python.exe"),
                result.project.join("target/release/herro.exe"),
                result.legacy.join("Herro.pyw"),
                result.template.join("herro.db"),
                result.template.join("settings.json"),
                result.probe.join("sitecustomize.py"),
            ] {
                if !file.is_file() {
                    return Err(format!(
                        "required benchmark input is missing: {}",
                        file.display()
                    ));
                }
            }
            for root in [&result.rust_before, &result.rust_reference]
                .into_iter()
                .flatten()
            {
                for relative in [
                    "target/release/herro.exe",
                    "target/release/herro-hook.exe",
                    "herro/ui_client.py",
                    "herro/asr_worker.py",
                ] {
                    if !root.join(relative).is_file() {
                        return Err(format!(
                            "frozen Rust baseline is missing {}",
                            root.join(relative).display()
                        ));
                    }
                }
                if root == &result.project {
                    return Err("--rust-before-root must be a separate frozen project root".into());
                }
            }
            Ok(result)
        }
    }

    fn variant_root<'a>(options: &'a Options, variant: &str) -> Result<&'a Path, String> {
        match variant {
            "python" => Ok(&options.legacy),
            "rust" => Ok(&options.project),
            "rust_before" => options
                .rust_before
                .as_deref()
                .ok_or_else(|| "rust_before variant requires --rust-before-root".to_owned()),
            "rust_reference" => options
                .rust_reference
                .as_deref()
                .ok_or_else(|| "rust_reference requires --rust-reference-root".to_owned()),
            _ => Err(format!("unknown benchmark variant: {variant}")),
        }
    }

    fn variant_labels(options: &Options) -> Vec<&'static str> {
        if options.rust_reference.is_some() {
            vec!["rust_reference", "rust_before", "rust"]
        } else if options.rust_only {
            vec!["rust_before", "rust"]
        } else if options.rust_before.is_some() {
            vec!["python", "rust_before", "rust"]
        } else {
            vec!["python", "rust"]
        }
    }

    fn application_command(
        options: &Options,
        variant: &str,
        profile: &Path,
    ) -> Result<Command, String> {
        let source = variant_root(options, variant)?;
        if variant == "python" {
            let mut command = Command::new(options.project.join(".venv/Scripts/pythonw.exe"));
            command
                .arg("-B")
                .arg(options.legacy.join("Herro.pyw"))
                .current_dir(&options.legacy);
            Ok(command)
        } else {
            let mut command = Command::new(source.join("target/release/herro.exe"));
            command
                .arg("--project-root")
                .arg(source)
                .arg("--profile")
                .arg(profile)
                .current_dir(source);
            Ok(command)
        }
    }

    fn shared_site_packages(project: &Path) -> Result<PathBuf, String> {
        let requested = project.join(".venv/Lib/site-packages");
        let canonical = fs::canonicalize(&requested).map_err(|error| {
            format!(
                "resolve shared Python libraries {}: {error}",
                requested.display()
            )
        })?;
        let spelling = canonical
            .to_str()
            .ok_or("shared Python library path is not Unicode")?;
        // Give every interpreter the same ordinary Windows spelling, including
        // those launched through a frozen snapshot's .venv junction. Importing
        // identical libraries through that alias adds seconds on this host.
        Ok(if let Some(unc) = spelling.strip_prefix(r"\\?\UNC\") {
            PathBuf::from(format!(r"\\{unc}"))
        } else {
            PathBuf::from(spelling.strip_prefix(r"\\?\").unwrap_or(spelling))
        })
    }

    fn application_python_path(
        options: &Options,
        variant: &str,
        libraries: &Path,
    ) -> Result<std::ffi::OsString, String> {
        // Keep the observer and selected historical/current application first.
        // Only third-party libraries share a canonical import location.
        std::env::join_paths([
            options.probe.as_path(),
            variant_root(options, variant)?,
            libraries,
        ])
        .map_err(|error| format!("construct common Python library path: {error}"))
    }

    fn source_hashes(
        root: &Path,
        directory: &Path,
        result: &mut BTreeMap<String, String>,
    ) -> Result<(), String> {
        for entry in fs::read_dir(directory)
            .map_err(|e| format!("read source directory {}: {e}", directory.display()))?
        {
            let entry = entry.map_err(|e| e.to_string())?;
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            let path = entry.path();
            if kind.is_dir() {
                source_hashes(root, &path, result)?;
            } else if kind.is_file()
                && path
                    .extension()
                    .is_some_and(|extension| extension == "py" || extension == "rs")
            {
                let relative = path
                    .strip_prefix(root)
                    .map_err(|e| e.to_string())?
                    .to_string_lossy()
                    .replace('\\', "/");
                result.insert(relative, sha_file(&path)?);
            }
        }
        Ok(())
    }

    fn variant_manifest(options: &Options, variant: &str) -> Result<Value, String> {
        let root = variant_root(options, variant)?;
        let mut sources = BTreeMap::new();
        source_hashes(root, &root.join("herro"), &mut sources)?;
        if variant != "python" {
            source_hashes(root, &root.join("crates"), &mut sources)?;
        }
        let executable = if variant == "python" {
            options.project.join(".venv/Scripts/pythonw.exe")
        } else {
            root.join("target/release/herro.exe")
        };
        let hook = if variant == "python" {
            Value::Null
        } else {
            let path = root.join("target/release/herro-hook.exe");
            json!({"path":path,"sha256":sha_file(&path)?})
        };
        Ok(
            json!({"variant":variant,"project_root":root,"executable":{"path":executable,"sha256":sha_file(&executable)?},"hook_executable":hook,
            "launcher":if variant=="python"{let path=root.join("Herro.pyw");Some(json!({"path":path,"sha256":sha_file(&path)?}))}else{None},"source_sha256":sources}),
        )
    }

    fn frozen_identity(options: &Options) -> Result<Value, String> {
        let mut variants = BTreeMap::new();
        for variant in variant_labels(options) {
            variants.insert(variant, variant_manifest(options, variant)?);
        }
        Ok(
            json!({"variants":variants,"shared_python_site_packages":shared_site_packages(&options.project)?,"python_path_order":"probe; selected application source; canonical shared site-packages; interpreter defaults","probe":{"sitecustomize.py":sha_file(&options.probe.join("sitecustomize.py"))?,"editor.py":sha_file(&options.probe.join("editor.py"))?},"sample_sha256":sha_file(&options.sample)?}),
        )
    }

    fn frequency() -> Result<u64, String> {
        let mut value = 0_i64;
        // SAFETY: writable i64 pointer matches QueryPerformanceFrequency.
        if unsafe { QueryPerformanceFrequency(&mut value) } == 0 || value <= 0 {
            return Err("QueryPerformanceFrequency failed".into());
        }
        Ok(value as u64)
    }
    fn qpc_ns(freq: u64) -> Result<u64, String> {
        let mut ticks = 0_i64;
        // SAFETY: writable i64 pointer matches QueryPerformanceCounter.
        if unsafe { QueryPerformanceCounter(&mut ticks) } == 0 || ticks < 0 {
            return Err("QueryPerformanceCounter failed".into());
        }
        // Use u128 before multiplication: long machine uptime must not overflow.
        u64::try_from((ticks as u128) * 1_000_000_000_u128 / u128::from(freq))
            .map_err(|_| "QPC timestamp exceeds u64".into())
    }
    fn ft(value: FILETIME) -> u64 {
        (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime)
    }
    fn times(handle: HANDLE) -> Result<(u64, u64, u64, u64), String> {
        let (mut created, mut exited, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        // SAFETY: handle is retained and the four output structures are writable.
        unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) }
            .map_err(|e| format!("GetProcessTimes: {e}"))?;
        Ok((ft(created), ft(exited), ft(kernel), ft(user)))
    }
    fn memory(handle: HANDLE) -> Result<(u64, u64), String> {
        let mut value = ProcessMemoryCountersEx {
            cb: std::mem::size_of::<ProcessMemoryCountersEx>() as u32,
            ..Default::default()
        };
        // SAFETY: repr(C) layout and cb follow documented PROCESS_MEMORY_COUNTERS_EX.
        if unsafe {
            K32GetProcessMemoryInfo(
                handle.0,
                &mut value,
                std::mem::size_of::<ProcessMemoryCountersEx>() as u32,
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok((value.private_usage as u64, value.working_set as u64))
    }
    fn sha_file(path: &Path) -> Result<String, String> {
        let mut file =
            File::open(path).map_err(|e| format!("open hash input {}: {e}", path.display()))?;
        let mut hash = Sha256::new();
        let mut bytes = [0_u8; 65536];
        loop {
            let n = file.read(&mut bytes).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            hash.update(&bytes[..n]);
        }
        Ok(format!("{:x}", hash.finalize()))
    }
    fn write_json(path: &Path, value: &Value) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
        let temporary = path.with_extension("json.tmp");
        fs::write(&temporary, bytes).map_err(|e| format!("write {}: {e}", temporary.display()))?;
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match fs::rename(&temporary, path) {
                Ok(()) => return Ok(()),
                Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
                Err(e) => return Err(format!("replace {}: {e}", path.display())),
            }
        }
    }
    fn pump_messages() {
        // SAFETY: pump only this benchmark STA's queue, including OLE callbacks.
        unsafe {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    struct Process {
        handle: Handle,
        pid: u32,
        created: u64,
        first_seen: u64,
        name: String,
        path: String,
        parent: Option<u32>,
        last_kernel: u64,
        last_user: u64,
        exit_seen: Option<u64>,
        errors: Vec<String>,
    }
    struct Collector {
        records: Vec<Process>,
        by_pid: HashMap<u32, usize>,
        metadata: HashMap<u32, (u32, String)>,
        last_metadata: Instant,
        root_pid: u32,
        frequency: u64,
        samples: Vec<Value>,
        raw: BufWriter<File>,
        discovery_errors: Vec<Value>,
    }
    impl Collector {
        fn new(
            root_pid: u32,
            frequency: u64,
            raw_path: &Path,
            launch_ns: u64,
        ) -> Result<Self, String> {
            let mut result = Self {
                records: Vec::new(),
                by_pid: HashMap::new(),
                metadata: HashMap::new(),
                last_metadata: Instant::now() - DISCOVERY_INTERVAL,
                root_pid,
                frequency,
                samples: Vec::new(),
                raw: BufWriter::new(File::create(raw_path).map_err(|e| e.to_string())?),
                discovery_errors: Vec::new(),
            };
            result.push(json!({"qpc_ns":launch_ns,"phase":"launch","job_cpu_seconds":0.0,"job_user_seconds":0.0,"job_kernel_seconds":0.0,"active_processes":0,"total_processes":0,"tracked_cpu_seconds":0.0,"private_committed_bytes":0,"working_set_bytes_sum":0,"memory_complete":true,"processes":[]}))?;
            Ok(result)
        }
        fn metadata(&mut self) -> Result<(), String> {
            // SAFETY: own the snapshot and correctly sized PROCESSENTRY32W buffer.
            let snapshot = Handle(
                unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
                    .map_err(|e| e.to_string())?,
            );
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            unsafe { Process32FirstW(snapshot.0, &mut entry) }.map_err(|e| e.to_string())?;
            let mut found = HashMap::new();
            loop {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|c| *c == 0)
                    .unwrap_or(entry.szExeFile.len());
                found.insert(
                    entry.th32ProcessID,
                    (
                        entry.th32ParentProcessID,
                        String::from_utf16_lossy(&entry.szExeFile[..end]),
                    ),
                );
                entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
                if unsafe { Process32NextW(snapshot.0, &mut entry) }.is_err() {
                    break;
                }
            }
            self.metadata = found;
            self.last_metadata = Instant::now();
            Ok(())
        }
        fn admit(&mut self, pid: u32, job: &Job, now: u64) -> Result<(), String> {
            if self.by_pid.contains_key(&pid) {
                return Ok(());
            }
            if !job.contains_pid(pid)? {
                return Err(format!("PID {pid} was not in the exact benchmark Job"));
            }
            let handle = Handle(
                unsafe {
                    OpenProcess(
                        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                        false,
                        pid,
                    )
                }
                .map_err(|e| format!("open owned PID {pid}: {e}"))?,
            );
            let (created, _, kernel, user) = times(handle.0)?;
            let mut path_buffer = vec![0_u16; 32768];
            let mut length = path_buffer.len() as u32;
            let path = unsafe {
                QueryFullProcessImageNameW(
                    handle.0,
                    PROCESS_NAME_WIN32,
                    windows::core::PWSTR(path_buffer.as_mut_ptr()),
                    &mut length,
                )
            }
            .map(|()| String::from_utf16_lossy(&path_buffer[..length as usize]))
            .unwrap_or_default();
            let (parent, name) = self
                .metadata
                .get(&pid)
                .cloned()
                .map(|(p, n)| (Some(p), n))
                .unwrap_or((None, String::new()));
            let index = self.records.len();
            self.by_pid.insert(pid, index);
            self.records.push(Process {
                handle,
                pid,
                created,
                first_seen: now,
                name,
                path,
                parent,
                last_kernel: kernel,
                last_user: user,
                exit_seen: None,
                errors: Vec::new(),
            });
            Ok(())
        }
        fn sample(&mut self, job: &Job, phase: &str) -> Result<(), String> {
            let begin = qpc_ns(self.frequency)?;
            if self.last_metadata.elapsed() >= DISCOVERY_INTERVAL
                && let Err(error) = self.metadata()
            {
                self.discovery_errors
                    .push(json!({"qpc_ns":begin,"error":error}));
            }
            let members = job.process_ids()?;
            let mut missing = Vec::new();
            for pid in &members {
                if let Err(error) = self.admit(*pid, job, begin) {
                    missing.push(*pid);
                    self.discovery_errors
                        .push(json!({"qpc_ns":begin,"pid":pid,"error":error}));
                }
            }
            let member_set: HashSet<u32> = members.iter().copied().collect();
            let (mut private, mut working, mut tracked_cpu, mut alive_count) =
                (0_u64, 0_u64, 0.0_f64, 0_usize);
            let mut process_samples = Vec::new();
            for process in &mut self.records {
                let alive = unsafe { WaitForSingleObject(process.handle.0, 0) } != WAIT_OBJECT_0;
                if alive {
                    alive_count += 1;
                } else if process.exit_seen.is_none() {
                    process.exit_seen = Some(begin);
                }
                let mut cpu_error = None;
                match times(process.handle.0) {
                    Ok((_, _, kernel, user)) => {
                        process.last_kernel = kernel;
                        process.last_user = user;
                    }
                    Err(error) => {
                        process.errors.push(error.clone());
                        cpu_error = Some(error);
                    }
                }
                tracked_cpu +=
                    (process.last_kernel as f64 + process.last_user as f64) / 10_000_000.0;
                let (mut p, mut w, mut memory_error) = (None, None, None);
                if alive && member_set.contains(&process.pid) {
                    match memory(process.handle.0) {
                        Ok((pv, ws)) => {
                            private = private.saturating_add(pv);
                            working = working.saturating_add(ws);
                            p = Some(pv);
                            w = Some(ws);
                        }
                        Err(error) => {
                            if unsafe { WaitForSingleObject(process.handle.0, 0) } != WAIT_OBJECT_0
                            {
                                missing.push(process.pid);
                                memory_error = Some(error);
                            } // exit races are not fabricated zero-memory samples
                        }
                    }
                }
                process_samples.push(json!({"pid":process.pid,"creation_100ns":process.created,"alive":alive,"kernel_seconds":process.last_kernel as f64/10_000_000.0,"user_seconds":process.last_user as f64/10_000_000.0,"private_committed_bytes":p,"working_set_bytes":w,"memory_error":memory_error,"cpu_error":cpu_error}));
            }
            let accounting = job.accounting()?;
            let end = qpc_ns(self.frequency)?;
            let now = begin + (end - begin) / 2;
            missing.sort_unstable();
            missing.dedup();
            let complete = missing.is_empty()
                && members.len() == accounting.active_processes as usize
                && alive_count == members.len();
            self.push(json!({"qpc_ns":now,"sample_begin_ns":begin,"sample_end_ns":end,"phase":phase,
                "job_cpu_seconds":(accounting.user_100ns as f64+accounting.kernel_100ns as f64)/10_000_000.0,
                "job_user_seconds":accounting.user_100ns as f64/10_000_000.0,"job_kernel_seconds":accounting.kernel_100ns as f64/10_000_000.0,
                "active_processes":accounting.active_processes,"total_processes":accounting.total_processes,"limit_terminated_processes":accounting.limit_terminated_processes,
                "member_pids":members,"tracked_cpu_seconds":tracked_cpu,"private_committed_bytes":private,"working_set_bytes_sum":working,
                "memory_complete":complete,"missing_memory_pids":missing,"processes":process_samples}))
        }
        fn push(&mut self, value: Value) -> Result<(), String> {
            serde_json::to_writer(&mut self.raw, &value).map_err(|e| e.to_string())?;
            self.raw.write_all(b"\n").map_err(|e| e.to_string())?;
            self.samples.push(value);
            Ok(())
        }
        fn flush(&mut self) -> Result<(), String> {
            self.raw.flush().map_err(|e| e.to_string())
        }
        fn metadata_json(&self) -> Value {
            json!({"root_pid":self.root_pid,"processes":self.records.iter().map(|p|json!({"pid":p.pid,"creation_100ns":p.created,"first_seen_ns":p.first_seen,"exit_seen_ns":p.exit_seen,"parent_pid":p.parent,"name":p.name,"path":p.path,"exact_job_membership_verified":true,"final_cpu_seconds":(p.last_kernel as f64+p.last_user as f64)/10_000_000.0,"errors":p.errors})).collect::<Vec<_>>(),"discovery_errors":self.discovery_errors})
        }
    }

    struct EventReader {
        path: PathBuf,
        offset: u64,
        partial: Vec<u8>,
        events: Vec<Value>,
    }
    impl EventReader {
        fn new(path: PathBuf) -> Self {
            Self {
                path,
                offset: 0,
                partial: Vec::new(),
                events: Vec::new(),
            }
        }
        fn poll(&mut self) -> Result<(), String> {
            let mut file = match File::open(&self.path) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(e.to_string()),
            };
            file.seek(SeekFrom::Start(self.offset))
                .map_err(|e| e.to_string())?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
            self.offset += bytes.len() as u64;
            self.partial.extend(bytes);
            while let Some(end) = self.partial.iter().position(|b| *b == b'\n') {
                let line: Vec<_> = self.partial.drain(..=end).collect();
                if line.iter().all(|b| b.is_ascii_whitespace()) {
                    continue;
                }
                self.events.push(
                    serde_json::from_slice(&line)
                        .map_err(|e| format!("invalid probe event: {e}"))?,
                );
            }
            if self.partial.len() > 1024 * 1024 {
                return Err("probe event exceeded1MiB".into());
            }
            Ok(())
        }
        fn named(&self, name: &str) -> Option<&Value> {
            self.events.iter().find(|e| e["event"] == name)
        }
        fn clip(&self, name: &str, id: &str) -> Option<&Value> {
            self.events
                .iter()
                .find(|e| e["event"] == name && e["clip_id"] == id)
        }
        fn error(&self) -> Option<String> {
            self.events
                .iter()
                .find(|e| e["event"] == "error")
                .map(|e| e.to_string())
        }
    }

    struct ClipboardGuard {
        object: Option<IDataObject>,
        initial_sequence: u32,
        last_sequence: u32,
        external_change: bool,
        owned: HashSet<u32>,
        initialized: bool,
    }
    impl ClipboardGuard {
        fn save() -> Result<Self, String> {
            // SAFETY: this harness remains on one STA thread through final restore/drop.
            unsafe { OleInitialize(None) }.map_err(|e| e.to_string())?;
            let object = match unsafe { OleGetClipboard() } {
                Ok(v) => v,
                Err(e) => {
                    unsafe { OleUninitialize() };
                    return Err(format!("preserve clipboard: {e}"));
                }
            };
            let sequence = unsafe { GetClipboardSequenceNumber() };
            Ok(Self {
                object: Some(object),
                initial_sequence: sequence,
                last_sequence: sequence,
                external_change: false,
                owned: HashSet::new(),
                initialized: true,
            })
        }
        fn observe(&mut self, job: &Job, pids: impl Iterator<Item = u32>) {
            self.owned.extend(pids);
            let sequence = unsafe { GetClipboardSequenceNumber() };
            if sequence == self.last_sequence {
                return;
            }
            self.last_sequence = sequence;
            let owner = unsafe { GetClipboardOwner() }.unwrap_or_default();
            let mut pid = 0_u32;
            if !owner.is_invalid() {
                unsafe {
                    GetWindowThreadProcessId(owner, Some(&mut pid));
                }
            }
            if pid != 0 && (self.owned.contains(&pid) || job.contains_pid(pid).unwrap_or(false)) {
                self.owned.insert(pid);
                return;
            }
            if !self.native_owned() {
                self.external_change = true;
            }
        }
        fn native_owned(&self) -> bool {
            let format = unsafe { RegisterClipboardFormatW(w!("Herro.ClipboardTransaction")) };
            if unsafe { OpenClipboard(None) }.is_err() {
                return false;
            }
            let result = (|| {
                let handle = unsafe { GetClipboardData(format) }.ok()?;
                let global = HGLOBAL(handle.0);
                let size = unsafe { GlobalSize(global) };
                if size == 0 || size > 256 {
                    return None;
                }
                let pointer = unsafe { GlobalLock(global) };
                if pointer.is_null() {
                    return None;
                }
                let bytes =
                    unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), size) }.to_vec();
                unsafe {
                    let _ = GlobalUnlock(global);
                }
                Some(
                    self.owned
                        .iter()
                        .any(|pid| bytes.starts_with(format!("{pid}:").as_bytes())),
                )
            })()
            .unwrap_or(false);
            unsafe {
                let _ = CloseClipboard();
            }
            result
        }
        fn restore(&mut self) -> Value {
            let sequence = unsafe { GetClipboardSequenceNumber() };
            let restore =
                !self.external_change && sequence != self.initial_sequence && self.native_owned();
            let mut restored = false;
            let mut error = None;
            if restore && let Some(object) = &self.object {
                match unsafe { OleSetClipboard(Some(object)) }
                    .and_then(|()| unsafe { OleFlushClipboard() })
                {
                    Ok(()) => restored = true,
                    Err(e) => error = Some(e.to_string()),
                }
            }
            json!({"initial_sequence":self.initial_sequence,"final_sequence":sequence,"external_copy_observed":self.external_change,"fallback_restore_attempted":restore,"fallback_restored":restored,"restore_error":error,"policy":"Do not overwrite subsequent external copies; normal app clipboard restoration is enabled"})
        }
    }
    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            if self.initialized {
                let _ = self.restore();
                drop(self.object.take());
                unsafe {
                    OleUninitialize();
                }
                self.initialized = false;
            }
        }
    }

    fn profile_fingerprint(path: &Path, history_max: Option<i64>) -> Result<Value, String> {
        let db =
            Connection::open_with_flags(path.join("herro.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|e| e.to_string())?;
        let mut tables = BTreeMap::new();
        for (name, order) in [
            ("history", "id"),
            ("dictionary", "id"),
            ("meta", "key"),
            ("snippets", "id"),
            ("learned_terms", "id"),
            ("denied_terms", "scope,alias,word"),
        ] {
            let where_clause = if name == "history" {
                history_max
                    .map(|id| format!(" WHERE id<={id}"))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let sql = format!("SELECT * FROM {name}{where_clause} ORDER BY {order}");
            let mut statement = db
                .prepare(&sql)
                .map_err(|e| format!("fingerprint {name}: {e}"))?;
            let columns = statement.column_count();
            let mut rows = statement.query([]).map_err(|e| e.to_string())?;
            let mut count = 0_u64;
            let mut hash = Sha256::new();
            while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                let mut values = Vec::new();
                for column in 0..columns {
                    let value = match row.get_ref(column).map_err(|e| e.to_string())? {
                        ValueRef::Null => Value::Null,
                        ValueRef::Integer(n) => json!(n),
                        ValueRef::Real(n) => json!(n),
                        ValueRef::Text(t) => json!({"text_utf8_hex":hex(t)}),
                        ValueRef::Blob(b) => json!({"blob_hex":hex(b)}),
                    };
                    values.push(value);
                }
                hash.update(serde_json::to_vec(&values).map_err(|e| e.to_string())?);
                hash.update(b"\n");
                count += 1;
            }
            tables.insert(
                name,
                json!({"rows":count,"logical_sha256":format!("{:x}",hash.finalize())}),
            );
        }
        let max_id: i64 = db
            .query_row("SELECT coalesce(max(id),0) FROM history", [], |row| {
                row.get(0)
            })
            .map_err(|e| e.to_string())?;
        Ok(
            json!({"tables":tables,"history_max_id":max_id,"settings_sha256":sha_file(&path.join("settings.json"))?}),
        )
    }
    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
    fn prepare_profile(options: &Options, run: &Path) -> Result<(PathBuf, Value), String> {
        fs::create_dir(run)
            .map_err(|e| format!("create new run directory {}: {e}", run.display()))?;
        let profile = run.join("Herro");
        fs::create_dir(&profile).map_err(|e| e.to_string())?;
        fs::copy(options.template.join("herro.db"), profile.join("herro.db"))
            .map_err(|e| e.to_string())?;
        let mut settings: Value = serde_json::from_slice(
            &fs::read(options.template.join("settings.json")).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let object = settings
            .as_object_mut()
            .ok_or("settings template must be an object")?;
        for (key, value) in [
            ("auto_paste", json!(true)),
            ("smart_target", json!(false)),
            ("match_context", json!(false)),
            ("ai_context", json!(false)),
            ("sounds", json!(false)),
            ("mute_audio", json!(false)),
            ("learn_corrections", json!(false)),
            ("hotkey", json!("135")),
            ("launch_at_login", json!(false)),
            ("restore_clipboard", json!(true)),
            ("speech_model", json!(options.speech_model)),
            ("speech_language", json!("auto")),
            ("device", json!("gpu")),
        ] {
            object.insert(key.to_owned(), value);
        }
        write_json(&profile.join("settings.json"), &settings)?;
        let fingerprint = profile_fingerprint(&profile, None)?;
        Ok((profile, fingerprint))
    }

    struct Observation<'a> {
        job: &'a Job,
        child: &'a mut Child,
        collector: &'a mut Collector,
        events: &'a mut EventReader,
        clipboard: &'a mut ClipboardGuard,
        last_sample: Instant,
        frequency: u64,
    }
    impl Observation<'_> {
        fn step(&mut self, phase: &str) -> Result<(), String> {
            pump_messages();
            self.events.poll()?;
            if self.last_sample.elapsed() >= SAMPLE_INTERVAL {
                self.collector.sample(self.job, phase)?;
                self.last_sample = Instant::now();
                self.clipboard
                    .observe(self.job, self.collector.records.iter().map(|p| p.pid));
            }
            if let Some(error) = self.events.error() {
                return Err(format!("benchmark probe failed: {error}"));
            }
            if let Some(exit) = self.child.try_wait().map_err(|e| e.to_string())? {
                return Err(format!("app exited before benchmark completion: {exit}"));
            }
            Ok(())
        }
        fn wait(
            &mut self,
            phase: &str,
            timeout: Duration,
            mut done: impl FnMut(&EventReader) -> bool,
        ) -> Result<(), String> {
            let deadline = Instant::now() + timeout;
            loop {
                self.step(phase)?;
                if done(self.events) {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err(format!("timed out waiting for {phase}"));
                }
                thread::sleep(Duration::from_millis(2));
            }
        }
        fn duration(&mut self, phase: &str, duration: Duration) -> Result<(u64, u64), String> {
            let begin = qpc_ns(self.frequency)?;
            let deadline = Instant::now() + duration;
            self.collector.sample(self.job, phase)?;
            while Instant::now() < deadline {
                self.step(phase)?;
                thread::sleep(Duration::from_millis(2));
            }
            self.collector.sample(self.job, phase)?;
            Ok((begin, qpc_ns(self.frequency)?))
        }
    }

    fn interpolate(samples: &[Value], ns: u64) -> Result<f64, String> {
        let mut before = None;
        for sample in samples {
            let at = sample["qpc_ns"]
                .as_u64()
                .ok_or("sample timestamp missing")?;
            let cpu = sample["job_cpu_seconds"]
                .as_f64()
                .ok_or("sample CPU missing")?;
            if at == ns {
                return Ok(cpu);
            }
            if at > ns {
                return match before {
                    Some((b, c)) => Ok(c + (cpu - c) * (ns - b) as f64 / (at - b) as f64),
                    None => Err("requested CPU time precedes first sample".into()),
                };
            }
            before = Some((at, cpu));
        }
        Err("requested CPU time follows last sample".into())
    }
    fn memory_summary(samples: &[Value], begin: u64, end: u64) -> Value {
        let selected: Vec<_> = samples
            .iter()
            .filter(|s| s["qpc_ns"].as_u64().is_some_and(|n| n >= begin && n <= end))
            .collect();
        let complete: Vec<_> = selected
            .iter()
            .copied()
            .filter(|s| s["memory_complete"] == true)
            .collect();
        let stats = |key: &str| {
            let mut values: Vec<f64> = complete
                .iter()
                .filter_map(|s| s[key].as_u64().map(|n| n as f64))
                .collect();
            values.sort_by(f64::total_cmp);
            if values.is_empty() {
                return Value::Null;
            }
            json!({"mean_bytes":values.iter().sum::<f64>()/values.len() as f64,"median_bytes":percentile(&values,0.5),"peak_bytes":values.last(),"minimum_bytes":values.first()})
        };
        json!({"samples":selected.len(),"complete_samples":complete.len(),"incomplete_samples":selected.len()-complete.len(),"private_committed":stats("private_committed_bytes"),"working_set_sum":stats("working_set_bytes_sum")})
    }
    fn percentile(sorted: &[f64], q: f64) -> f64 {
        if sorted.is_empty() {
            return 0.0;
        }
        let p = q * (sorted.len() - 1) as f64;
        let lo = p.floor() as usize;
        let hi = p.ceil() as usize;
        sorted[lo] + (sorted[hi] - sorted[lo]) * p.fract()
    }
    fn distribution(values: impl Iterator<Item = f64>) -> Value {
        let mut values: Vec<_> = values.filter(|v| v.is_finite()).collect();
        values.sort_by(f64::total_cmp);
        if values.is_empty() {
            Value::Null
        } else {
            json!({"n":values.len(),"mean":values.iter().sum::<f64>()/values.len() as f64,"median":percentile(&values,0.5),"p95":percentile(&values,0.95),"minimum":values.first(),"maximum":values.last()})
        }
    }

    struct ExternalEditor {
        job: Job,
        child: Child,
        state_path: PathBuf,
        events_path: PathBuf,
        commands_path: PathBuf,
        nonce: String,
        state: Value,
        finished: bool,
    }
    impl ExternalEditor {
        fn spawn(options: &Options, run: &Path, frequency: u64) -> Result<Self, String> {
            let state_path = run.join("editor-state.json");
            let events_path = run.join("editor-events.jsonl");
            let commands_path = run.join("editor-command.json");
            let nonce = format!("benchmark:{}:{}", std::process::id(), qpc_ns(frequency)?);
            let job = Job::new()?;
            let mut command = Command::new(options.project.join(".venv/Scripts/pythonw.exe"));
            command
                .arg("-B")
                .arg(options.probe.join("editor.py"))
                .current_dir(&options.project)
                .env("HERRO_BENCH_EDITOR_STATE", &state_path)
                .env("HERRO_BENCH_EDITOR_EVENTS", &events_path)
                .env("HERRO_BENCH_EDITOR_COMMANDS", &commands_path)
                .env("HERRO_BENCH_EDITOR_NONCE", &nonce)
                .env("PYTHONDONTWRITEBYTECODE", "1")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::from(
                    File::create(run.join("editor-stderr.log")).map_err(|e| e.to_string())?,
                ));
            let child = job.spawn(&mut command)?;
            let mut editor = Self {
                job,
                child,
                state_path,
                events_path,
                commands_path,
                nonce,
                state: Value::Null,
                finished: false,
            };
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                pump_messages();
                if let Ok(bytes) = fs::read(&editor.state_path)
                    && let Ok(state) = serde_json::from_slice::<Value>(&bytes)
                    && state["protocol"] == 1
                    && state["nonce"] == editor.nonce
                    && state["hwnd"].as_u64().is_some_and(|h| h != 0)
                    && state["qtplatform"] == "windows"
                {
                    let pid = state["pid"]
                        .as_u64()
                        .and_then(|p| u32::try_from(p).ok())
                        .ok_or("external editor state PID is invalid")?;
                    if !editor.job.contains_pid(pid)? {
                        return Err("external editor escaped its separate Job".into());
                    }
                    editor.state = state;
                    return Ok(editor);
                }
                if let Some(status) = editor.child.try_wait().map_err(|e| e.to_string())? {
                    return Err(format!("external editor exited during startup: {status}"));
                }
                if Instant::now() >= deadline {
                    return Err("external editor state timed out".into());
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
        fn finish(&mut self) -> Value {
            if self.finished {
                return json!({"already_finished":true});
            }
            let _ = write_json(
                &self.commands_path,
                &json!({"id":"driver-quit","op":"quit","nonce":self.nonce}),
            );
            let deadline = Instant::now() + Duration::from_secs(3);
            while self.job.accounting().is_ok_and(|a| a.active_processes > 0)
                && Instant::now() < deadline
            {
                pump_messages();
                thread::sleep(Duration::from_millis(10));
            }
            let forced = self.job.accounting().is_ok_and(|a| a.active_processes > 0);
            if forced {
                let _ = self.job.terminate(0x45444954);
            }
            let _ = self.child.try_wait();
            self.finished = true;
            let accounting = self.job.accounting().ok();
            json!({"state":self.state,"state_file":self.state_path,"events_file":self.events_path,"separate_unmeasured_job":true,"forced_job_termination":forced,"remaining_processes":accounting.as_ref().map(|a|a.active_processes),"excluded_job_cpu_seconds":accounting.map(|a|(a.user_100ns as f64+a.kernel_100ns as f64)/1e7)})
        }
    }
    impl Drop for ExternalEditor {
        fn drop(&mut self) {
            let _ = self.finish();
        }
    }

    fn run_session(
        options: &Options,
        index: usize,
        variant: &str,
        run: &Path,
        frequency: u64,
        logical: u32,
    ) -> Result<Value, String> {
        let (profile, before) = prepare_profile(options, run)?;
        let events_path = run.join("events.jsonl");
        let commands_path = run.join("command.json");
        let mut clipboard = ClipboardGuard::save()?;
        let mut external_editor = ExternalEditor::spawn(options, run, frequency)?;
        let job = Job::new()?;
        let source = variant_root(options, variant)?;
        let mut command = application_command(options, variant, &profile)?;
        let libraries = shared_site_packages(&options.project)?;
        let python_path = application_python_path(options, variant, &libraries)?;
        command
            .env("APPDATA", run)
            .env("HERRO_PROFILE", &profile)
            .env("HERRO_BENCH_MODE", variant)
            .env("HERRO_BENCH_EVENTS", &events_path)
            .env("HERRO_BENCH_COMMANDS", &commands_path)
            .env("HERRO_BENCH_SAMPLE", &options.sample)
            .env("HERRO_BENCH_EDITOR_STATE", &external_editor.state_path)
            .env("HERRO_BENCH_EDITOR_EVENTS", &external_editor.events_path)
            .env(
                "HERRO_BENCH_EDITOR_COMMANDS",
                &external_editor.commands_path,
            )
            .env("HERRO_BENCH_EDITOR_NONCE", &external_editor.nonce)
            .env("HERRO_BENCH_HISTORY_ROWS", "300")
            .env("HERRO_FAKE_AUDIO", &options.sample)
            .env("PYTHONPATH", python_path)
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("HF_HUB_OFFLINE", "1")
            .env("TRANSFORMERS_OFFLINE", "1")
            .env("HF_HUB_DISABLE_TELEMETRY", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::from(
                File::create(run.join("stdout.log")).map_err(|e| e.to_string())?,
            ))
            .stderr(Stdio::from(
                File::create(run.join("stderr.log")).map_err(|e| e.to_string())?,
            ));
        let launch = qpc_ns(frequency)?;
        let mut child = job.spawn(&mut command)?;
        let spawn_return = qpc_ns(frequency)?;
        let root_pid = child.id();
        if job.contains_pid(external_editor.state["pid"].as_u64().unwrap_or(0) as u32)? {
            return Err("external editor was included in the measured app Job".into());
        }
        let mut collector =
            Collector::new(root_pid, frequency, &run.join("samples.jsonl"), launch)?;
        collector.sample(&job, "startup")?;
        let mut events = EventReader::new(events_path.clone());
        let mut clips = Vec::new();
        let mut ready_ns = 0;
        let mut idle = (0, 0);
        let mut measurement_error = None;
        let result = (|| -> Result<(), String> {
            println!(
                "{}",
                json!({"event":"session_start","index":index,"variant":variant,"pid":root_pid,"run":run})
            );
            let mut observation = Observation {
                job: &job,
                child: &mut child,
                collector: &mut collector,
                events: &mut events,
                clipboard: &mut clipboard,
                last_sample: Instant::now(),
                frequency,
            };
            observation.wait("startup", STARTUP_LIMIT, |e| e.named("ready").is_some())?;
            let ready = observation.events.named("ready").unwrap();
            ready_ns = ready["qpc_ns"]
                .as_u64()
                .ok_or("ready event has no QPC timestamp")?;
            if ready_ns < launch || ready_ns > qpc_ns(frequency)? {
                return Err("probe QPC is not comparable with the driver clock".into());
            }
            let ui_source = observation
                .events
                .named("ui_ready")
                .and_then(|event| event["source_file"].as_str())
                .ok_or("ui_ready did not attest its loaded source file")?;
            let loaded_source = fs::canonicalize(ui_source)
                .map_err(|e| format!("resolve loaded UI source: {e}"))?;
            if !loaded_source.starts_with(source) {
                return Err(format!(
                    "{variant} loaded UI source outside its selected root: {}",
                    loaded_source.display()
                ));
            }
            let reported_source_sha = observation
                .events
                .named("ui_ready")
                .and_then(|event| event["source_sha256"].as_str())
                .ok_or("ui_ready did not attest its source hash")?;
            if reported_source_sha != sha_file(&loaded_source)? {
                return Err("loaded UI source hash does not match its attestation".into());
            }
            let backend = ready["backend"]
                .as_str()
                .ok_or("ready event lacks actual backend")?;
            if !expected_backend(backend, &options.speech_model) {
                return Err(format!(
                    "benchmark requires actual Bark CPU {}, observed {backend}",
                    options.speech_model
                ));
            }
            if ready["history_rows"].as_u64() != Some(300) {
                return Err("ready did not prove full300-row history interface".into());
            }
            println!(
                "{}",
                json!({"event":"session_ready","index":index,"variant":variant,"startup_ms":(ready_ns-launch) as f64/1_000_000.0,"backend":backend})
            );
            observation.duration("settle", Duration::from_secs(2))?;
            idle = observation.duration("idle", Duration::from_secs_f64(options.idle_seconds))?;
            for clip_index in 1..=options.clips {
                let clip_id = format!("clip-{clip_index:02}");
                let command_ns = qpc_ns(frequency)?;
                write_json(
                    &commands_path,
                    &json!({"id":clip_index,"op":"dictate","clip_id":clip_id}),
                )?;
                observation.wait(&format!("clip-{clip_index:02}"), CLIP_LIMIT, |e| {
                    e.clip("clip_done", &clip_id).is_some()
                })?;
                let done = observation.events.clip("clip_done", &clip_id).unwrap();
                if done["ok"] != true {
                    return Err(format!("clip{clip_index} did not complete successfully"));
                }
                let pasted = observation
                    .events
                    .clip("pasted", &clip_id)
                    .ok_or("clip_done without observed pasted event")?
                    .clone();
                let stop = pasted["stop_ns"]
                    .as_u64()
                    .ok_or("pasted event missing stop_ns")?;
                let paste = pasted["qpc_ns"]
                    .as_u64()
                    .ok_or("pasted event missing qpc_ns")?;
                if stop < command_ns || paste < stop || paste > qpc_ns(frequency)? {
                    return Err(
                        "clip timestamps are out of order or have a different clock origin".into(),
                    );
                }
                let reported = pasted["latency_ms"]
                    .as_f64()
                    .ok_or("pasted event missing latency")?;
                let measured = (paste - stop) as f64 / 1_000_000.0;
                if (reported - measured).abs() > 1.0 {
                    return Err("probe latency differs from its recorded QPC endpoints".into());
                }
                if pasted["text_sha256"].as_str().is_none_or(|s| s.len() != 64)
                    || pasted["characters"].as_u64().unwrap_or(0) == 0
                {
                    return Err("pasted event lacks a nonempty text digest".into());
                }
                let done_ns = done["qpc_ns"].as_u64().ok_or("clip_done missing QPC")?;
                observation
                    .collector
                    .sample(&job, &format!("clip-{clip_index:02}-done"))?;
                let cpu = interpolate(&observation.collector.samples, paste)?
                    - interpolate(&observation.collector.samples, stop)?;
                let active_cpu = interpolate(&observation.collector.samples, done_ns)?
                    - interpolate(&observation.collector.samples, command_ns)?;
                clips.push(json!({"clip_id":clip_id,"kind":if clip_index==1{"first"}else{"warm"},"command_ns":command_ns,"stop_ns":stop,"paste_ns":paste,"done_ns":done_ns,"stop_to_observed_paste_ms":measured,"cpu_stop_to_paste_seconds_interpolated":cpu,"cpu_command_to_done_seconds_interpolated":active_cpu,"text_sha256":pasted["text_sha256"],"characters":pasted["characters"],"memory":memory_summary(&observation.collector.samples,command_ns,done_ns)}));
                println!(
                    "{}",
                    json!({"event":"clip_complete","index":index,"variant":variant,"clip_id":clip_id,"latency_ms":measured,"job_cpu_seconds_stop_to_paste":cpu})
                );
            }
            Ok(())
        })();
        if let Err(error) = result {
            measurement_error = Some(error);
        }
        let quit_ns = qpc_ns(frequency)?;
        let _ = write_json(&commands_path, &json!({"id":options.clips+1,"op":"quit"}));
        let graceful_deadline = Instant::now() + Duration::from_secs(8);
        let mut forced = false;
        while job.accounting()?.active_processes > 0 && Instant::now() < graceful_deadline {
            pump_messages();
            let _ = events.poll();
            let _ = collector.sample(&job, "shutdown");
            clipboard.observe(&job, collector.records.iter().map(|p| p.pid));
            thread::sleep(Duration::from_millis(25));
        }
        if job.accounting()?.active_processes > 0 {
            forced = true;
            job.terminate(0x42454e43)?;
            let deadline = Instant::now() + Duration::from_secs(3);
            while job.accounting()?.active_processes > 0 && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
        }
        let remaining = job.accounting()?.active_processes;
        let _ = child.try_wait();
        collector.sample(&job, "exited")?;
        collector.flush()?;
        events.poll()?;
        let external_editor_receipt = external_editor.finish();
        let clipboard_receipt = clipboard.restore();
        let after = profile_fingerprint(&profile, None)?;
        let original_max = before["history_max_id"]
            .as_i64()
            .ok_or("baseline history max missing")?;
        let preserved = profile_fingerprint(&profile, Some(original_max))?;
        let originals_unchanged = before["tables"] == preserved["tables"]
            && before["settings_sha256"] == after["settings_sha256"];
        let expected_history =
            before["tables"]["history"]["rows"].as_u64().unwrap_or(0) + clips.len() as u64;
        let expected_rows = after["tables"]["history"]["rows"].as_u64() == Some(expected_history);
        if !originals_unchanged || !expected_rows {
            measurement_error.get_or_insert_with(|| {
                "copied-profile preservation or completed-history count check failed".to_owned()
            });
        }
        if remaining != 0 {
            measurement_error.get_or_insert_with(|| {
                format!("owned Job retained{remaining} processes after termination")
            });
        }
        let mut startup = BTreeMap::new();
        for milestone in [
            "first_paint",
            "ui_ready",
            "history_ready",
            "model_ready",
            "ready",
        ] {
            if let Some(event) = events.named(milestone)
                && let Some(at) = event["qpc_ns"].as_u64()
            {
                startup.insert(milestone,json!({"milliseconds_from_launch":at.saturating_sub(launch) as f64/1_000_000.0,"event":event}));
            }
        }
        let idle_cpu = if idle.0 > 0 {
            Some(
                interpolate(&collector.samples, idle.1)? - interpolate(&collector.samples, idle.0)?,
            )
        } else {
            None
        };
        let idle_wall = idle.1.saturating_sub(idle.0) as f64 / 1e9;
        let post_warm_memory=clips.last().map(|clip|{
            let end=clip["done_ns"].as_u64().unwrap_or(0);
            let begin=end.saturating_sub(1_000_000_000).max(clip["paste_ns"].as_u64().unwrap_or(end));
            json!({"start_ns":begin,"end_ns":end,"memory":memory_summary(&collector.samples,begin,end)})
        });
        let receipt = json!({"index":index,"variant":variant,"source_root":source,"status":if measurement_error.is_none(){"passed"}else{"failed"},"error":measurement_error,
            "root_pid":root_pid,"launch_ns":launch,"spawn_return_ns":spawn_return,"spawn_wrapper_ms":(spawn_return-launch) as f64/1e6,"startup":startup,
            "startup_job_cpu_seconds":if ready_ns>0{Some(interpolate(&collector.samples,ready_ns)?)}else{None},
            "startup_memory":memory_summary(&collector.samples,launch,ready_ns),"idle":{"start_ns":idle.0,"end_ns":idle.1,"wall_seconds":idle_wall,"job_cpu_seconds":idle_cpu,
                "core_equivalents":idle_cpu.map(|cpu|cpu/idle_wall),"whole_machine_cpu_percent":idle_cpu.map(|cpu|100.0*cpu/idle_wall/f64::from(logical)),"logical_processors":logical,"memory":memory_summary(&collector.samples,idle.0,idle.1)},
            "clips":clips,"post_warm_memory":post_warm_memory,"home_hidden_requested":std::env::var("HERRO_BENCH_HIDE_HOME").as_deref()==Ok("1"),"shutdown":{"request_ns":quit_ns,"forced_job_termination":forced,"remaining_owned_processes":remaining},
            "profile":{"before":before,"after":after,"existing_rows_unchanged":originals_unchanged,"history_count_matches_completed_clips":expected_rows},
            "process_tree":collector.metadata_json(),"external_editor":external_editor_receipt,"clipboard":clipboard_receipt,"probe_events":events.events,"artifacts":{"directory":run,"samples":run.join("samples.jsonl"),"events":events_path,"commands":commands_path,"external_editor_events":external_editor.events_path}});
        write_json(&run.join("session.json"), &receipt)?;
        println!(
            "{}",
            json!({"event":"session_complete","index":index,"variant":variant,"status":receipt["status"],"error":receipt["error"]})
        );
        Ok(receipt)
    }

    fn calibrate(options: &Options, frequency: u64) -> Result<Value, String> {
        let before = qpc_ns(frequency)?;
        let output = Command::new(options.project.join(".venv/Scripts/python.exe"))
            .args(["-B", "-c", "import time; print(time.perf_counter_ns())"])
            .creation_flags(0x08000000)
            .output()
            .map_err(|e| e.to_string())?;
        let after = qpc_ns(frequency)?;
        if !output.status.success() {
            return Err("Python clock calibration failed".into());
        }
        let python = String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse::<u64>()
            .map_err(|e| e.to_string())?;
        if python < before || python > after {
            return Err(format!(
                "Python perf_counter_ns origin differs from QPC: {before} <= {python} <= {after} was false"
            ));
        }
        Ok(
            json!({"driver_before_ns":before,"python_perf_counter_ns":python,"driver_after_ns":after,"frequency_hz":frequency,"same_origin_bracket_verified":true}),
        )
    }
    fn order(runs: usize) -> Vec<&'static str> {
        let mut result = Vec::new();
        for _ in 0..runs / 2 {
            result.extend(["python", "rust", "rust", "python"]);
        }
        if runs % 2 == 1 {
            result.extend(["python", "rust"]);
        }
        result
    }

    fn expected_backend(backend: &str, speech_model: &str) -> bool {
        let precision = if speech_model == "bark_pro_int8" {
            "INT8"
        } else {
            "FP32"
        };
        backend.contains("Bark") && backend.contains("CPU") && backend.contains(precision)
    }
    fn comparison_order(runs: usize, three_variants: bool) -> Vec<&'static str> {
        if !three_variants {
            return order(runs);
        }
        // The six rotated/reversed triplets balance position and both ordered
        // within-block carryovers. Each block starts fresh app processes.
        const BLOCKS: [[&str; 3]; 6] = [
            ["python", "rust_before", "rust"],
            ["rust_before", "rust", "python"],
            ["rust", "python", "rust_before"],
            ["rust", "rust_before", "python"],
            ["python", "rust", "rust_before"],
            ["rust_before", "python", "rust"],
        ];
        (0..runs)
            .flat_map(|block| BLOCKS[block % BLOCKS.len()])
            .collect()
    }
    fn summaries(sessions: &[Value], variants: &[&str]) -> Value {
        let mut result = BTreeMap::new();
        for &variant in variants {
            let rows: Vec<_> = sessions
                .iter()
                .filter(|s| s["variant"] == variant && s["status"] == "passed")
                .collect();
            let all_clips: Vec<_> = rows
                .iter()
                .flat_map(|s| s["clips"].as_array().into_iter().flatten())
                .collect();
            result.insert(variant,json!({"sessions":rows.len(),"startup_ready_ms":distribution(rows.iter().filter_map(|s|s["startup"]["ready"]["milliseconds_from_launch"].as_f64())),"startup_job_cpu_seconds":distribution(rows.iter().filter_map(|s|s["startup_job_cpu_seconds"].as_f64())),"idle_whole_machine_cpu_percent":distribution(rows.iter().filter_map(|s|s["idle"]["whole_machine_cpu_percent"].as_f64())),"idle_private_committed_mean_bytes":distribution(rows.iter().filter_map(|s|s["idle"]["memory"]["private_committed"]["mean_bytes"].as_f64())),"first_clip_latency_ms":distribution(all_clips.iter().filter(|c|c["kind"]=="first").filter_map(|c|c["stop_to_observed_paste_ms"].as_f64())),"warm_session_median_latency_ms":distribution(rows.iter().filter_map(|s|distribution(s["clips"].as_array().into_iter().flatten().filter(|c|c["kind"]=="warm").filter_map(|c|c["stop_to_observed_paste_ms"].as_f64()))["median"].as_f64())),"warm_clip_latency_ms":distribution(all_clips.iter().filter(|c|c["kind"]=="warm").filter_map(|c|c["stop_to_observed_paste_ms"].as_f64())),"warm_cpu_stop_to_paste_seconds":distribution(all_clips.iter().filter(|c|c["kind"]=="warm").filter_map(|c|c["cpu_stop_to_paste_seconds_interpolated"].as_f64()))}));
        }
        json!(result)
    }

    fn requested_order(options: &Options) -> Vec<&'static str> {
        comparison_order(options.runs, options.rust_before.is_some())
            .into_iter()
            .map(|variant| {
                if variant == "python" && options.rust_reference.is_some() {
                    "rust_reference"
                } else {
                    variant
                }
            })
            .filter(|variant| !options.rust_only || *variant != "python")
            .collect()
    }

    pub fn run() -> Result<(), String> {
        let options = Options::parse()?;
        let frequency = frequency()?;
        let logical = unsafe { GetActiveProcessorCount(0xffff) };
        if logical == 0 {
            return Err("GetActiveProcessorCount returned0".into());
        }
        let output = if options
            .output
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        {
            options.output.clone()
        } else {
            options.output.join("benchmark.json")
        };
        let parent = output.parent().ok_or("output has no parent")?;
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        if output.exists() {
            return Err(format!(
                "refusing to overwrite benchmark receipt {}",
                output.display()
            ));
        }
        let artifacts = parent.join(format!(
            "{}-runs",
            output.file_stem().unwrap().to_string_lossy()
        ));
        fs::create_dir(&artifacts).map_err(|e| {
            format!(
                "create fresh artifacts directory {}: {e}",
                artifacts.display()
            )
        })?;
        let clock = calibrate(&options, frequency)?;
        let begin = qpc_ns(frequency)?;
        let own_cpu_before = times(unsafe { GetCurrentProcess() })?;
        let planned_order = requested_order(&options);
        if options.start_session > planned_order.len() {
            return Err("--start-session exceeds the balanced schedule".into());
        }
        let variants = variant_labels(&options);
        let frozen = frozen_identity(&options)?;
        let mut sessions = Vec::new();
        let identity = json!({"rust_executable":options.project.join("target/release/herro.exe"),"rust_executable_sha256":sha_file(&options.project.join("target/release/herro.exe"))?,"legacy_launcher":options.legacy.join("Herro.pyw"),"legacy_launcher_sha256":sha_file(&options.legacy.join("Herro.pyw"))?,"legacy_controller_sha256":sha_file(&options.legacy.join("herro/app.py"))?,"rust_controller_sha256":sha_file(&options.project.join("crates/herro-desktop/src/coordinator.rs"))?,"probe_sha256":sha_file(&options.probe.join("sitecustomize.py"))?,"sample_sha256":sha_file(&options.sample)?,"profile_template":profile_fingerprint(&options.template,None)?,"frozen_inputs":frozen});
        let mut receipt = json!({"status":"running","pilot":options.pilot,"runs_per_version":options.runs,"clips_per_run":options.clips,"idle_seconds":options.idle_seconds,"order":planned_order,"clock":clock,"logical_processors":logical,"identity":identity,"sessions":[],"measurement":{"ui":"normal visible production interface with300history rows; no offscreen/RPC surrogate","trigger":"public fixed audio via existing HERRO_FAKE_AUDIO recorders;400ms capture hold; real recognition+cleanup+guarded paste into owned probe editor","latency":"controller stop QPC to actual observed final editor textChanged QPC; first clip separate from warm","cpu":"primary exact Job basic accounting user+kernel including exited children; per-process retained-handle totals secondary","idle_cpu_percent":"100 * Job CPU seconds / wall seconds / detected logical processors","memory":"primary sum of PROCESS_MEMORY_COUNTERS_EX.PrivateUsage (private committed bytes); secondary WorkingSetSize sum may count shared pages more than once","sampling_interval_ms":25,"toolhelp_metadata_interval_ms":100,"memory_membership":"kernel Job process list each sample; metadata ToolHelp100ms; exact membership verified for newly retained handles","cpu_at_event_boundaries":"linear interpolation of Job CPU at stop/paste; raw timestamped samples retained","cache":"fresh application processes and full copied profiles each session; OS filesystem cache is not flushed","independent_units":"sessions; warm_session_median_latency_ms uses one median per session; pooled warm_clip_latency_ms is descriptive only","home_hidden_requested":std::env::var("HERRO_BENCH_HIDE_HOME").as_deref()==Ok("1"),"sources":["https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-process_memory_counters_ex","https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getprocesstimes","https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_basic_accounting_information"]}});
        receipt["start_session"] = json!(options.start_session);
        receipt["scheduled_sessions_this_invocation"] =
            json!(planned_order.len() - options.start_session + 1);
        write_json(&output, &receipt)?;
        for (position, variant) in planned_order
            .iter()
            .enumerate()
            .skip(options.start_session - 1)
        {
            let run = artifacts.join(format!("{:02}-{variant}", position + 1));
            let session =
                match run_session(&options, position + 1, variant, &run, frequency, logical) {
                    Ok(value) => value,
                    Err(error) => {
                        receipt["status"] = json!("failed");
                        receipt["error"] = json!(error);
                        receipt["sessions"] = json!(sessions);
                        write_json(&output, &receipt)?;
                        return Err(format!(
                            "session{} {variant} failed; receipt {}",
                            position + 1,
                            output.display()
                        ));
                    }
                };
            let passed = session["status"] == "passed";
            sessions.push(session);
            receipt["sessions"] = json!(sessions);
            receipt["summary"] = summaries(&sessions, &variants);
            write_json(&output, &receipt)?;
            if !passed {
                receipt["status"] = json!("failed");
                write_json(&output, &receipt)?;
                return Err(format!(
                    "session{} {variant} failed; inspect {}",
                    position + 1,
                    output.display()
                ));
            }
        }
        let digests: HashSet<_> = sessions
            .iter()
            .flat_map(|s| s["clips"].as_array().into_iter().flatten())
            .filter_map(|c| c["text_sha256"].as_str())
            .collect();
        if digests.len() != 1 {
            receipt["status"] = json!("failed");
            receipt["error"] = json!(
                "versions/clips did not produce identical text digests; no comparable-work claim"
            );
            write_json(&output, &receipt)?;
            return Err("text digest mismatch across sessions".into());
        }
        let own_cpu_after = times(unsafe { GetCurrentProcess() })?;
        receipt["status"] = json!("passed");
        receipt["all_text_digests_identical"] = json!(true);
        receipt["elapsed_seconds"] = json!((qpc_ns(frequency)? - begin) as f64 / 1e9);
        receipt["driver_cpu_seconds_excluded_from_app_job"] = json!(
            ((own_cpu_after.2 - own_cpu_before.2) + (own_cpu_after.3 - own_cpu_before.3)) as f64
                / 1e7
        );
        receipt["completed_unix_seconds"] = json!(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_secs()
        );
        receipt["identity"]["rust_executable_sha256_after"] =
            json!(sha_file(&options.project.join("target/release/herro.exe"))?);
        let frozen_after = frozen_identity(&options)?;
        receipt["identity"]["frozen_inputs_after"] = frozen_after.clone();
        receipt["frozen_inputs_unchanged"] =
            json!(frozen_after == receipt["identity"]["frozen_inputs"]);
        if receipt["frozen_inputs_unchanged"] != true {
            receipt["status"] = json!("failed");
            receipt["error"] =
                json!("variant executable/source, probe or sample changed during collection");
            write_json(&output, &receipt)?;
            return Err("frozen benchmark inputs changed during collection".into());
        }
        write_json(&output, &receipt)?;
        println!(
            "{}",
            json!({"event":"benchmark_complete","status":"passed","output":output,"summary":receipt["summary"]})
        );
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn selected_model_requires_observed_matching_cpu_precision() {
            assert!(expected_backend(
                "Ready · Bark 3.0 Pro / CPU INT8 (lower RAM)",
                "bark_pro_int8"
            ));
            assert!(!expected_backend(
                "Ready · Bark 3.0 Pro / CPU FP32",
                "bark_pro_int8"
            ));
            assert!(!expected_backend(
                "Ready · Bark 3.0 Pro / GPU INT8",
                "bark_pro_int8"
            ));
            assert!(expected_backend(
                "Ready · Bark 3.0 Pro / CPU FP32",
                "bark_pro"
            ));
        }
        #[test]
        fn every_variant_keeps_its_source_before_the_same_shared_libraries() {
            let mut options = Options {
                project: PathBuf::from("live-root"),
                legacy: PathBuf::from("python-root"),
                rust_before: Some(PathBuf::from("before-root")),
                rust_reference: None,
                template: PathBuf::new(),
                probe: PathBuf::from("probe-root"),
                sample: PathBuf::new(),
                output: PathBuf::new(),
                runs: 6,
                clips: 5,
                start_session: 1,
                idle_seconds: 15.0,
                pilot: false,
                rust_only: false,
                speech_model: "bark_pro".to_owned(),
            };
            let libraries = Path::new("canonical-env/Lib/site-packages");
            for (variant, source) in [
                ("python", "python-root"),
                ("rust_before", "before-root"),
                ("rust", "live-root"),
            ] {
                let value = application_python_path(&options, variant, libraries).unwrap();
                assert_eq!(
                    std::env::split_paths(&value).collect::<Vec<_>>(),
                    vec![
                        PathBuf::from("probe-root"),
                        PathBuf::from(source),
                        libraries.to_path_buf()
                    ]
                );
            }
            assert!(application_python_path(&options, "unrecognized", libraries).is_err());
            options.rust_only = true;
            assert_eq!(variant_labels(&options), vec!["rust_before", "rust"]);
            let sequence = requested_order(&options);
            assert_eq!(sequence.len(), 12);
            for variant in variant_labels(&options) {
                assert_eq!(sequence.iter().filter(|v| **v == variant).count(), 6);
                assert_eq!(
                    sequence
                        .iter()
                        .enumerate()
                        .filter(|(_, v)| **v == variant)
                        .map(|(i, _)| i + 1)
                        .sum::<usize>(),
                    39
                );
            }
            options.rust_reference = Some(PathBuf::from("reference-root"));
            let sequence = requested_order(&options);
            assert_eq!(sequence.len(), 18);
            assert!(!sequence.contains(&"python"));
            for variant in variant_labels(&options) {
                assert_eq!(sequence.iter().filter(|v| **v == variant).count(), 6);
            }
        }

        #[test]
        fn missing_shared_runtime_is_an_error_instead_of_an_alias_fallback() {
            let project = std::env::temp_dir().join(format!(
                "herro-missing-benchmark-runtime-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            assert!(!project.exists());
            assert!(
                shared_site_packages(&project)
                    .unwrap_err()
                    .contains("resolve shared Python libraries")
            );
        }

        #[test]
        fn three_variant_order_balances_positions_and_forward_reverse_pairs() {
            let sequence = comparison_order(6, true);
            assert_eq!(sequence.len(), 18);
            let mut transitions = BTreeMap::new();
            for block in sequence.as_chunks::<3>().0 {
                let unique: HashSet<_> = block.iter().collect();
                assert_eq!(unique.len(), 3);
                for pair in block.windows(2) {
                    *transitions.entry((pair[0], pair[1])).or_insert(0) += 1;
                }
            }
            assert_eq!(transitions.len(), 6);
            assert!(transitions.values().all(|count| *count == 2));
            for variant in ["python", "rust_before", "rust"] {
                assert_eq!(sequence.iter().filter(|v| **v == variant).count(), 6);
                assert_eq!(
                    sequence
                        .iter()
                        .enumerate()
                        .filter(|(_, v)| **v == variant)
                        .map(|(i, _)| i + 1)
                        .sum::<usize>(),
                    57
                );
                for position in 0..3 {
                    assert_eq!(
                        sequence
                            .as_chunks::<3>()
                            .0
                            .iter()
                            .filter(|b| b[position] == variant)
                            .count(),
                        2
                    );
                }
            }
            assert_eq!(
                comparison_order(1, true),
                vec!["python", "rust_before", "rust"]
            );
            assert_eq!(comparison_order(6, false), order(6));
        }

        #[test]
        fn frozen_rust_command_uses_its_own_executable_project_root_and_working_directory() {
            let options = Options {
                project: PathBuf::from("live-root"),
                legacy: PathBuf::from("python-root"),
                rust_before: Some(PathBuf::from("before-root")),
                rust_reference: None,
                template: PathBuf::new(),
                probe: PathBuf::new(),
                sample: PathBuf::new(),
                output: PathBuf::new(),
                runs: 6,
                clips: 5,
                start_session: 1,
                idle_seconds: 15.0,
                pilot: false,
                rust_only: false,
                speech_model: "bark_pro".to_owned(),
            };
            let profile = Path::new("test-profile");
            let before = application_command(&options, "rust_before", profile).unwrap();
            assert_eq!(
                before.get_program(),
                Path::new("before-root/target/release/herro.exe")
            );
            assert_eq!(before.get_current_dir(), Some(Path::new("before-root")));
            assert_eq!(
                before
                    .get_args()
                    .map(|v| v.to_string_lossy().into_owned())
                    .collect::<Vec<_>>(),
                vec!["--project-root", "before-root", "--profile", "test-profile"]
            );
            let live = application_command(&options, "rust", profile).unwrap();
            assert_eq!(
                live.get_program(),
                Path::new("live-root/target/release/herro.exe")
            );
            let python = application_command(&options, "python", profile).unwrap();
            assert_eq!(python.get_current_dir(), Some(Path::new("python-root")));
            assert_eq!(
                python.get_args().last().unwrap(),
                Path::new("python-root/Herro.pyw")
            );
        }

        #[test]
        fn summaries_keep_before_after_and_python_sessions_separate() {
            let sessions = [
                json!({"variant":"python","status":"passed","clips":[{"kind":"warm","stop_to_observed_paste_ms":900.0}]}),
                json!({"variant":"rust_before","status":"passed","clips":[{"kind":"warm","stop_to_observed_paste_ms":800.0}]}),
                json!({"variant":"rust","status":"passed","clips":[{"kind":"warm","stop_to_observed_paste_ms":700.0}]}),
            ];
            let summary = summaries(&sessions, &["python", "rust_before", "rust"]);
            assert_eq!(
                summary["python"]["warm_session_median_latency_ms"]["median"],
                900.0
            );
            assert_eq!(
                summary["rust_before"]["warm_session_median_latency_ms"]["median"],
                800.0
            );
            assert_eq!(
                summary["rust"]["warm_session_median_latency_ms"]["median"],
                700.0
            );
            for variant in ["python", "rust_before", "rust"] {
                assert_eq!(summary[variant]["sessions"], 1);
            }
        }

        #[test]
        fn abba_order_has_six_sessions_per_version_and_balanced_positions() {
            let order = order(6);
            assert_eq!(order.len(), 12);
            for variant in ["python", "rust"] {
                assert_eq!(order.iter().filter(|v| **v == variant).count(), 6);
                assert_eq!(
                    order
                        .iter()
                        .enumerate()
                        .filter(|(_, v)| **v == variant)
                        .map(|(i, _)| i + 1)
                        .sum::<usize>(),
                    39
                );
            }
        }
        #[test]
        fn qpc_conversion_and_shared_native_clock_are_monotonic() {
            let frequency = frequency().unwrap();
            let first = qpc_ns(frequency).unwrap();
            let second = qpc_ns(frequency).unwrap();
            assert!(second >= first);
        }
        #[test]
        fn cpu_interpolation_respects_recorded_boundary_times() {
            let values = [
                json!({"qpc_ns":100,"job_cpu_seconds":1.0}),
                json!({"qpc_ns":200,"job_cpu_seconds":3.0}),
            ];
            assert_eq!(interpolate(&values, 150).unwrap(), 2.0);
            assert!(interpolate(&values, 99).is_err());
            assert!(interpolate(&values, 201).is_err());
        }
        #[test]
        fn incomplete_memory_samples_are_not_zeroed_into_the_mean() {
            let values = [
                json!({"qpc_ns":100,"memory_complete":true,"private_committed_bytes":100,"working_set_bytes_sum":200}),
                json!({"qpc_ns":200,"memory_complete":false,"private_committed_bytes":0,"working_set_bytes_sum":0}),
            ];
            let result = memory_summary(&values, 100, 200);
            assert_eq!(result["incomplete_samples"], 1);
            assert_eq!(result["private_committed"]["mean_bytes"], 100.0);
        }
    }
}

#[cfg(windows)]
fn main() {
    if let Err(error) = native::run() {
        eprintln!("Herro benchmark: {error}");
        std::process::exit(1);
    }
}
