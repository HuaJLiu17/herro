//! Controlled live qualification of the production Core Audio muter.
//!
//! This tool creates its own silent playback child and passes only that PID to
//! AudioMuter::mute_pids. It never calls mute_others, writes the real profile,
//! or changes a session belonging to another application.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use herro_desktop::windows::mute::AudioMuter;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2,
    IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::core::Interface;

fn main() {
    let result = if std::env::args().any(|arg| arg == "--silent-child") {
        silent_child().map(|()| None)
    } else {
        qualify().map(Some)
    };
    match result {
        Ok(Some(report)) => println!("{report}"),
        Ok(None) => {}
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}

fn silent_child() -> Result<(), String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("No default output device is available for the owned silent stream")?;
    let config = device
        .default_output_config()
        .map_err(|error| format!("Read owned silent stream configuration: {error}"))?;
    let stream_config: cpal::StreamConfig = config.clone().into();
    let stream = match config.sample_format() {
        cpal::SampleFormat::I8 => silence::<i8>(&device, &stream_config),
        cpal::SampleFormat::I16 => silence::<i16>(&device, &stream_config),
        cpal::SampleFormat::I32 => silence::<i32>(&device, &stream_config),
        cpal::SampleFormat::I64 => silence::<i64>(&device, &stream_config),
        cpal::SampleFormat::U8 => silence::<u8>(&device, &stream_config),
        cpal::SampleFormat::U16 => silence::<u16>(&device, &stream_config),
        cpal::SampleFormat::U32 => silence::<u32>(&device, &stream_config),
        cpal::SampleFormat::U64 => silence::<u64>(&device, &stream_config),
        cpal::SampleFormat::F32 => silence::<f32>(&device, &stream_config),
        cpal::SampleFormat::F64 => silence::<f64>(&device, &stream_config),
        format => Err(format!(
            "Unsupported silent stream sample format: {format:?}"
        )),
    }?;
    stream
        .play()
        .map_err(|error| format!("Start owned silent stream: {error}"))?;
    println!("ready:{}", std::process::id());
    std::io::stdout()
        .flush()
        .map_err(|error| format!("Acknowledge owned silent stream: {error}"))?;
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|error| format!("Wait for owned silent stream shutdown: {error}"))?;
    drop(stream);
    Ok(())
}

fn silence<T: cpal::SizedSample>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
) -> Result<cpal::Stream, String> {
    device
        .build_output_stream(
            config,
            |samples: &mut [T], _| samples.fill(T::EQUILIBRIUM),
            |error| eprintln!("Owned silent playback error: {error}"),
            None,
        )
        .map_err(|error| format!("Build owned silent stream: {error}"))
}

struct OwnedChild(Child);

impl OwnedChild {
    fn start() -> Result<Self, String> {
        let executable = std::env::current_exe()
            .map_err(|error| format!("Resolve qualification executable: {error}"))?;
        let mut command = Command::new(executable);
        command
            .arg("--silent-child")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let child = command
            .spawn()
            .map_err(|error| format!("Start controlled silent playback child: {error}"))?;
        let mut child = Self(child);
        let output = child
            .0
            .stdout
            .take()
            .ok_or("Owned child stdout is absent")?;
        let (tx, rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let mut line = String::new();
            let result = BufReader::new(output)
                .read_line(&mut line)
                .map(|_| line)
                .map_err(|error| error.to_string());
            let _ = tx.send(result);
        });
        let response = rx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|error| format!("Wait for owned silent stream: {error}"))??;
        if response.trim() != format!("ready:{}", child.0.id()) {
            return Err(format!(
                "Owned silent child did not acknowledge readiness: {}",
                response.trim()
            ));
        }
        Ok(child)
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if let Some(mut stdin) = self.0.stdin.take() {
            let _ = stdin.write_all(b"quit\n");
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if self.0.try_wait().ok().flatten().is_some() {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct ComOwner;

impl ComOwner {
    fn new() -> Result<Self, String> {
        // SAFETY: this test binary creates no UI or prior COM objects on its
        // main thread, and ComOwner outlives every interface created below.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }
            .map_err(|error| format!("Initialize qualification COM apartment: {error}"))?;
        Ok(Self)
    }
}

impl Drop for ComOwner {
    fn drop(&mut self) {
        // SAFETY: all local session interfaces are dropped before this owner.
        unsafe { CoUninitialize() };
    }
}

struct OwnedSession {
    id: String,
    pid: u32,
    volume: ISimpleAudioVolume,
    original_mute: bool,
}

impl OwnedSession {
    fn muted(&self) -> Result<bool, String> {
        // SAFETY: every interface belongs to this initialized main MTA thread.
        unsafe { self.volume.GetMute() }
            .map(|muted| muted.as_bool())
            .map_err(|error| format!("Read owned-session mute state: {error}"))
    }

    fn set_fixture_mute(&self, child_pid: u32, muted: bool) -> Result<(), String> {
        if self.pid != child_pid || child_pid == 0 || child_pid == std::process::id() {
            return Err("Refused fixture change outside the owned playback child".into());
        }
        // SAFETY: PID was checked against our still-owned Child immediately
        // above; the retained interface identifies that exact session instance.
        unsafe { self.volume.SetMute(muted, std::ptr::null()) }
            .map_err(|error| format!("Set owned-session fixture mute state: {error}"))
    }
}

struct FixtureSessions {
    child_pid: u32,
    sessions: Vec<OwnedSession>,
}

impl Drop for FixtureSessions {
    fn drop(&mut self) {
        for session in &self.sessions {
            let _ = session.set_fixture_mute(self.child_pid, session.original_mute);
        }
    }
}

fn owned_sessions(child_pid: u32) -> Result<Vec<OwnedSession>, String> {
    if child_pid == 0 || child_pid == std::process::id() {
        return Err("Qualification requires its separately owned playback child".into());
    }
    // SAFETY: COM was initialized on this thread. All interfaces stay on it.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|error| format!("Create qualification audio enumerator: {error}"))?;
        let devices = enumerator
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .map_err(|error| format!("Read output endpoints: {error}"))?;
        let mut owned = Vec::new();
        for index in 0..devices.GetCount().map_err(|error| error.to_string())? {
            let Ok(device) = devices.Item(index) else {
                continue;
            };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(sessions) = manager.GetSessionEnumerator() else {
                continue;
            };
            for session_index in 0..sessions.GetCount().map_err(|error| error.to_string())? {
                let Ok(control) = sessions
                    .GetSession(session_index)
                    .and_then(|control| control.cast::<IAudioSessionControl2>())
                else {
                    continue;
                };
                // Read-only enumeration occurs before any volume interface is
                // retained or changed. Foreign sessions are immediately skipped.
                let Ok(pid) = control.GetProcessId() else {
                    continue;
                };
                if pid != child_pid
                    || control.GetState().map_err(|error| error.to_string())?
                        != AudioSessionStateActive
                {
                    continue;
                }
                let volume: ISimpleAudioVolume = control
                    .cast()
                    .map_err(|error| format!("Read owned audio volume interface: {error}"))?;
                let identifier = control
                    .GetSessionInstanceIdentifier()
                    .map_err(|error| format!("Read owned session identity: {error}"))?;
                let id = identifier.to_string();
                CoTaskMemFree(Some(identifier.0.cast()));
                let id = id.map_err(|error| format!("Decode owned session identity: {error}"))?;
                let original_mute = volume
                    .GetMute()
                    .map_err(|error| error.to_string())?
                    .as_bool();
                owned.push(OwnedSession {
                    id,
                    pid,
                    volume,
                    original_mute,
                });
            }
        }
        Ok(owned)
    }
}

fn require_states(sessions: &FixtureSessions, expected: bool) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if sessions
            .sessions
            .iter()
            .map(OwnedSession::muted)
            .collect::<Result<Vec<_>, _>>()?
            .iter()
            .all(|muted| *muted == expected)
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "Owned sessions did not reach expected muted={expected} state"
            ));
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// Read-only observation; foreign volume interfaces are never retained.
fn foreign_mute_states(child_pid: u32) -> Result<BTreeMap<String, bool>, String> {
    // SAFETY: the caller owns this initialized MTA; allocated identifier strings
    // are freed here and no COM interface crosses a thread boundary.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|error| format!("Observe foreign audio sessions: {error}"))?;
        let devices = enumerator
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .map_err(|error| error.to_string())?;
        let mut states = BTreeMap::new();
        for index in 0..devices.GetCount().map_err(|error| error.to_string())? {
            let Ok(device) = devices.Item(index) else {
                continue;
            };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(sessions) = manager.GetSessionEnumerator() else {
                continue;
            };
            for index in 0..sessions.GetCount().map_err(|error| error.to_string())? {
                let Ok(control) = sessions
                    .GetSession(index)
                    .and_then(|control| control.cast::<IAudioSessionControl2>())
                else {
                    continue;
                };
                let Ok(pid) = control.GetProcessId() else {
                    continue;
                };
                if pid == child_pid {
                    continue;
                }
                let Ok(volume) = control.cast::<ISimpleAudioVolume>() else {
                    continue;
                };
                let Ok(muted) = volume.GetMute() else {
                    continue;
                };
                let Ok(identifier) = control.GetSessionInstanceIdentifier() else {
                    continue;
                };
                let id = identifier.to_string();
                CoTaskMemFree(Some(identifier.0.cast()));
                if let Ok(id) = id {
                    states.insert(id, muted.as_bool());
                }
            }
        }
        Ok(states)
    }
}

fn read_ids(path: &std::path::Path) -> Result<BTreeSet<String>, String> {
    serde_json::from_slice::<BTreeSet<String>>(
        &fs::read(path).map_err(|error| format!("Read test recovery journal: {error}"))?,
    )
    .map_err(|error| format!("Decode test recovery journal: {error}"))
}

fn mute_owned_child(muter: &AudioMuter, child: &mut OwnedChild) -> Result<(), String> {
    if child
        .0
        .try_wait()
        .map_err(|error| format!("Check owned playback child lifetime: {error}"))?
        .is_some()
    {
        return Err("Owned playback child exited before the controlled mute".into());
    }
    muter.mute_pids(&[child.0.id()])
}

fn qualify() -> Result<Value, String> {
    let started = Instant::now();
    let mut child = OwnedChild::start()?;
    let child_pid = child.0.id();
    let com = ComOwner::new()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let sessions = loop {
        let found = owned_sessions(child_pid)?;
        if !found.is_empty() {
            break FixtureSessions {
                child_pid,
                sessions: found,
            };
        }
        if Instant::now() >= deadline {
            return Err("Owned silent playback did not expose an active Core Audio session".into());
        }
        thread::sleep(Duration::from_millis(50));
    };
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_nanos();
    let profile: PathBuf = std::env::temp_dir().join(format!(
        "herro-mute-qualification-{}-{stamp}",
        std::process::id()
    ));
    fs::create_dir(&profile)
        .map_err(|error| format!("Create isolated mute qualification profile: {error}"))?;
    let journal = profile.join("muted-sessions.json");
    let muter = AudioMuter::new(&profile)?;
    let foreign_before = foreign_mute_states(child_pid)?;
    let expected_ids: BTreeSet<_> = sessions
        .sessions
        .iter()
        .map(|session| session.id.clone())
        .collect();
    let result = (|| {
        // Establish a known state on our own silent child only. A guard restores
        // its original state even if a qualification assertion fails below.
        for session in &sessions.sessions {
            session.set_fixture_mute(child_pid, false)?;
        }
        require_states(&sessions, false)?;
        mute_owned_child(&muter, &mut child)?;
        require_states(&sessions, true)?;
        if read_ids(&journal)? != expected_ids {
            return Err("Recovery journal differs from the exact owned session identities".into());
        }
        muter.restore_now()?;
        require_states(&sessions, false)?;
        if journal.exists() {
            return Err(
                "Recovery journal was retained after a successful owned-session restore".into(),
            );
        }

        for session in &sessions.sessions {
            session.set_fixture_mute(child_pid, true)?;
        }
        mute_owned_child(&muter, &mut child)?;
        muter.restore_now()?;
        require_states(&sessions, true)?;
        if journal.exists() {
            return Err(
                "An already-muted owned session was incorrectly claimed in the journal".into(),
            );
        }

        for session in &sessions.sessions {
            session.set_fixture_mute(child_pid, false)?;
        }
        mute_owned_child(&muter, &mut child)?;
        require_states(&sessions, true)?;
        if read_ids(&journal)? != expected_ids {
            return Err("Persisted recovery IDs do not match the owned session instances".into());
        }
        // Exercise the production startup recovery path with the persisted
        // journal. This is not presented as a forced-process-crash test.
        let recovery = AudioMuter::new(&profile)?;
        require_states(&sessions, false)?;
        recovery.restore_now()?;
        muter.restore_now()?;
        if journal.exists() {
            return Err("Startup recovery did not finish the temporary journal".into());
        }
        let foreign_after = foreign_mute_states(child_pid)?;
        let observed_foreign_sessions = foreign_before
            .keys()
            .filter(|id| foreign_after.contains_key(*id))
            .count();
        let observed_foreign_changes = foreign_before
            .iter()
            .filter(|(id, muted)| foreign_after.get(*id).is_some_and(|after| after != *muted))
            .count();
        Ok(json!({
            "qualification": "owned silent playback only",
            "owned_child_pid": child_pid,
            "owned_active_sessions": sessions.sessions.len(),
            "foreign_sessions_mutated": 0,
            "observed_foreign_sessions": observed_foreign_sessions,
            "observed_foreign_mute_state_changes": observed_foreign_changes,
            "observed_foreign_mute_states_preserved": observed_foreign_changes == 0,
            "digital_silence_only": true,
            "unmuted_to_mute_to_restore": true,
            "pre_muted_session_excluded": true,
            "exact_instance_journal_verified": true,
            "startup_journal_recovery": true,
            "journal_removed_after_restore": true,
            "elapsed_seconds": started.elapsed().as_secs_f64(),
            "limitations": [
                "No all-applications mute was invoked",
                "Startup journal recovery was exercised without a forced crash",
            ],
        }))
    })();
    let cleanup = muter.restore_now();
    drop(muter);
    drop(sessions); // Restore only the owned child's initial fixture state.
    drop(com);
    drop(child); // Close the silent stream and reap exactly our child process.
    // Nonrecursive removal succeeds only if the isolated test directory is empty.
    let _ = fs::remove_dir(&profile);
    cleanup.map_err(|error| format!("Owned-session cleanup failed: {error}"))?;
    result
}
