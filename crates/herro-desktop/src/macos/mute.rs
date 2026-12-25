//! Mutes the Mac's speakers while recording, then puts them back.
//!
//! Windows can mute each app by itself. macOS can only mute an output device
//! without extra recording permissions, so this mutes the current one. A note
//! on disk lets the next launch undo a mute that a crash left behind.
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::Duration;

/// Long enough for the start sound to finish first.
const START_SOUND: Duration = Duration::from_millis(220);
const DEFAULT_OUTPUT: u32 = u32::from_be_bytes(*b"dOut");
const MUTE: u32 = u32::from_be_bytes(*b"mute");
const GLOBAL: u32 = u32::from_be_bytes(*b"glob");
const OUTPUT: u32 = u32::from_be_bytes(*b"outp");
const SYSTEM: u32 = 1;

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

unsafe extern "C" {
    fn AudioObjectGetPropertyData(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> i32;
    fn AudioObjectSetPropertyData(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: u32,
        data: *const c_void,
    ) -> i32;
}

fn get(object: u32, selector: u32, scope: u32) -> Option<u32> {
    let address = Address {
        selector,
        scope,
        element: 0,
    };
    let (mut value, mut size) = (0u32, 4u32);
    // SAFETY: both properties are one 32-bit number, which is the size given.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &address,
            0,
            std::ptr::null(),
            &mut size,
            (&raw mut value).cast(),
        )
    };
    (status == 0 && size == 4).then_some(value)
}

fn set_mute(device: u32, on: bool) -> bool {
    let address = Address {
        selector: MUTE,
        scope: OUTPUT,
        element: 0,
    };
    let value = u32::from(on);
    // SAFETY: the mute property is one 32-bit number, passed with its size.
    unsafe {
        AudioObjectSetPropertyData(
            device,
            &address,
            0,
            std::ptr::null(),
            4,
            (&raw const value).cast(),
        ) == 0
    }
}

enum Command {
    Mute,
    Restore(SyncSender<()>),
}

pub struct AudioMuter {
    commands: SyncSender<Command>,
}

impl AudioMuter {
    pub fn new(profile: &Path) -> Result<Self, String> {
        let (commands, incoming) = mpsc::sync_channel(16);
        let note = profile.join("muted-output.txt");
        std::thread::Builder::new()
            .name("herro-mute".into())
            .spawn(move || run(incoming, note))
            .map_err(|error| format!("start audio muting: {error}"))?;
        Ok(Self { commands })
    }

    pub fn mute_others(&self) -> Result<(), String> {
        self.commands
            .try_send(Command::Mute)
            .map_err(|error| format!("queue audio muting: {error}"))
    }

    pub fn restore_now(&self) -> Result<(), String> {
        let (reply, done) = mpsc::sync_channel(1);
        self.commands
            .try_send(Command::Restore(reply))
            .map_err(|error| format!("queue audio restore: {error}"))?;
        done.recv_timeout(Duration::from_secs(1))
            .map_err(|error| format!("restore audio: {error}"))
    }
}

fn restore(muted: &mut Option<u32>, note: &Path) {
    if let Some(device) = muted.take() {
        set_mute(device, false);
        let _ = std::fs::remove_file(note);
    }
}

fn run(incoming: Receiver<Command>, note: PathBuf) {
    let mut muted: Option<u32> = std::fs::read_to_string(&note)
        .ok()
        .and_then(|text| text.trim().parse().ok());
    restore(&mut muted, &note);
    let mut waiting = false;
    loop {
        let command = if waiting {
            incoming.recv_timeout(START_SOUND)
        } else {
            incoming
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        };
        match command {
            Ok(Command::Mute) => waiting = muted.is_none(),
            Ok(Command::Restore(reply)) => {
                waiting = false;
                restore(&mut muted, &note);
                let _ = reply.send(());
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                waiting = false;
                // Some displays have no mute switch. Dictation still works.
                if let Some(device) = get(SYSTEM, DEFAULT_OUTPUT, GLOBAL)
                    && get(device, MUTE, OUTPUT) == Some(0)
                    && std::fs::write(&note, device.to_string()).is_ok()
                {
                    if set_mute(device, true) {
                        muted = Some(device);
                    } else {
                        let _ = std::fs::remove_file(&note);
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    restore(&mut muted, &note);
}
