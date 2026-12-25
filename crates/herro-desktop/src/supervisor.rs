//! Process containment and profile ownership shared with the legacy launcher.
//!
//! The gate uses the lifetime of a named mutex object rather than recursive
//! mutex ownership, so a duplicate in the same thread is rejected as well.

use sha2::{Digest, Sha256};
use std::path::Path;
use std::process::{Child, Command};

#[cfg(windows)]
use std::os::windows::io::AsRawHandle;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, GetLastError, HANDLE,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
#[cfg(windows)]
use windows::Win32::System::Diagnostics::ProcessSnapshotting::{
    HPSS, HPSSWALK, PSS_CAPTURE_THREADS, PSS_THREAD_ENTRY, PSS_WALK_THREADS, PssCaptureSnapshot,
    PssFreeSnapshot, PssWalkMarkerCreate, PssWalkMarkerFree, PssWalkSnapshot,
};
#[cfg(windows)]
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_BASIC_PROCESS_ID_LIST,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation,
    JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject, TerminateJobObject,
};
#[cfg(windows)]
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CreateEventW, CreateMutexW, GetCurrentProcess,
    GetProcessIdOfThread, OpenProcess, OpenThread, PROCESS_QUERY_LIMITED_INFORMATION, ResumeThread,
    SetEvent, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME, WaitForSingleObject,
};
#[cfg(windows)]
use windows::core::PCWSTR;

/// Match the pure launcher helper's spelling before hashing. Existing profiles
/// resolve junctions/symlinks; nonexistent profiles remain lexical absolute paths.
fn normalized_profile(profile: &Path) -> Result<String, String> {
    let absolute = if profile.exists() {
        std::fs::canonicalize(profile)
    } else {
        std::path::absolute(profile)
    }
    .map_err(|error| format!("resolve profile identity {}: {error}", profile.display()))?;
    let path = absolute
        .to_str()
        .ok_or_else(|| "profile path is not valid Unicode".to_owned())?;
    let path = path.replace('/', "\\");
    let path = if let Some(unc) = path.strip_prefix("\\\\?\\UNC\\") {
        format!("\\\\{unc}")
    } else if let Some(local) = path.strip_prefix("\\\\?\\") {
        local.to_owned()
    } else {
        path
    };
    // ASCII folding is identical in both languages. Canonicalization supplies
    // the filesystem's stored non-ASCII spelling for an existing profile.
    Ok(path.to_ascii_lowercase().trim_end_matches('\\').to_owned())
}

#[cfg(windows)]
fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
struct OwnedHandle(HANDLE);

// SAFETY: Kernel handles have no thread/COM apartment affinity. This private
// wrapper owns exactly one CloseHandle and shared methods never close it.
#[cfg(windows)]
unsafe impl Send for OwnedHandle {}
#[cfg(windows)]
unsafe impl Sync for OwnedHandle {}

#[cfg(windows)]
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: Only successful Create* results construct this wrapper.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

#[cfg(windows)]
fn spawn_suspended(command: &mut Command) -> Result<Child, String> {
    // std::Command preserves configured arguments, environment, cwd and stdio.
    // It closes the primary thread handle, so resume_initial_thread reopens the
    // sole initial thread from a snapshot of this process only.
    command.creation_flags(CREATE_SUSPENDED.0 | CREATE_NO_WINDOW.0);
    command
        .spawn()
        .map_err(|error| format!("spawn suspended child {:?}: {error}", command.get_program()))
}

#[cfg(windows)]
fn initial_thread_id(child: &Child) -> Result<u32, String> {
    struct Snapshot(HPSS);
    impl Drop for Snapshot {
        fn drop(&mut self) {
            // SAFETY: PssCaptureSnapshot created the descriptor in our process.
            // It is neither duplicated nor shared and is freed exactly once.
            unsafe { PssFreeSnapshot(GetCurrentProcess(), self.0) };
        }
    }
    struct Walk(HPSSWALK);
    impl Drop for Walk {
        fn drop(&mut self) {
            // SAFETY: This marker is exclusively owned and freed before its snapshot.
            unsafe { PssWalkMarkerFree(self.0) };
        }
    }
    let process_id = child.id();
    // Snapshots may still contain retained thread records after process exit.
    // Reject a terminated process before selecting any recorded thread ID.
    match unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), 0) } {
        WAIT_TIMEOUT => {}
        WAIT_OBJECT_0 => return Err(format!("suspended child {process_id} already exited")),
        _ => {
            return Err(format!(
                "query suspended child {process_id}: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    let error = |operation: &str, code| {
        format!(
            "{operation} for suspended child {process_id}: {}",
            std::io::Error::from_raw_os_error(code as i32)
        )
    };
    let mut snapshot = HPSS::default();
    // SAFETY: Child lends its live process handle. Only thread IDs are captured;
    // no address-space clone, memory content or thread contexts are requested.
    let result = unsafe {
        PssCaptureSnapshot(
            HANDLE(child.as_raw_handle()),
            PSS_CAPTURE_THREADS,
            None,
            &mut snapshot,
        )
    };
    if result != 0 {
        return Err(error("capture process thread snapshot", result));
    }
    let snapshot = Snapshot(snapshot);
    let mut marker = HPSSWALK::default();
    // SAFETY: Default allocator and a writable output handle; the marker remains local.
    let result = unsafe { PssWalkMarkerCreate(None, &mut marker) };
    if result != 0 {
        return Err(error("create thread snapshot walk", result));
    }
    let marker = Walk(marker);
    let mut initial_thread = None;
    loop {
        let mut entry = PSS_THREAD_ENTRY::default();
        // SAFETY: The generated repr(C) SDK layout has exactly the length supplied.
        // PSS_WALK_THREADS writes a PSS_THREAD_ENTRY; no context pointer is dereferenced.
        let bytes = unsafe {
            std::slice::from_raw_parts_mut(
                std::ptr::from_mut(&mut entry).cast::<u8>(),
                std::mem::size_of::<PSS_THREAD_ENTRY>(),
            )
        };
        let result =
            unsafe { PssWalkSnapshot(snapshot.0, PSS_WALK_THREADS, marker.0, Some(bytes)) };
        if result == ERROR_NO_MORE_ITEMS.0 {
            break;
        }
        if result != 0 {
            return Err(error("walk process thread snapshot", result));
        }
        if entry.ProcessId != process_id || entry.ThreadId == 0 {
            return Err(format!(
                "thread snapshot for child {process_id} returned invalid identity"
            ));
        }
        if initial_thread.replace(entry.ThreadId).is_some() {
            return Err(format!(
                "suspended child {process_id} has multiple initial threads; refusing an ambiguous resume"
            ));
        }
    }
    initial_thread.ok_or_else(|| format!("suspended child {process_id} has no initial thread"))
}

#[cfg(windows)]
fn resume_initial_thread(child: &Child) -> Result<(), String> {
    let process_id = child.id();
    // A suspended process cannot create application threads before we resume it.
    // Borrowing Child also prevents its process identity being reused mid-lookup.
    let thread_id = initial_thread_id(child)?;
    // SAFETY: Only the owned child's recorded thread is opened, without handle
    // inheritance and with the single right needed to resume it.
    let thread = OwnedHandle(
        unsafe {
            OpenThread(
                THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION,
                false,
                thread_id,
            )
        }
        .map_err(|error| {
            format!("open suspended child {process_id} thread {thread_id}: {error}")
        })?,
    );
    // Opening by ID can race an external child exit and thread-ID reuse.
    // Verify the opened object belongs to our still-retained process before
    // touching its suspend count. The thread handle pins that object afterward.
    let owner = unsafe { GetProcessIdOfThread(thread.0) };
    if owner != process_id {
        return Err(format!(
            "suspended child {process_id} thread {thread_id} changed process identity (owner {owner})"
        ));
    }
    let previous_count = unsafe { ResumeThread(thread.0) };
    match previous_count {
        1 => Ok(()),
        u32::MAX => Err(format!(
            "resume child {process_id} thread {thread_id}: {}",
            std::io::Error::last_os_error()
        )),
        other => Err(format!(
            "child {process_id} thread {thread_id} had unexpected suspend count {other}"
        )),
    }
}

#[cfg(windows)]
fn stop_failed_spawn(child: &mut Child, error: String) -> String {
    // The child is either still suspended or already contained in this job.
    // Reap it before returning so failures do not leave a suspended launcher.
    match child.kill() {
        Ok(()) => match child.wait() {
            Ok(_) => error,
            Err(wait_error) => format!("{error}; reap failed child {}: {wait_error}", child.id()),
        },
        Err(kill_error) => match child.try_wait() {
            Ok(Some(_)) => error,
            _ => format!(
                "{error}; could not terminate child {}: {kill_error}",
                child.id()
            ),
        },
    }
}

/// Contains children without assigning the supervisor to its own job.
pub struct Job {
    #[cfg(windows)]
    handle: OwnedHandle,
    /// macOS has no job objects. Herro's only child there is its own shortcut
    /// helper, which exits by itself when the pipe to the app closes.
    #[cfg(target_os = "macos")]
    children: std::sync::Mutex<Vec<u32>>,
}

/// Cumulative native counters, including processes that have already exited.
/// `limit_terminated_processes` counts limit violations, not all normal exits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JobAccounting {
    pub user_100ns: u64,
    pub kernel_100ns: u64,
    pub total_processes: u32,
    pub active_processes: u32,
    pub limit_terminated_processes: u32,
}

impl Job {
    pub fn new() -> Result<Self, String> {
        #[cfg(windows)]
        {
            // SAFETY: No name or inheritable SECURITY_ATTRIBUTES are supplied.
            let handle = OwnedHandle(
                unsafe { CreateJobObjectW(None, PCWSTR::null()) }
                    .map_err(|error| format!("create child process job: {error}"))?,
            );
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: Pointer/size match the initialized structure and class.
            unsafe {
                SetInformationJobObject(
                    handle.0,
                    JobObjectExtendedLimitInformation,
                    &limits as *const _ as *const std::ffi::c_void,
                    std::mem::size_of_val(&limits) as u32,
                )
            }
            .map_err(|error| format!("configure child process job: {error}"))?;
            Ok(Self { handle })
        }
        #[cfg(target_os = "macos")]
        return Ok(Self {
            children: Default::default(),
        });
        #[cfg(not(any(windows, target_os = "macos")))]
        Err("Herro process supervision requires Windows".to_owned())
    }

    /// Query this exact job's cumulative CPU accounting, including children
    /// too short-lived to appear in a process-list sampling interval.
    pub fn accounting(&self) -> Result<JobAccounting, String> {
        #[cfg(windows)]
        {
            let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            // SAFETY: The owned job handle remains valid. The writable buffer
            // and size match the requested information class exactly.
            unsafe {
                QueryInformationJobObject(
                    Some(self.handle.0),
                    JobObjectBasicAccountingInformation,
                    &mut info as *mut _ as *mut std::ffi::c_void,
                    std::mem::size_of_val(&info) as u32,
                    None,
                )
            }
            .map_err(|error| format!("query child job accounting: {error}"))?;
            Ok(JobAccounting {
                user_100ns: u64::try_from(info.TotalUserTime)
                    .map_err(|_| "negative job user CPU counter".to_owned())?,
                kernel_100ns: u64::try_from(info.TotalKernelTime)
                    .map_err(|_| "negative job kernel CPU counter".to_owned())?,
                total_processes: info.TotalProcesses,
                active_processes: info.ActiveProcesses,
                limit_terminated_processes: info.TotalTerminatedProcesses,
            })
        }
        #[cfg(not(windows))]
        Err("Herro process supervision requires Windows".to_owned())
    }

    /// Stop only this job's contained processes while retaining the handle so
    /// callers can collect final accounting before releasing the job.
    pub fn terminate(&self, exit_code: u32) -> Result<(), String> {
        #[cfg(windows)]
        {
            // SAFETY: This handle owns only children explicitly contained by
            // this Job; it never denotes a host or unrelated application job.
            unsafe { TerminateJobObject(self.handle.0, exit_code) }
                .map_err(|error| format!("terminate owned child job: {error}"))
        }
        #[cfg(not(windows))]
        {
            let _ = exit_code;
            Err("Herro process supervision requires Windows".to_owned())
        }
    }

    /// Snapshot the processes currently in this exact job. The kernel supplies
    /// membership; callers need not inspect unrelated desktop processes.
    pub fn process_ids(&self) -> Result<Vec<u32>, String> {
        #[cfg(windows)]
        {
            let mut capacity = 16usize;
            for _ in 0..10 {
                // The structure has an eight-byte header followed by a
                // pointer-sized flexible array. usize storage supplies native
                // pointer alignment; include the struct's first array entry.
                let bytes = std::mem::size_of::<JOBOBJECT_BASIC_PROCESS_ID_LIST>()
                    + (capacity - 1) * std::mem::size_of::<usize>();
                let words = bytes.div_ceil(std::mem::size_of::<usize>());
                let mut storage = vec![0usize; words];
                let list = storage
                    .as_mut_ptr()
                    .cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
                // SAFETY: storage is aligned, writable, initialized and sized
                // for the requested header plus capacity native process IDs.
                let result = unsafe {
                    QueryInformationJobObject(
                        Some(self.handle.0),
                        JobObjectBasicProcessIdList,
                        list.cast(),
                        bytes as u32,
                        None,
                    )
                };
                match result {
                    Ok(()) => {
                        // SAFETY: successful query initializes the header and
                        // at most capacity IDs in this allocation.
                        let count = unsafe { (*list).NumberOfProcessIdsInList } as usize;
                        if count > capacity {
                            return Err("job process list exceeded its buffer".to_owned());
                        }
                        let ids = unsafe {
                            std::slice::from_raw_parts(
                                std::ptr::addr_of!((*list).ProcessIdList).cast::<usize>(),
                                count,
                            )
                        };
                        return ids
                            .iter()
                            .map(|&id| {
                                u32::try_from(id)
                                    .map_err(|_| "job process ID exceeds DWORD".to_owned())
                            })
                            .collect();
                    }
                    Err(error)
                        if error.code()
                            == windows::core::HRESULT::from_win32(ERROR_MORE_DATA.0) =>
                    {
                        capacity *= 2;
                    }
                    Err(error) => return Err(format!("query owned job processes: {error}")),
                }
            }
            Err("owned job process list grew beyond the snapshot bound".to_owned())
        }
        #[cfg(not(windows))]
        Err("Herro process supervision requires Windows".to_owned())
    }

    /// Assign before granting a child permission to work. On failure callers
    /// must stop the child and must not enable hooks/inference. Parent/pipe
    /// watchers cover the spawn-to-assignment interval.
    pub fn assign(&self, child: &Child) -> Result<(), String> {
        #[cfg(windows)]
        {
            // SAFETY: Child lends its live process handle for this call. The
            // kernel does not consume or close that handle.
            unsafe { AssignProcessToJobObject(self.handle.0, HANDLE(child.as_raw_handle())) }
                .map_err(|error| format!("assign child {} to process job: {error}", child.id()))
        }
        #[cfg(target_os = "macos")]
        {
            self.children
                .lock()
                .map_err(|error| error.to_string())?
                .push(child.id());
            Ok(())
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = child;
            Err("Herro process supervision requires Windows".to_owned())
        }
    }

    /// Spawn suspended, attach to this job before application startup, then
    /// resume. This closes the venv-launcher race: a base interpreter or any
    /// other descendant inherits containment from its first instruction.
    ///
    /// Preserves Command's arguments/environment/cwd/stdio and explicitly sets
    /// CREATE_SUSPENDED|CREATE_NO_WINDOW, replacing other creation flags.
    pub fn spawn(&self, command: &mut Command) -> Result<Child, String> {
        #[cfg(windows)]
        {
            let mut child = spawn_suspended(command)?;
            if let Err(error) = self
                .assign(&child)
                .and_then(|()| resume_initial_thread(&child))
            {
                return Err(stop_failed_spawn(&mut child, error));
            }
            Ok(child)
        }
        #[cfg(target_os = "macos")]
        {
            let child = command
                .spawn()
                .map_err(|error| format!("start child process: {error}"))?;
            self.assign(&child)?;
            Ok(child)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = command;
            Err("Herro process supervision requires Windows".to_owned())
        }
    }

    /// Check the exact job, rather than any enclosing host job.
    pub fn contains(&self, child: &Child) -> Result<bool, String> {
        #[cfg(windows)]
        {
            let mut contained = windows::core::BOOL::default();
            // SAFETY: Both borrowed handles remain valid through the query.
            unsafe {
                IsProcessInJob(
                    HANDLE(child.as_raw_handle()),
                    Some(self.handle.0),
                    &mut contained,
                )
            }
            .map_err(|error| format!("query child {} job membership: {error}", child.id()))?;
            Ok(contained.as_bool())
        }
        #[cfg(not(windows))]
        {
            let _ = child;
            Err("Herro process supervision requires Windows".to_owned())
        }
    }

    /// Qualify the actual interpreter PID reported by the worker handshake,
    /// which can differ from a venv redirector's launcher PID.
    pub fn contains_pid(&self, process_id: u32) -> Result<bool, String> {
        #[cfg(windows)]
        {
            // SAFETY: This query-only process handle is non-inherited and owned
            // until after IsProcessInJob returns.
            let process = OwnedHandle(
                unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) }
                    .map_err(|error| {
                        format!("open child {process_id} for membership query: {error}")
                    })?,
            );
            let mut contained = windows::core::BOOL::default();
            unsafe { IsProcessInJob(process.0, Some(self.handle.0), &mut contained) }
                .map_err(|error| format!("query process {process_id} job membership: {error}"))?;
            Ok(contained.as_bool())
        }
        #[cfg(not(windows))]
        {
            let _ = process_id;
            Err("Herro process supervision requires Windows".to_owned())
        }
    }
}

/// Owns the production profile and the second-launch show signal.
pub struct InstanceGuard {
    #[cfg(windows)]
    _mutex: OwnedHandle,
    #[cfg(windows)]
    show_event: OwnedHandle,
    /// The lock ends with the process, so a crash never blocks the next start.
    #[cfg(target_os = "macos")]
    _lock: std::fs::File,
    #[cfg(target_os = "macos")]
    show_request: std::path::PathBuf,
}

impl InstanceGuard {
    /// Local isolates interactive sessions; the canonical profile digest
    /// separates selected profiles/users inside that session.
    pub fn name(profile: &Path) -> Result<String, String> {
        Ok(format!(
            "Local\\Herro.Profile.{:x}",
            Sha256::digest(normalized_profile(profile)?.as_bytes())
        ))
    }

    /// Signal and return None for an existing owner. Creating the show event
    /// before the mutex prevents a racing launch from missing that event.
    pub fn acquire(profile: &Path) -> Result<Option<Self>, String> {
        let name = Self::name(profile)?;
        #[cfg(windows)]
        {
            let show_name = wide(&format!("{name}.show"));
            let mutex_name = wide(&name);
            // SAFETY: NUL-terminated buffers live through the calls. Defaults
            // produce non-inheritable handles and current-user security.
            let show_event = OwnedHandle(
                unsafe { CreateEventW(None, false, false, PCWSTR(show_name.as_ptr())) }
                    .map_err(|error| format!("create profile show event: {error}"))?,
            );
            let mutex = unsafe { CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr())) }
                .map_err(|error| format!("create profile instance gate: {error}"))?;
            // Capture immediately; the next Windows call would replace it.
            let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            let mutex = OwnedHandle(mutex);
            if existed {
                unsafe { SetEvent(show_event.0) }
                    .map_err(|error| format!("signal existing Herro instance: {error}"))?;
                return Ok(None);
            }
            Ok(Some(Self {
                _mutex: mutex,
                show_event,
            }))
        }
        #[cfg(target_os = "macos")]
        {
            let _ = name;
            std::fs::create_dir_all(profile)
                .map_err(|error| format!("create profile {}: {error}", profile.display()))?;
            let show_request = profile.join("show-request");
            let lock = std::fs::File::create(profile.join("herro.lock"))
                .map_err(|error| format!("open profile lock: {error}"))?;
            match lock.try_lock() {
                Ok(()) => {
                    let _ = std::fs::remove_file(&show_request);
                    Ok(Some(Self {
                        _lock: lock,
                        show_request,
                    }))
                }
                Err(std::fs::TryLockError::WouldBlock) => {
                    std::fs::write(&show_request, "")
                        .map_err(|error| format!("signal existing Herro instance: {error}"))?;
                    Ok(None)
                }
                Err(std::fs::TryLockError::Error(error)) => {
                    Err(format!("lock profile {}: {error}", profile.display()))
                }
            }
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = name;
            Err("Herro instance ownership requires Windows".to_owned())
        }
    }

    pub fn take_show_request(&self) -> bool {
        #[cfg(windows)]
        {
            // SAFETY: The event remains owned by self and the wait is nonblocking.
            (unsafe { WaitForSingleObject(self.show_event.0, 0) }) == WAIT_OBJECT_0
        }
        #[cfg(target_os = "macos")]
        return std::fs::remove_file(&self.show_request).is_ok();
        #[cfg(not(any(windows, target_os = "macos")))]
        false
    }
}

/// Quote one argument using the Windows CRT backslash/quote rules. Run values
/// are command lines interpreted by CreateProcess, not shell commands.
fn quote_argument(argument: &str) -> String {
    let mut quoted = String::from("\"");
    let mut slashes = 0;
    for character in argument.chars() {
        if character == '\\' {
            slashes += 1;
            continue;
        }
        if character == '"' {
            quoted.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
        } else {
            quoted.extend(std::iter::repeat_n('\\', slashes));
        }
        slashes = 0;
        quoted.push(character);
    }
    quoted.extend(std::iter::repeat_n('\\', slashes * 2));
    quoted.push('"');
    quoted
}

/// Produce the exact future Run value without writing the registry. This is
/// exposed for qualification/reporting; production changes use the setter.
pub fn startup_command(
    executable: &Path,
    profile: &Path,
    project: &Path,
) -> Result<String, String> {
    let argument = |path: &Path| -> Result<String, String> {
        let value = path
            .to_str()
            .ok_or_else(|| format!("startup path is not valid Unicode: {}", path.display()))?;
        if value.contains('\0') {
            return Err("startup path contains a NUL character".to_owned());
        }
        Ok(quote_argument(value))
    };
    Ok(format!(
        "{} --project-root {} --profile {} --background",
        argument(executable)?,
        argument(project)?,
        argument(profile)?
    ))
}

/// Apply a user-requested sign-in setting. This function is not called by
/// profile loading or tests; the coordinator calls it only when that setting
/// changes. Disabling removes only the Herro value, preserving all others.
pub fn set_launch_at_login(
    executable: &Path,
    profile: &Path,
    project: &Path,
    enabled: bool,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
        };
        use windows::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
            RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
        };
        struct RegKey(HKEY);
        impl Drop for RegKey {
            fn drop(&mut self) {
                // SAFETY: Only successful registry opens construct this owner.
                unsafe {
                    let _ = RegCloseKey(self.0);
                }
            }
        }
        let key_name = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        let value_name = wide("Herro");
        let mut key = HKEY::default();
        // SAFETY: Names are NUL terminated; the output handle and all parameters
        // have the documented lifetimes. No inherited attributes are supplied.
        let status = if enabled {
            unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    PCWSTR(key_name.as_ptr()),
                    None,
                    PCWSTR::null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_SET_VALUE,
                    None,
                    &mut key,
                    None,
                )
            }
        } else {
            unsafe {
                RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    PCWSTR(key_name.as_ptr()),
                    None,
                    KEY_SET_VALUE,
                    &mut key,
                )
            }
        };
        if !enabled && (status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND) {
            return Ok(());
        }
        if status != ERROR_SUCCESS {
            return Err(format!(
                "open Herro launch-at-login registry key: {}",
                std::io::Error::from_raw_os_error(status.0 as i32)
            ));
        }
        let key = RegKey(key);
        let status = if enabled {
            let command = wide(&startup_command(executable, profile, project)?);
            let bytes: Vec<u8> = command.iter().flat_map(|unit| unit.to_le_bytes()).collect();
            // SAFETY: The terminated UTF-16 REG_SZ byte buffer lives through the
            // call, and the opened key has KEY_SET_VALUE rights.
            unsafe {
                RegSetValueExW(
                    key.0,
                    PCWSTR(value_name.as_ptr()),
                    None,
                    REG_SZ,
                    Some(&bytes),
                )
            }
        } else {
            // SAFETY: The live key and terminated value name are borrowed only.
            unsafe { RegDeleteValueW(key.0, PCWSTR(value_name.as_ptr())) }
        };
        if status == ERROR_SUCCESS || (!enabled && status == ERROR_FILE_NOT_FOUND) {
            Ok(())
        } else {
            Err(format!(
                "update Herro launch-at-login registry value: {}",
                std::io::Error::from_raw_os_error(status.0 as i32)
            ))
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = project;
        let home = std::env::var_os("HOME").ok_or("Cannot find the home folder")?;
        let folder = Path::new(&home).join("Library/LaunchAgents");
        write_launch_agent(&folder, executable, profile, enabled)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (executable, profile, project, enabled);
        Err("Herro launch-at-login requires Windows".to_owned())
    }
}

/// macOS starts everything listed in this folder when the user signs in.
#[cfg(target_os = "macos")]
fn write_launch_agent(
    folder: &Path,
    executable: &Path,
    profile: &Path,
    enabled: bool,
) -> Result<(), String> {
    let path = folder.join("com.huajliu.herro.plist");
    if !enabled {
        return match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("turn off start at login: {error}"))
            }
            _ => Ok(()),
        };
    }
    let text = |path: &Path| -> Result<String, String> {
        Ok(path
            .to_str()
            .ok_or("startup path is not valid Unicode")?
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;"))
    };
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>com.huajliu.herro</string>
  <key>ProgramArguments</key>
  <array>
    <string>{}</string>
    <string>--profile</string>
    <string>{}</string>
    <string>--background</string>
  </array>
  <key>RunAtLoad</key><true/>
</dict>
</plist>
"#,
        text(executable)?,
        text(profile)?
    );
    std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(&path, plist))
        .map_err(|error| format!("turn on start at login: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    #[cfg(windows)]
    use std::time::Instant;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    #[cfg(target_os = "macos")]
    #[test]
    fn start_at_login_file_is_valid_and_removable() {
        let folder = unique_profile();
        let profile = Path::new("/tmp/A & B <profile>");
        write_launch_agent(&folder, Path::new("/Applications/Herro.app"), profile, true).unwrap();
        let path = folder.join("com.huajliu.herro.plist");
        let check = Command::new("plutil")
            .arg("-lint")
            .arg(&path)
            .output()
            .unwrap();
        assert!(check.status.success());
        write_launch_agent(&folder, Path::new("x"), profile, false).unwrap();
        assert!(!path.exists());
        write_launch_agent(&folder, Path::new("x"), profile, false).unwrap();
        std::fs::remove_dir(&folder).unwrap();
    }

    fn unique_profile() -> PathBuf {
        std::env::temp_dir().join(format!(
            "herro-instance-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn identity_is_stable_and_ascii_case_insensitive() {
        let path = unique_profile();
        assert_eq!(
            InstanceGuard::name(&path).unwrap(),
            InstanceGuard::name(Path::new(&path.to_str().unwrap().to_ascii_uppercase())).unwrap()
        );
        assert_ne!(
            InstanceGuard::name(&path).unwrap(),
            InstanceGuard::name(&path.join("another-profile")).unwrap()
        );
    }

    #[test]
    fn startup_arguments_preserve_spaces_quotes_and_trailing_slashes() {
        assert_eq!(quote_argument("a b"), "\"a b\"");
        assert_eq!(quote_argument("a\"b"), "\"a\\\"b\"");
        assert_eq!(quote_argument("C:\\profile\\"), "\"C:\\profile\\\\\"");
        let command = startup_command(
            Path::new("C:\\Program Files\\Herro\\herro.exe"),
            Path::new("C:\\temporary profile\\Herro"),
            Path::new("C:\\project root"),
        )
        .unwrap();
        assert_eq!(
            command,
            "\"C:\\Program Files\\Herro\\herro.exe\" --project-root \"C:\\project root\" --profile \"C:\\temporary profile\\Herro\" --background"
        );
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn duplicate_owner_signals_show_and_drop_releases_gate() {
        let profile = unique_profile();
        let first = InstanceGuard::acquire(&profile).unwrap().unwrap();
        assert!(!first.take_show_request());
        assert!(InstanceGuard::acquire(&profile).unwrap().is_none());
        assert!(first.take_show_request());
        assert!(!first.take_show_request());
        drop(first);
        // Another test may be starting a program, which holds a copy of the
        // lock until that program runs.
        let freed = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            InstanceGuard::acquire(&profile).unwrap().is_some()
        });
        assert!(freed);
    }

    #[cfg(windows)]
    #[test]
    fn job_drop_terminates_contained_child() {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "supervisor::tests::job_child_fixture",
            ])
            .env("HERRO_SUPERVISOR_JOB_CHILD", "1")
            .creation_flags(0x0800_0000)
            .spawn()
            .unwrap();
        let job = Job::new().unwrap();
        if let Err(error) = job.assign(&child) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{error}");
        }
        // Confirm the fixture is still running; natural early exit must not be
        // mistaken for evidence that kill-on-close terminated the child.
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            child.try_wait().unwrap().is_none(),
            "job fixture exited before closure"
        );
        drop(job);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if child.try_wait().unwrap().is_some() {
                return;
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("child survived closure of its kill-on-close job");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(windows)]
    fn wait_for_marker(marker: &Path) -> String {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(content) = std::fs::read_to_string(marker)
                && !content.is_empty()
            {
                return content;
            }
            assert!(
                Instant::now() < deadline,
                "child did not publish its readiness marker"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(windows)]
    fn wait_for_child_exit(child: &mut Child) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if child.try_wait().unwrap().is_some() {
                return;
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("contained child survived job closure");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(windows)]
    #[test]
    fn accounting_retains_cpu_of_a_child_that_exited_before_sampling() {
        use std::process::Stdio;
        let job = Job::new().unwrap();
        assert!(job.process_ids().unwrap().is_empty());
        assert_eq!(job.accounting().unwrap().total_processes, 0);
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--ignored",
                "--exact",
                "supervisor::tests::accounting_cpu_fixture",
            ])
            .env("HERRO_SUPERVISOR_ACCOUNT_CPU", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = job.spawn(&mut command).unwrap();
        assert!(child.wait().unwrap().success());
        drop(child);
        let deadline = Instant::now() + Duration::from_secs(5);
        while job.accounting().unwrap().active_processes != 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let accounting = job.accounting().unwrap();
        // Windows can attach an owned console host as well as the fixture.
        // Accounting must include every member rather than assume one PID.
        assert!(accounting.total_processes >= 1);
        assert_eq!(accounting.active_processes, 0);
        assert!(accounting.user_100ns + accounting.kernel_100ns > 0);
        assert_eq!(accounting.limit_terminated_processes, 0);
        assert!(job.process_ids().unwrap().is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn exact_job_process_list_and_termination_leave_accounting_available() {
        use std::process::Stdio;
        let marker = unique_profile().with_extension("account-ready");
        let job = Job::new().unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--ignored",
                "--exact",
                "supervisor::tests::spawn_ready_fixture",
            ])
            .env("HERRO_SUPERVISOR_READY", &marker)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = job.spawn(&mut command).unwrap();
        assert_eq!(wait_for_marker(&marker), child.id().to_string());
        let owned = job.process_ids().unwrap();
        assert!(owned.contains(&child.id()));
        for process_id in owned {
            assert!(job.contains_pid(process_id).unwrap());
        }
        let before = job.accounting().unwrap();
        assert!(before.active_processes >= 1);
        job.terminate(73).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(73));
        drop(child);
        let after = job.accounting().unwrap();
        assert_eq!(after.total_processes, before.total_processes);
        assert_eq!(after.active_processes, 0);
        assert!(after.user_100ns >= before.user_100ns);
        assert!(after.kernel_100ns >= before.kernel_100ns);
        assert!(job.process_ids().unwrap().is_empty());
        std::fs::remove_file(marker).unwrap();
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "short CPU subprocess fixture for exact job accounting"]
    fn accounting_cpu_fixture() {
        if std::env::var_os("HERRO_SUPERVISOR_ACCOUNT_CPU").is_some() {
            let start = Instant::now();
            let mut value = 1u64;
            while start.elapsed() < Duration::from_millis(100) {
                value =
                    std::hint::black_box(value.wrapping_mul(6364136223846793005).wrapping_add(1));
            }
            std::hint::black_box(value);
        }
    }

    #[cfg(windows)]
    #[test]
    fn suspended_child_cannot_run_before_job_assignment() {
        use std::process::Stdio;
        let marker = unique_profile().with_extension("ready");
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--ignored",
                "--exact",
                "supervisor::tests::spawn_ready_fixture",
            ])
            .env("HERRO_SUPERVISOR_READY", &marker)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = spawn_suspended(&mut command).unwrap();
        let job = Job::new().unwrap();
        assert!(!job.contains(&child).unwrap());
        std::thread::sleep(Duration::from_millis(100));
        assert!(child.try_wait().unwrap().is_none());
        assert!(
            !marker.exists(),
            "suspended child executed before assignment"
        );
        job.assign(&child).unwrap();
        assert!(job.contains(&child).unwrap());
        assert!(!marker.exists(), "assignment unexpectedly resumed child");
        resume_initial_thread(&child).unwrap();
        assert_eq!(wait_for_marker(&marker), child.id().to_string());
        drop(job);
        wait_for_child_exit(&mut child);
        std::fs::remove_file(marker).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn targeted_thread_snapshots_do_not_resume_the_owned_child() {
        use std::process::Stdio;
        let marker = unique_profile().with_extension("snapshot-ready");
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--ignored",
                "--exact",
                "supervisor::tests::spawn_ready_fixture",
            ])
            .env("HERRO_SUPERVISOR_READY", &marker)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = spawn_suspended(&mut command).unwrap();
        let job = Job::new().unwrap();
        job.assign(&child).unwrap();
        let thread_id = initial_thread_id(&child).unwrap();
        for _ in 0..32 {
            assert_eq!(initial_thread_id(&child).unwrap(), thread_id);
            assert!(child.try_wait().unwrap().is_none());
            assert!(!marker.exists(), "thread snapshot resumed suspended child");
        }
        resume_initial_thread(&child).unwrap();
        assert_eq!(wait_for_marker(&marker), child.id().to_string());
        drop(job);
        wait_for_child_exit(&mut child);
        assert!(initial_thread_id(&child).is_err());
        std::fs::remove_file(marker).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn assignment_failure_cleanup_reaps_a_child_without_running_it() {
        use std::process::Stdio;
        let marker = unique_profile().with_extension("failure-ready");
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--ignored",
                "--exact",
                "supervisor::tests::spawn_ready_fixture",
            ])
            .env("HERRO_SUPERVISOR_READY", &marker)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = spawn_suspended(&mut command).unwrap();
        // Invalid native job exercises the real Win32 error path, without
        // closing or altering any valid job or process belonging to another owner.
        // Do not run an owned-handle destructor on this invalid test sentinel.
        let invalid_job = std::mem::ManuallyDrop::new(Job {
            handle: OwnedHandle(HANDLE::default()),
        });
        let error = invalid_job.assign(&child).unwrap_err();
        assert!(error.contains("assign child"));
        assert!(stop_failed_spawn(&mut child, error).contains("assign child"));
        assert!(child.try_wait().unwrap().is_some());
        assert!(!marker.exists(), "failed child executed before cleanup");
    }

    #[cfg(windows)]
    #[test]
    fn nested_jobs_both_contain_child_before_its_first_instruction() {
        use std::process::Stdio;
        let marker = unique_profile().with_extension("nested-ready");
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--ignored",
                "--exact",
                "supervisor::tests::spawn_ready_fixture",
            ])
            .env("HERRO_SUPERVISOR_READY", &marker)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = spawn_suspended(&mut command).unwrap();
        let outer = Job::new().unwrap();
        let inner = Job::new().unwrap();
        outer.assign(&child).unwrap();
        inner.assign(&child).unwrap();
        assert!(outer.contains(&child).unwrap());
        assert!(inner.contains(&child).unwrap());
        assert!(!marker.exists());
        resume_initial_thread(&child).unwrap();
        assert_eq!(wait_for_marker(&marker), child.id().to_string());
        drop(inner);
        wait_for_child_exit(&mut child);
        assert_eq!(outer.accounting().unwrap().active_processes, 0);
        assert!(outer.process_ids().unwrap().is_empty());
        std::fs::remove_file(marker).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn spawn_preserves_command_arguments_environment_directory_and_pipes() {
        use std::io::Write;
        use std::process::Stdio;
        let directory = unique_profile().with_extension("directory with spaces");
        std::fs::create_dir(&directory).unwrap();
        let quoted = "a space, a \"quote\", and a trailing slash\\";
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--ignored",
                "--exact",
                "supervisor::tests::command_contract_fixture",
                "--skip",
                quoted,
                "--nocapture",
            ])
            .env("HERRO_SUPERVISOR_CONTRACT", quoted)
            .current_dir(&directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let job = Job::new().unwrap();
        let mut child = job.spawn(&mut command).unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"pipe input")
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let stdout = String::from_utf8(output.stdout).unwrap();
        let contract: serde_json::Value = serde_json::from_str(
            stdout
                .lines()
                .find_map(|line| line.strip_prefix("HERRO_CONTRACT:"))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(contract["environment"], quoted);
        assert!(
            contract["arguments"]
                .as_array()
                .unwrap()
                .contains(&quoted.into())
        );
        assert_eq!(contract["stdin"], "pipe input");
        assert_eq!(
            std::fs::canonicalize(contract["directory"].as_str().unwrap()).unwrap(),
            std::fs::canonicalize(&directory).unwrap()
        );
        assert!(
            String::from_utf8(output.stderr)
                .unwrap()
                .contains("HERRO_CONTRACT_STDERR")
        );
        std::fs::remove_dir(directory).unwrap();
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires project .venv; native Python launcher containment qualification"]
    fn venv_launcher_and_base_interpreter_are_contained_before_work() {
        use std::io::{BufRead, BufReader, Write};
        use std::process::Stdio;
        let python = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.venv/Scripts/python.exe");
        assert!(
            python.is_file(),
            "native qualification requires project .venv"
        );
        let mut command = Command::new(python);
        command
            .args([
                "-B",
                "-c",
                "import os,sys; print(os.getpid(),flush=True); sys.stdin.readline()",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let job = Job::new().unwrap();
        let mut child = job.spawn(&mut command).unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut line = String::new();
            let result = output.read_line(&mut line).map(|_| line);
            let _ = sender.send(result);
        });
        let line = receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let interpreter_pid = line.trim().parse::<u32>().unwrap();
        assert_ne!(
            interpreter_pid,
            child.id(),
            "expected Windows venv launcher"
        );
        assert!(job.contains(&child).unwrap());
        assert!(job.contains_pid(interpreter_pid).unwrap());
        let members = job.process_ids().unwrap();
        assert!(members.contains(&child.id()));
        assert!(members.contains(&interpreter_pid));
        child.stdin.take().unwrap().write_all(b"exit\n").unwrap();
        wait_for_child_exit(&mut child);
        assert!(child.wait().unwrap().success());
        assert_eq!(job.accounting().unwrap().active_processes, 0);
        assert!(job.process_ids().unwrap().is_empty());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "subprocess fixture for the Command preservation contract"]
    fn command_contract_fixture() {
        use std::io::Read;
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input).unwrap();
        println!(
            "HERRO_CONTRACT:{}",
            serde_json::json!({
                "environment":std::env::var("HERRO_SUPERVISOR_CONTRACT").unwrap(),
                "arguments":std::env::args().collect::<Vec<_>>(),
                "directory":std::env::current_dir().unwrap(),
                "stdin":input,
            })
        );
        eprintln!("HERRO_CONTRACT_STDERR");
    }

    #[cfg(windows)]
    #[test]
    fn spawn_contains_descendants_from_their_first_instruction() {
        use std::process::Stdio;
        use windows::Win32::System::Threading::PROCESS_SYNCHRONIZE;
        let marker = unique_profile().with_extension("tree");
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--ignored",
                "--exact",
                "supervisor::tests::spawn_tree_fixture",
            ])
            .env("HERRO_SUPERVISOR_TREE", &marker)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let job = Job::new().unwrap();
        let mut child = job.spawn(&mut command).unwrap();
        let child_ids: Vec<u32> = wait_for_marker(&marker)
            .split_whitespace()
            .map(|pid| pid.parse().unwrap())
            .collect();
        assert_eq!(child_ids.len(), 2);
        assert_eq!(child_ids[0], child.id());
        let descendant_pid = child_ids[1];
        assert!(job.contains(&child).unwrap());
        assert!(job.contains_pid(descendant_pid).unwrap());
        // Retain a query/synchronize handle so PID reuse cannot masquerade as
        // termination after the containing job closes.
        let descendant = OwnedHandle(
            unsafe {
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                    false,
                    descendant_pid,
                )
            }
            .unwrap(),
        );
        assert_ne!(
            unsafe { WaitForSingleObject(descendant.0, 0) },
            WAIT_OBJECT_0
        );
        drop(job);
        wait_for_child_exit(&mut child);
        assert_eq!(
            unsafe { WaitForSingleObject(descendant.0, 5000) },
            WAIT_OBJECT_0
        );
        std::fs::remove_file(marker).unwrap();
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "subprocess fixture for suspended/descendant containment tests"]
    fn spawn_ready_fixture() {
        if let Some(marker) = std::env::var_os("HERRO_SUPERVISOR_READY") {
            std::fs::write(marker, std::process::id().to_string()).unwrap();
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "subprocess fixture for descendant containment test"]
    fn spawn_tree_fixture() {
        use std::process::Stdio;
        if let Some(marker) = std::env::var_os("HERRO_SUPERVISOR_TREE") {
            let mut descendant = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "supervisor::tests::job_child_fixture",
                ])
                .env("HERRO_SUPERVISOR_JOB_CHILD", "1")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            std::fs::write(
                marker,
                format!("{} {}", std::process::id(), descendant.id()),
            )
            .unwrap();
            let _ = descendant.wait();
        }
    }

    #[test]
    #[ignore = "subprocess fixture for job_drop_terminates_contained_child"]
    fn job_child_fixture() {
        if std::env::var_os("HERRO_SUPERVISOR_JOB_CHILD").is_some() {
            std::thread::sleep(Duration::from_secs(60));
        }
    }
}
