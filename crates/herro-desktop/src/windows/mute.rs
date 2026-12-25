//! Thread-affine Windows audio-session muting with a compatible recovery journal.
//!
//! Native interfaces are created, used and released on the one MTA owner thread.
//! Messages contain only owned Rust data. Journal intent is flushed before a
//! session is muted, so a process crash cannot lose the information needed to
//! restore a session on the next launch.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{
    AudioSessionStateActive, DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2,
    IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, eRender,
};
use windows::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::core::{Interface, PCWSTR};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_JOURNAL_BYTES: u64 = 1_048_576;
const MAX_JOURNAL_IDS: usize = 4096;

type Reply = SyncSender<Result<(), String>>;

enum Command {
    Mute {
        only_pids: Option<BTreeSet<u32>>,
        deadline: Instant,
        reply: Reply,
    },
    Restore {
        deadline: Instant,
        reply: Option<Reply>,
    },
}

/// A bounded message client. No COM pointer crosses this object's channel.
#[derive(Clone)]
pub struct AudioMuter {
    tx: SyncSender<Command>,
}

impl AudioMuter {
    pub fn new(profile: &Path) -> Result<Self, String> {
        let profile = profile.to_path_buf();
        let (tx, rx) = mpsc::sync_channel(16);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("herro-audio-sessions".into())
            .spawn(move || owner_thread(profile, rx, ready_tx))
            .map_err(|err| format!("start audio-session owner: {err}"))?;
        ready_rx
            .recv_timeout(COMMAND_TIMEOUT)
            .map_err(|err| format!("initialize audio-session owner: {err}"))??;
        Ok(Self { tx })
    }

    pub fn mute_others(&self) -> Result<(), String> {
        self.mute_selected(None)
    }

    /// Limits changes to an explicitly supplied set, for controlled audio tests.
    pub fn mute_pids(&self, pids: &[u32]) -> Result<(), String> {
        self.mute_selected(Some(pids.iter().copied().collect()))
    }

    fn mute_selected(&self, only_pids: Option<BTreeSet<u32>>) -> Result<(), String> {
        let (reply, receiver) = mpsc::sync_channel(1);
        self.tx
            .try_send(Command::Mute {
                only_pids,
                deadline: Instant::now() + COMMAND_TIMEOUT,
                reply,
            })
            .map_err(|err| format!("queue audio mute: {err}"))?;
        receiver
            .recv_timeout(COMMAND_TIMEOUT + Duration::from_millis(100))
            .map_err(|err| format!("wait for audio mute: {err}"))?
    }

    /// Queue restoration without blocking the caller.
    pub fn restore(&self) -> Result<(), String> {
        self.tx
            .try_send(Command::Restore {
                deadline: Instant::now() + COMMAND_TIMEOUT,
                reply: None,
            })
            .map_err(|err| format!("queue audio restore: {err}"))
    }

    /// Restore and wait for the owner thread, used before application shutdown.
    pub fn restore_now(&self) -> Result<(), String> {
        let (reply, receiver) = mpsc::sync_channel(1);
        self.tx
            .try_send(Command::Restore {
                deadline: Instant::now() + COMMAND_TIMEOUT,
                reply: Some(reply),
            })
            .map_err(|err| format!("queue immediate audio restore: {err}"))?;
        receiver
            .recv_timeout(COMMAND_TIMEOUT + Duration::from_millis(100))
            .map_err(|err| format!("wait for audio restore: {err}"))?
    }
}

fn owner_thread(profile: PathBuf, rx: Receiver<Command>, ready: Reply) {
    // SAFETY: this fresh thread owns no COM apartment. It creates and drops every
    // Core Audio interface before balancing its successful COM initialization.
    if let Err(err) = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() } {
        let _ = ready.send(Err(format!("initialize audio COM apartment: {err}")));
        return;
    }
    {
        let initialized = NativeBackend::new().and_then(|backend| {
            let state = MuteState::new(profile.join("muted-sessions.json"))?;
            Ok((backend, state))
        });
        match initialized {
            Err(err) => {
                let _ = ready.send(Err(err));
            }
            Ok((mut backend, mut state)) => {
                if let Err(err) = state.restore(&mut backend, Instant::now() + COMMAND_TIMEOUT) {
                    eprintln!("audio recovery deferred: {err}");
                }
                let _ = ready.send(Ok(()));
                while let Ok(command) = rx.recv() {
                    match command {
                        Command::Mute {
                            only_pids,
                            deadline,
                            reply,
                        } => {
                            let result = state.mute(&mut backend, only_pids.as_ref(), deadline);
                            let _ = reply.send(result);
                        }
                        Command::Restore { deadline, reply } => {
                            let result = state.restore(&mut backend, deadline);
                            if let Some(reply) = reply {
                                let _ = reply.send(result);
                            } else if let Err(err) = result {
                                eprintln!("audio restore deferred: {err}");
                            }
                        }
                    }
                }
                let _ = state.restore(&mut backend, Instant::now() + COMMAND_TIMEOUT);
            }
        }
    }
    // SAFETY: all interface owners above have been dropped on this thread.
    unsafe { CoUninitialize() };
}

#[derive(Clone, Debug)]
struct SessionInfo {
    id: String,
    pid: u32,
    active: bool,
    muted: bool,
}

trait AudioBackend {
    fn sessions(&mut self) -> Result<Vec<SessionInfo>, String>;
    fn set_mute(&mut self, id: &str, muted: bool) -> Result<(), String>;
    fn own_pid(&self) -> u32;
}

struct NativeBackend {
    enumerator: IMMDeviceEnumerator,
    volumes: BTreeMap<String, ISimpleAudioVolume>,
}

impl NativeBackend {
    fn new() -> Result<Self, String> {
        // SAFETY: called only by the initialized MTA owner; the interface never
        // leaves that thread and is dropped before CoUninitialize.
        let enumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|err| format!("create audio endpoint enumerator: {err}"))?;
        Ok(Self {
            enumerator,
            volumes: BTreeMap::new(),
        })
    }
}

impl AudioBackend for NativeBackend {
    fn sessions(&mut self) -> Result<Vec<SessionInfo>, String> {
        self.volumes.clear();
        // SAFETY: endpoint and session interfaces have owner-thread affinity;
        // they are used only during this method and in this thread's map.
        unsafe {
            let devices = self
                .enumerator
                .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
                .map_err(|err| format!("enumerate active output devices: {err}"))?;
            let count = devices
                .GetCount()
                .map_err(|err| format!("count output devices: {err}"))?;
            let mut result = Vec::new();
            for index in 0..count {
                let Ok(device) = devices.Item(index) else {
                    continue;
                };
                let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                    continue;
                };
                let Ok(sessions) = manager.GetSessionEnumerator() else {
                    continue;
                };
                let Ok(session_count) = sessions.GetCount() else {
                    continue;
                };
                for session_index in 0..session_count {
                    let Ok(control) = sessions.GetSession(session_index) else {
                        continue;
                    };
                    let Ok(control) = control.cast::<IAudioSessionControl2>() else {
                        continue;
                    };
                    let Ok(volume) = control.cast::<ISimpleAudioVolume>() else {
                        continue;
                    };
                    let Ok(identifier) = control.GetSessionInstanceIdentifier() else {
                        continue;
                    };
                    let id = identifier.to_string();
                    // GetSessionInstanceIdentifier allocates with CoTaskMemAlloc.
                    CoTaskMemFree(Some(identifier.0.cast()));
                    let Ok(id) = id else { continue };
                    let (Ok(pid), Ok(state), Ok(muted)) =
                        (control.GetProcessId(), control.GetState(), volume.GetMute())
                    else {
                        continue;
                    };
                    self.volumes.insert(id.clone(), volume);
                    result.push(SessionInfo {
                        id,
                        pid,
                        active: state == AudioSessionStateActive,
                        muted: muted.as_bool(),
                    });
                }
            }
            Ok(result)
        }
    }

    fn set_mute(&mut self, id: &str, muted: bool) -> Result<(), String> {
        let volume = self
            .volumes
            .get(id)
            .ok_or("audio session disappeared before update")?;
        // SAFETY: this interface is retained only in the MTA owner's map, and
        // a null event-context GUID is permitted by ISimpleAudioVolume::SetMute.
        unsafe { volume.SetMute(muted, std::ptr::null()) }
            .map_err(|err| format!("change audio-session mute state: {err}"))
    }

    fn own_pid(&self) -> u32 {
        std::process::id()
    }
}

struct MuteState {
    journal: PathBuf,
    recovery_ids: BTreeSet<String>,
    capture_ids: BTreeSet<String>,
}

impl MuteState {
    fn new(journal: PathBuf) -> Result<Self, String> {
        let recovery_ids = read_journal(&journal)?;
        Ok(Self {
            journal,
            recovery_ids,
            capture_ids: BTreeSet::new(),
        })
    }

    fn mute<B: AudioBackend>(
        &mut self,
        backend: &mut B,
        only_pids: Option<&BTreeSet<u32>>,
        deadline: Instant,
    ) -> Result<(), String> {
        if !self.capture_ids.is_empty() {
            return Ok(());
        }
        let sessions = backend.sessions()?;
        for session in sessions {
            check_deadline(deadline)?;
            if session.pid == 0
                || session.pid == backend.own_pid()
                || !session.active
                || session.muted
                || only_pids.is_some_and(|pids| !pids.contains(&session.pid))
            {
                continue;
            }
            // Record intent before the state change; if the process dies after
            // SetMute, recovery still knows exactly which instance to restore.
            let inserted = self.recovery_ids.insert(session.id.clone());
            if let Err(err) = write_journal(&self.journal, &self.recovery_ids) {
                if inserted {
                    self.recovery_ids.remove(&session.id);
                }
                return Err(err);
            }
            if let Err(err) = check_deadline(deadline) {
                if inserted {
                    self.recovery_ids.remove(&session.id);
                }
                write_journal(&self.journal, &self.recovery_ids)?;
                return Err(err);
            }
            if backend.set_mute(&session.id, true).is_ok() {
                self.capture_ids.insert(session.id);
            } else {
                self.recovery_ids.remove(&session.id);
                write_journal(&self.journal, &self.recovery_ids)?;
            }
        }
        Ok(())
    }

    fn restore<B: AudioBackend>(
        &mut self,
        backend: &mut B,
        deadline: Instant,
    ) -> Result<(), String> {
        if self.recovery_ids.is_empty() {
            return Ok(());
        }
        let sessions = backend.sessions()?;
        let mut failures = 0;
        for session in sessions {
            check_deadline(deadline)?;
            if !self.recovery_ids.contains(&session.id) {
                continue;
            }
            if !session.muted || backend.set_mute(&session.id, false).is_ok() {
                self.recovery_ids.remove(&session.id);
                self.capture_ids.remove(&session.id);
            } else {
                failures += 1;
            }
        }
        // An unplugged endpoint can reappear. Retain unmatched recovery IDs
        // rather than deleting the only record needed to recover its sessions.
        self.capture_ids.clear();
        write_journal(&self.journal, &self.recovery_ids)?;
        if failures > 0 {
            Err(format!(
                "{failures} audio sessions could not be restored; journal retained"
            ))
        } else {
            Ok(())
        }
    }
}

fn check_deadline(deadline: Instant) -> Result<(), String> {
    if Instant::now() > deadline {
        Err("audio-session operation expired before mutation".into())
    } else {
        Ok(())
    }
}

fn read_journal(path: &Path) -> Result<BTreeSet<String>, String> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(err) => return Err(format!("inspect audio recovery journal: {err}")),
    };
    if metadata.len() > MAX_JOURNAL_BYTES {
        return Err("audio recovery journal exceeds size limit".into());
    }
    let bytes = fs::read(path).map_err(|err| format!("read audio recovery journal: {err}"))?;
    let ids: Vec<String> = serde_json::from_slice(&bytes)
        .map_err(|err| format!("invalid audio recovery journal; original preserved: {err}"))?;
    if ids.len() > MAX_JOURNAL_IDS || ids.iter().any(|id| id.is_empty() || id.len() > 16_384) {
        return Err("audio recovery journal contains invalid session identifiers".into());
    }
    Ok(ids.into_iter().collect())
}

fn write_journal(path: &Path, ids: &BTreeSet<String>) -> Result<(), String> {
    if ids.is_empty() {
        return match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(format!("remove completed audio recovery journal: {err}")),
        };
    }
    if ids.len() > MAX_JOURNAL_IDS {
        return Err("audio recovery journal session limit reached".into());
    }
    let bytes =
        serde_json::to_vec(ids).map_err(|err| format!("encode audio recovery journal: {err}"))?;
    if bytes.len() as u64 > MAX_JOURNAL_BYTES {
        return Err("audio recovery journal exceeds size limit".into());
    }
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&temporary)
        .map_err(|err| format!("stage audio recovery journal: {err}"))?;
    file.write_all(&bytes)
        .and_then(|()| file.sync_all())
        .map_err(|err| format!("flush audio recovery journal: {err}"))?;
    drop(file);
    let source: Vec<u16> = temporary.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: both nul-terminated paths live through this synchronous call;
    // replacement changes only the selected profile's recovery journal.
    unsafe {
        MoveFileExW(
            PCWSTR(source.as_ptr()),
            PCWSTR(destination.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|err| format!("replace audio recovery journal atomically: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeBackend {
        sessions: Vec<SessionInfo>,
        changed: Vec<(String, bool)>,
        fail: bool,
    }
    impl AudioBackend for FakeBackend {
        fn sessions(&mut self) -> Result<Vec<SessionInfo>, String> {
            Ok(self.sessions.clone())
        }
        fn set_mute(&mut self, id: &str, muted: bool) -> Result<(), String> {
            if self.fail {
                return Err("device disappeared".into());
            }
            self.changed.push((id.into(), muted));
            if let Some(session) = self.sessions.iter_mut().find(|session| session.id == id) {
                session.muted = muted
            }
            Ok(())
        }
        fn own_pid(&self) -> u32 {
            7
        }
    }

    fn profile(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "herro-mute-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        fs::create_dir_all(&path).expect("create isolated test profile");
        path
    }
    fn session(id: &str, pid: u32, active: bool, muted: bool) -> SessionInfo {
        SessionInfo {
            id: id.into(),
            pid,
            active,
            muted,
        }
    }

    #[test]
    fn only_active_unmuted_other_sessions_change_and_restore() {
        let path = profile("selection");
        let mut state = MuteState::new(path.join("muted-sessions.json")).unwrap();
        let mut backend = FakeBackend {
            sessions: vec![
                session("music", 12, true, false),
                session("pre-muted", 13, true, true),
                session("self", 7, true, false),
                session("system", 0, true, false),
                session("idle", 14, false, false),
            ],
            changed: Vec::new(),
            fail: false,
        };
        state
            .mute(&mut backend, None, Instant::now() + COMMAND_TIMEOUT)
            .unwrap();
        assert_eq!(backend.changed, vec![("music".into(), true)]);
        assert_eq!(
            read_journal(&state.journal).unwrap(),
            BTreeSet::from(["music".into()])
        );
        state
            .mute(&mut backend, None, Instant::now() + COMMAND_TIMEOUT)
            .unwrap();
        assert_eq!(backend.changed.len(), 1);
        state
            .restore(&mut backend, Instant::now() + COMMAND_TIMEOUT)
            .unwrap();
        assert_eq!(backend.changed[1], ("music".into(), false));
        assert!(!state.journal.exists());
    }

    #[test]
    fn recovery_only_restores_exact_instances_and_keeps_disconnected_ids() {
        let path = profile("recovery");
        let journal = path.join("muted-sessions.json");
        fs::write(&journal, br#"["old-instance","unplugged"]"#).unwrap();
        let mut state = MuteState::new(journal).unwrap();
        let mut backend = FakeBackend {
            sessions: vec![
                session("old-instance", 22, true, true),
                session("new-instance", 22, true, true),
            ],
            changed: vec![],
            fail: false,
        };
        state
            .restore(&mut backend, Instant::now() + COMMAND_TIMEOUT)
            .unwrap();
        assert_eq!(backend.changed, vec![("old-instance".into(), false)]);
        assert_eq!(
            read_journal(&state.journal).unwrap(),
            BTreeSet::from(["unplugged".into()])
        );
    }

    #[test]
    fn failed_restore_retains_journal_and_expired_work_never_mutes() {
        let path = profile("failure");
        let journal = path.join("muted-sessions.json");
        fs::write(&journal, br#"["music"]"#).unwrap();
        let mut state = MuteState::new(journal).unwrap();
        let mut backend = FakeBackend {
            sessions: vec![session("music", 22, true, true)],
            changed: vec![],
            fail: true,
        };
        assert!(
            state
                .restore(&mut backend, Instant::now() + COMMAND_TIMEOUT)
                .is_err()
        );
        assert!(state.journal.exists());
        backend.fail = false;
        backend.sessions[0].muted = false;
        assert!(
            state
                .mute(&mut backend, None, Instant::now() - Duration::from_secs(1))
                .is_err()
        );
        assert!(backend.changed.is_empty());
    }

    #[test]
    fn pid_filter_and_legacy_json_format_roundtrip() {
        let path = profile("pid-filter");
        let mut state = MuteState::new(path.join("muted-sessions.json")).unwrap();
        let mut backend = FakeBackend {
            sessions: vec![
                session("wanted", 22, true, false),
                session("untouched", 23, true, false),
            ],
            changed: vec![],
            fail: false,
        };
        state
            .mute(
                &mut backend,
                Some(&BTreeSet::from([22])),
                Instant::now() + COMMAND_TIMEOUT,
            )
            .unwrap();
        assert_eq!(backend.changed, vec![("wanted".into(), true)]);
        let values: Vec<String> =
            serde_json::from_slice(&fs::read(&state.journal).unwrap()).unwrap();
        assert_eq!(values, vec!["wanted"]);
        fs::write(&state.journal, b"invalid-json").unwrap();
        assert!(read_journal(&state.journal).is_err());
        assert_eq!(fs::read(&state.journal).unwrap(), b"invalid-json");
    }

    #[test]
    fn journal_failure_prevents_mutation_and_does_not_claim_ownership() {
        let path = profile("journal-failure");
        let mut state =
            MuteState::new(path.join("absent-parent").join("muted-sessions.json")).unwrap();
        let mut backend = FakeBackend {
            sessions: vec![session("music", 22, true, false)],
            changed: vec![],
            fail: false,
        };
        assert!(
            state
                .mute(&mut backend, None, Instant::now() + COMMAND_TIMEOUT)
                .is_err()
        );
        assert!(backend.changed.is_empty());
        assert!(state.recovery_ids.is_empty());
    }

    #[test]
    fn intent_is_persistent_before_backend_mutates() {
        let path = profile("write-ahead");
        let journal = path.join("muted-sessions.json");
        struct JournalCheckingBackend {
            journal: PathBuf,
            checked: bool,
        }
        impl AudioBackend for JournalCheckingBackend {
            fn sessions(&mut self) -> Result<Vec<SessionInfo>, String> {
                Ok(vec![session("music", 22, true, false)])
            }
            fn set_mute(&mut self, id: &str, muted: bool) -> Result<(), String> {
                assert!(muted);
                assert!(read_journal(&self.journal).unwrap().contains(id));
                self.checked = true;
                Ok(())
            }
            fn own_pid(&self) -> u32 {
                7
            }
        }
        let mut state = MuteState::new(journal.clone()).unwrap();
        let mut backend = JournalCheckingBackend {
            journal,
            checked: false,
        };
        state
            .mute(&mut backend, None, Instant::now() + COMMAND_TIMEOUT)
            .unwrap();
        assert!(backend.checked);
    }
}
