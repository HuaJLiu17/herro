#![cfg_attr(windows, windows_subsystem = "windows")]

use herro_desktop::{
    coordinator::{self, App, Output},
    supervisor::{InstanceGuard, Job},
};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::{
    io,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{Arc, mpsc},
    time::Duration,
};

fn run() -> Result<(), String> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let mut profile = None;
    let mut project = None;
    let mut rpc = false;
    let mut background = false;
    let mut qualification = false;
    let mut i = 0;
    while i < arguments.len() {
        match arguments[i].as_str() {
            "--profile" => {
                i += 1;
                profile = Some(PathBuf::from(
                    arguments.get(i).ok_or("--profile requires a path")?,
                ));
            }
            "--project-root" => {
                i += 1;
                project = Some(PathBuf::from(
                    arguments.get(i).ok_or("--project-root requires a path")?,
                ));
            }
            "--rpc" => rpc = true,
            "--background" => background = true,
            "--qualification" => qualification = true,
            "--version" => {
                println!("Herro Rust {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" => {
                println!(
                    "Herro [--project-root PATH] [--profile PATH] [--background]\nHerro --rpc --profile TEST_PATH"
                );
                return Ok(());
            }
            other => return Err(format!("Unknown argument: {other}")),
        }
        i += 1;
    }
    if rpc && profile.is_none() {
        return Err("--rpc requires an explicit isolated --profile".into());
    }
    if qualification && (!rpc || profile.is_none()) {
        return Err("--qualification requires --rpc and an explicit isolated --profile".into());
    }
    let profile = profile
        .or_else(|| std::env::var_os("HERRO_PROFILE").map(PathBuf::from))
        .or_else(herro_desktop::default_profile)
        .ok_or("Cannot resolve the Herro profile; pass --profile")?;
    let project = project.unwrap_or_else(|| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    });
    let python = project.join(".venv").join("Scripts").join("python.exe");
    if qualification
        && let Some(standard) = herro_desktop::default_profile()
        && InstanceGuard::name(&standard)? == InstanceGuard::name(&profile)?
    {
        return Err("Qualification cannot use the production profile".into());
    }
    let instance = if rpc && !qualification {
        None
    } else {
        match InstanceGuard::acquire(&profile)? {
            Some(g) => Some(g),
            None => return Ok(()),
        }
    };
    std::fs::create_dir_all(&profile)
        .map_err(|e| format!("Create profile {}: {e}", profile.display()))?;
    if !rpc || qualification {
        herro_desktop::diagnostics::install(&profile);
        let _ = herro_desktop::diagnostics::record(
            &profile,
            "runtime_started",
            serde_json::json!({"pid":std::process::id(),"qualification":qualification}),
        );
    }
    let job = if rpc && !qualification {
        None
    } else {
        Some(Arc::new(Job::new()?))
    };
    // The Mac interface is native and runs in this process, without Python.
    #[cfg(target_os = "macos")]
    if !rpc {
        return herro_desktop::windows::ui::run(profile, project, background, instance, job);
    }
    let (tx, rx) = mpsc::sync_channel(256);
    let mut ui = None;
    let output: Output = if rpc {
        coordinator::read_messages(io::stdin(), tx.clone(), None);
        herro_desktop::ipc::new_output(Box::new(io::stdout()))
    } else {
        let mut command = Command::new(&python);
        command
            .args(["-B", "-m", "herro.ui_client", "--profile"])
            .arg(&profile)
            .current_dir(&project)
            .env("HERRO_PROFILE", &profile)
            .env("HERRO_RUST_UI", "1")
            .env("HF_HUB_OFFLINE", "1")
            .env("HF_HUB_DISABLE_TELEMETRY", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(profile.join("herro-ui.log"))
                    .map_err(|e| e.to_string())?,
            ));
        if background {
            command.arg("--background");
        }
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let mut child = if let Some(job) = &job {
            job.spawn(&mut command)?
        } else {
            command
                .spawn()
                .map_err(|e| format!("Start Qt interface {}: {e}", python.display()))?
        };
        let input = child.stdin.take().ok_or("UI input pipe missing")?;
        coordinator::read_messages(
            child.stdout.take().ok_or("UI output pipe missing")?,
            tx.clone(),
            None,
        );
        ui = Some(child);
        herro_desktop::ipc::new_output(Box::new(input))
    };
    let mut app = App::new(
        profile,
        project,
        python,
        output,
        tx,
        rpc && !qualification,
        job,
    )?;
    if !rpc || qualification {
        app.start_runtime()?;
    }
    while !app.quitting {
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(event) => app.receive(event),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        app.tick();
        if instance
            .as_ref()
            .is_some_and(InstanceGuard::take_show_request)
        {
            let _ = app.dispatch("app.show", &serde_json::json!({}));
        }
        if let Some(child) = ui.as_mut()
            && child.try_wait().map_err(|e| e.to_string())?.is_some()
        {
            break;
        }
    }
    app.shutdown();
    if let Some(mut child) = ui {
        let _ = child.kill();
        let _ = child.wait();
    }
    Ok(())
}
fn main() {
    #[cfg(target_os = "macos")]
    if std::env::args().nth(1).as_deref() == Some("--keys") {
        let arguments: Vec<String> = std::env::args().skip(2).collect();
        if let Err(error) = herro_desktop::windows::keys::run(&arguments) {
            eprintln!("Herro shortcut helper: {error}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(target_os = "macos")]
    if let (Some("--ui-check"), Some(folder)) =
        (std::env::args().nth(1).as_deref(), std::env::args().nth(2))
    {
        return herro_desktop::windows::ui::check(&PathBuf::from(folder));
    }
    if let Err(error) = run() {
        eprintln!("Herro: {error}");
        let args: Vec<String> = std::env::args().skip(1).collect();
        let profile = args
            .windows(2)
            .find(|pair| pair[0] == "--profile")
            .map(|pair| PathBuf::from(&pair[1]))
            .or_else(|| std::env::var_os("HERRO_PROFILE").map(PathBuf::from))
            .or_else(herro_desktop::default_profile);
        if !args.iter().any(|arg| arg == "--rpc")
            && let Some(profile) = profile
            && profile.is_dir()
        {
            use std::io::Write;
            if let Ok(mut log) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(profile.join("herro-rust.log"))
            {
                let _ = writeln!(log, "Startup error: {error}");
            }
        }
        std::process::exit(1);
    }
}
