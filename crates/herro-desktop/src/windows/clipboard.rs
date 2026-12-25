//! Clipboard/input transactions owned by one STA thread.
//!
//! Native handles never cross the actor boundary. A snapshot materializes every
//! advertised format before EmptyClipboard; unsupported/delayed formats cause a
//! reviewable error rather than silently dropping the user's clipboard data.
use serde_json::{Value, json};
use std::mem::size_of;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND, SetLastError, WIN32_ERROR,
};
use windows::Win32::Graphics::Gdi::{
    CopyEnhMetaFileW, DeleteEnhMetaFile, DeleteMetaFile, DeleteObject, HENHMETAFILE, HGDIOBJ,
    HMETAFILE,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{
    CLIPBOARD_FORMAT, OleDuplicateData, OleInitialize, OleUninitialize,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GetForegroundWindow, HWND_MESSAGE, MSG,
    PM_REMOVE, PeekMessageW, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE,
};
use windows::core::{PCWSTR, w};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);
const RESTORE_DELAY: Duration = Duration::from_millis(600);
const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;
const MAX_FORMATS: usize = 256;
const OWN_INPUT_MARKER: usize = 0x4845_5252;

type Reply = SyncSender<Result<Value, String>>;

enum Command {
    Paste {
        text: String,
        restore: bool,
        caret_to_end: bool,
        expected_hwnd: u64,
        deadline: Instant,
        cancel: Arc<AtomicBool>,
        reply: Reply,
    },
    CaretToEnd {
        deadline: Instant,
        expected_hwnd: u64,
        cancel: Arc<AtomicBool>,
        reply: Reply,
    },
    Restore {
        reply: Reply,
    },
}

/// Thread-safe handle; all clipboard, OLE and HWND work stays on its owner STA.
#[derive(Clone)]
pub struct ClipboardService {
    tx: SyncSender<Command>,
}

impl ClipboardService {
    pub fn new() -> Result<Self, String> {
        let (tx, rx) = mpsc::sync_channel(16);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("herro-clipboard-sta".into())
            .spawn(move || {
                let mut owner = match Owner::new() {
                    Ok(owner) => {
                        let _ = ready_tx.send(Ok(()));
                        owner
                    }
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                        return;
                    }
                };
                owner.run(rx);
            })
            .map_err(|error| format!("start clipboard owner thread: {error}"))?;
        ready_rx
            .recv_timeout(COMMAND_TIMEOUT)
            .map_err(|error| format!("initialize clipboard owner: {error}"))??;
        Ok(Self { tx })
    }

    pub fn paste(&self, text: &str, restore: bool, caret_to_end: bool) -> Result<Value, String> {
        // SAFETY: GetForegroundWindow returns an opaque process-independent identity.
        let hwnd = unsafe { GetForegroundWindow().0 as usize as u64 };
        self.paste_guarded(text, restore, caret_to_end, hwnd)
    }

    pub fn paste_guarded(
        &self,
        text: &str,
        restore: bool,
        caret_to_end: bool,
        expected_hwnd: u64,
    ) -> Result<Value, String> {
        self.paste_guarded_cancelled(
            text,
            restore,
            caret_to_end,
            expected_hwnd,
            Arc::new(AtomicBool::new(false)),
        )
    }

    /// A caller-owned cancellation flag revokes queued/staged input immediately.
    /// Cancellation never prevents restoration of already staged clipboard data.
    pub fn paste_guarded_cancelled(
        &self,
        text: &str,
        restore: bool,
        caret_to_end: bool,
        expected_hwnd: u64,
        cancel: Arc<AtomicBool>,
    ) -> Result<Value, String> {
        check_operation(Instant::now() + COMMAND_TIMEOUT, &cancel)?;
        if text.is_empty() {
            return Ok(json!({"input_sent": 0, "verified": false, "empty": true}));
        }
        if text.encode_utf16().count() > 1_000_000 {
            return Err("dictation exceeds the clipboard transaction limit".into());
        }
        let (reply, receive) = mpsc::sync_channel(1);
        self.tx
            .try_send(Command::Paste {
                text: text.to_owned(),
                restore,
                caret_to_end,
                expected_hwnd,
                deadline: Instant::now() + COMMAND_TIMEOUT,
                cancel: cancel.clone(),
                reply,
            })
            .map_err(|error| format!("queue clipboard transaction: {error}"))?;
        receive
            .recv_timeout(COMMAND_TIMEOUT + Duration::from_millis(200))
            .map_err(|error| {
                cancel.store(true, Ordering::SeqCst);
                format!("clipboard transaction timed out; input must not be retried: {error}")
            })?
    }

    pub fn caret_to_end(&self) -> Result<(), String> {
        // SAFETY: Capture the destination now, so a queued action cannot move a
        // different foreground field after the user has switched windows.
        let expected_hwnd = unsafe { GetForegroundWindow().0 as usize as u64 };
        self.caret_to_end_guarded(expected_hwnd, Arc::new(AtomicBool::new(false)))
    }

    pub fn caret_to_end_guarded(
        &self,
        expected_hwnd: u64,
        cancel: Arc<AtomicBool>,
    ) -> Result<(), String> {
        check_operation(Instant::now() + COMMAND_TIMEOUT, &cancel)?;
        let (reply, receive) = mpsc::sync_channel(1);
        self.tx
            .try_send(Command::CaretToEnd {
                deadline: Instant::now() + COMMAND_TIMEOUT,
                expected_hwnd,
                cancel: cancel.clone(),
                reply,
            })
            .map_err(|error| format!("queue caret movement: {error}"))?;
        receive
            .recv_timeout(COMMAND_TIMEOUT + Duration::from_millis(200))
            .map_err(|error| {
                cancel.store(true, Ordering::SeqCst);
                format!("caret movement timed out; input must not be retried: {error}")
            })??;
        Ok(())
    }

    /// Finish a pending clipboard restoration before the process exits.
    /// This never sends input and cannot overwrite a subsequent clipboard copy.
    pub fn restore_now(&self) -> Result<(), String> {
        let (reply, receive) = mpsc::sync_channel(1);
        self.tx
            .try_send(Command::Restore { reply })
            .map_err(|error| format!("queue clipboard restoration: {error}"))?;
        receive
            .recv_timeout(COMMAND_TIMEOUT)
            .map_err(|error| format!("wait for clipboard restoration: {error}"))??;
        Ok(())
    }
}

struct Owner {
    hwnd: HWND,
    exclude_format: u32,
    token_format: u32,
    generation: u64,
    pending: Option<Pending>,
}

struct Pending {
    formats: Vec<OwnedFormat>,
    token: Vec<u8>,
    sequence: u32,
    restore_at: Instant,
}

impl Owner {
    fn new() -> Result<Self, String> {
        // SAFETY: This thread is created exclusively for this STA. Its hidden
        // message-only window and all OLE resources are destroyed on this thread.
        unsafe {
            OleInitialize(None).map_err(|error| format!("initialize clipboard STA: {error}"))?;
            let hwnd = match CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("Herro clipboard owner"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            ) {
                Ok(hwnd) => hwnd,
                Err(error) => {
                    OleUninitialize();
                    return Err(format!("create clipboard owner window: {error}"));
                }
            };
            let exclude_format =
                RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"));
            let token_format = RegisterClipboardFormatW(w!("Herro.ClipboardTransaction"));
            if exclude_format == 0 || token_format == 0 {
                let _ = DestroyWindow(hwnd);
                OleUninitialize();
                return Err("register private clipboard formats failed".into());
            }
            Ok(Self {
                hwnd,
                exclude_format,
                token_format,
                generation: 0,
                pending: None,
            })
        }
    }

    fn run(&mut self, rx: Receiver<Command>) {
        loop {
            self.pump_messages();
            if self
                .pending
                .as_ref()
                .is_some_and(|pending| Instant::now() >= pending.restore_at)
                && let Err(error) = self.restore_pending()
            {
                eprintln!("Herro clipboard restore: {error}");
            }
            match rx.recv_timeout(Duration::from_millis(5)) {
                Ok(Command::Paste {
                    text,
                    restore,
                    caret_to_end,
                    expected_hwnd,
                    deadline,
                    cancel,
                    reply,
                }) => {
                    let result = self.paste(
                        &text,
                        restore,
                        caret_to_end,
                        expected_hwnd,
                        deadline,
                        &cancel,
                    );
                    let _ = reply.send(result);
                }
                Ok(Command::CaretToEnd {
                    deadline,
                    expected_hwnd,
                    cancel,
                    reply,
                }) => {
                    let result = check_operation(deadline, &cancel)
                        .and_then(|()| check_target(expected_hwnd))
                        .and_then(|()| send_chord(0x23, &cancel))
                        .map(|sent| json!({"input_sent": sent, "verified": false}));
                    let _ = reply.send(result);
                }
                Ok(Command::Restore { reply }) => {
                    let result = self.restore_pending().map(|()| Value::Null);
                    let _ = reply.send(result);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        if let Err(error) = self.restore_pending() {
            eprintln!("Herro clipboard shutdown restore: {error}");
        }
    }

    fn pump_messages(&self) {
        // SAFETY: This owner thread pumps only its own queue; MSG lives through dispatch.
        unsafe {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    fn paste(
        &mut self,
        text: &str,
        restore: bool,
        caret_to_end: bool,
        expected_hwnd: u64,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<Value, String> {
        check_operation(deadline, cancel)?;
        check_target(expected_hwnd)?;
        check_modifiers()?;
        if caret_to_end {
            send_chord(0x23, cancel)?;
            thread::sleep(Duration::from_millis(60));
            check_operation(deadline, cancel)?;
            check_target(expected_hwnd)?;
        }
        self.generation = self.generation.wrapping_add(1);
        let token = format!("{}:{}", std::process::id(), self.generation).into_bytes();
        let mut encoded = Vec::with_capacity((text.len() + 1) * 2);
        for unit in text.encode_utf16().chain(Some(0)) {
            encoded.extend_from_slice(&unit.to_le_bytes());
        }
        let mut payload = OwnedFormat::from_bytes(13, &encoded)?;
        let mut exclusion = OwnedFormat::from_bytes(self.exclude_format, &0_u32.to_le_bytes())?;
        let mut marker = OwnedFormat::from_bytes(self.token_format, &token)?;
        let clipboard = ClipboardLock::open_guarded(self.hwnd, deadline, cancel)?;
        // Materialize a snapshot before clearing. Consecutive Herro transactions
        // carry forward the original snapshot; any intervening user copy wins.
        let still_ours = self
            .pending
            .as_ref()
            .is_some_and(|pending| self.owns_transaction(pending));
        // Keep a rollback snapshot even when successful paste restoration is
        // disabled. Cancellation after staging must still put the prior data
        // back; discard that snapshot only after input was actually sent.
        let fresh = if !still_ours { Some(snapshot()?) } else { None };
        check_operation(deadline, cancel)?;
        check_target(expected_hwnd)?;
        check_modifiers()?;
        // SAFETY: ClipboardLock holds the clipboard for our non-null owner HWND;
        // all three movable allocations are ready before the destructive action.
        // Keep any preceding pending transaction intact if clearing fails.
        unsafe { EmptyClipboard() }
            .map_err(|error| format!("stage dictation clipboard: {error}"))?;
        let mut prior = if still_ours {
            self.pending
                .take()
                .map(|pending| pending.formats)
                .unwrap_or_default()
        } else {
            self.pending = None;
            fresh.unwrap_or_default()
        };
        let stage_result = payload
            .transfer()
            .and_then(|()| exclusion.transfer())
            .and_then(|()| marker.transfer());
        if let Err(error) = stage_result {
            // We still hold the clipboard exclusively. Recover even if
            // staging failed before the private transaction token existed.
            let _ = unsafe { EmptyClipboard() };
            let failures: Vec<_> = prior
                .iter_mut()
                .filter_map(|format| format.transfer().err())
                .collect();
            if !failures.is_empty() {
                return Err(format!(
                    "{error}; clipboard rollback errors: {}",
                    failures.join("; ")
                ));
            }
            return Err(error);
        }
        drop(clipboard);
        // SAFETY: Read-only global sequence observation.
        let sequence = unsafe { GetClipboardSequenceNumber() };
        self.pending = Some(Pending {
            formats: prior,
            token,
            sequence,
            restore_at: Instant::now() + RESTORE_DELAY,
        });
        thread::sleep(Duration::from_millis(40));
        let sent = while_active(deadline, cancel, || {
            check_target(expected_hwnd)?;
            send_chord(0x56, cancel)
        });
        match sent {
            Ok(count) => {
                if !restore {
                    self.pending = None;
                }
                Ok(json!({
                "input_sent": count, "verified": false, "clipboard_sequence": sequence,
                "restore_scheduled": restore, "transaction": self.generation,
                }))
            }
            Err(error) => {
                // Failed/uncertain input is never replayed. Restoration still
                // observes the token+sequence guard, including an identical copy.
                let _ = self.restore_pending();
                Err(error)
            }
        }
    }

    fn owns_transaction(&self, pending: &Pending) -> bool {
        // SAFETY: Called while ClipboardLock is held by this same owner thread.
        unsafe {
            let observed = GetClipboardSequenceNumber();
            if observed != pending.sequence {
                return false;
            }
            let Ok(handle) = GetClipboardData(self.token_format) else {
                return false;
            };
            let size = GlobalSize(HGLOBAL(handle.0));
            if size < pending.token.len() || size > 256 {
                return false;
            }
            let pointer = GlobalLock(HGLOBAL(handle.0));
            if pointer.is_null() {
                return false;
            }
            let observed_token =
                std::slice::from_raw_parts(pointer.cast::<u8>(), pending.token.len());
            let matches =
                transaction_matches(pending.sequence, observed, &pending.token, observed_token);
            let _ = GlobalUnlock(HGLOBAL(handle.0));
            matches
        }
    }

    fn restore_pending(&mut self) -> Result<(), String> {
        if self.pending.is_none() {
            return Ok(());
        }
        let lock = match ClipboardLock::open(self.hwnd, Instant::now() + Duration::from_millis(100))
        {
            Ok(lock) => lock,
            Err(error) => {
                if let Some(pending) = &mut self.pending {
                    pending.restore_at = Instant::now() + Duration::from_millis(100);
                }
                return Err(error);
            }
        };
        let Some(pending) = self.pending.as_ref() else {
            return Ok(());
        };
        if !self.owns_transaction(pending) {
            self.pending = None;
            return Ok(());
        }
        // SAFETY: We still own this exact transaction and hold the clipboard lock.
        unsafe { EmptyClipboard() }
            .map_err(|error| format!("clear own clipboard before restore: {error}"))?;
        let mut pending = self.pending.take().ok_or("missing clipboard transaction")?;
        let mut errors = Vec::new();
        for format in &mut pending.formats {
            if let Err(error) = format.transfer() {
                errors.push(error);
            }
        }
        drop(lock);
        if errors.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "one or more original clipboard formats could not be restored: {}",
                errors.join("; ")
            ))
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        // SAFETY: All resources were created and used only on this STA thread.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            OleUninitialize();
        }
    }
}

struct ClipboardLock;
impl ClipboardLock {
    fn open(hwnd: HWND, deadline: Instant) -> Result<Self, String> {
        Self::open_guarded(hwnd, deadline, &AtomicBool::new(false))
    }

    fn open_guarded(hwnd: HWND, deadline: Instant, cancel: &AtomicBool) -> Result<Self, String> {
        loop {
            check_operation(deadline, cancel)?;
            // SAFETY: hwnd is the live owner thread's message-only window.
            match unsafe { OpenClipboard(Some(hwnd)) } {
                Ok(()) => return Ok(Self),
                Err(error) if Instant::now() >= deadline => {
                    return Err(format!("open clipboard before deadline: {error}"));
                }
                Err(_) => thread::sleep(Duration::from_millis(5)),
            }
        }
    }
}
impl Drop for ClipboardLock {
    fn drop(&mut self) {
        // SAFETY: Only constructed after a successful OpenClipboard on this thread.
        let _ = unsafe { CloseClipboard() };
    }
}

struct OwnedFormat {
    format: u32,
    handle: HANDLE,
}
impl OwnedFormat {
    fn from_bytes(format: u32, bytes: &[u8]) -> Result<Self, String> {
        // SAFETY: Movable memory is owned locally until transfer to the clipboard.
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1))
                .map_err(|error| format!("allocate clipboard format {format}: {error}"))?;
            let pointer = GlobalLock(memory);
            if pointer.is_null() {
                let _ = GlobalFree(Some(memory));
                return Err(format!("lock clipboard format {format}"));
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer.cast::<u8>(), bytes.len());
            let _ = GlobalUnlock(memory);
            Ok(Self {
                format,
                handle: HANDLE(memory.0),
            })
        }
    }

    fn transfer(&mut self) -> Result<(), String> {
        // SAFETY: The clipboard is open on this owner thread; success transfers
        // ownership, so clear our handle to prevent double-free in Drop.
        unsafe { SetClipboardData(self.format, Some(self.handle)) }
            .map_err(|error| format!("set clipboard format {}: {error}", self.format))?;
        self.handle = HANDLE::default();
        Ok(())
    }
}

impl Drop for OwnedFormat {
    fn drop(&mut self) {
        if self.handle.0.is_null() {
            return;
        }
        // SAFETY: These handles were duplicated by us, remain untransferred, and
        // are released with the matching Windows allocator on their owner thread.
        unsafe {
            match self.format {
                2 | 9 | 0x82 => {
                    let _ = DeleteObject(HGDIOBJ(self.handle.0));
                }
                14 | 0x8e => {
                    let _ = DeleteEnhMetaFile(Some(HENHMETAFILE(self.handle.0)));
                }
                3 | 0x83 => {
                    #[repr(C)]
                    struct MetaFilePict {
                        mm: i32,
                        x: i32,
                        y: i32,
                        metafile: HMETAFILE,
                    }
                    let memory = HGLOBAL(self.handle.0);
                    let pointer = GlobalLock(memory).cast::<MetaFilePict>();
                    if !pointer.is_null() {
                        let _ = DeleteMetaFile((*pointer).metafile);
                        let _ = GlobalUnlock(memory);
                    }
                    let _ = GlobalFree(Some(memory));
                }
                _ => {
                    let _ = GlobalFree(Some(HGLOBAL(self.handle.0)));
                }
            }
        }
    }
}

fn snapshot() -> Result<Vec<OwnedFormat>, String> {
    let mut formats = Vec::new();
    let mut current = 0;
    let mut byte_total = 0_usize;
    loop {
        // SAFETY: Caller holds the clipboard; the returned handles are borrowed
        // only until OleDuplicateData/CopyEnhMetaFileW creates our owned copies.
        unsafe {
            SetLastError(WIN32_ERROR(0));
        }
        current = unsafe { EnumClipboardFormats(current) };
        if current == 0 {
            let error = unsafe { GetLastError() };
            if error.0 != 0 {
                return Err(format!(
                    "enumerate original clipboard formats: Windows error {}",
                    error.0
                ));
            }
            break;
        }
        if formats.len() >= MAX_FORMATS || current == 0x80 || (0x200..0x400).contains(&current) {
            return Err(format!(
                "clipboard format {current} cannot be preserved safely; dictation kept for review"
            ));
        }
        let source = unsafe { GetClipboardData(current) }
            .map_err(|error| format!("read original clipboard format {current}: {error}"))?;
        let duplicate = if matches!(current, 14 | 0x8e) {
            unsafe { HANDLE(CopyEnhMetaFileW(HENHMETAFILE(source.0), PCWSTR::null()).0) }
        } else {
            if !matches!(current, 2 | 3 | 9 | 0x82 | 0x83) {
                let bytes = unsafe { GlobalSize(HGLOBAL(source.0)) };
                byte_total = byte_total
                    .checked_add(bytes)
                    .ok_or("clipboard snapshot size overflow")?;
                if bytes == 0 || byte_total > MAX_SNAPSHOT_BYTES {
                    return Err(format!(
                        "clipboard format {current} exceeds safe snapshot bounds"
                    ));
                }
            }
            unsafe { OleDuplicateData(source, CLIPBOARD_FORMAT(current as u16), GMEM_MOVEABLE) }
        };
        if duplicate.0.is_null() {
            return Err(format!(
                "duplicate original clipboard format {current} failed; clipboard unchanged"
            ));
        }
        formats.push(OwnedFormat {
            format: current,
            handle: duplicate,
        });
    }
    Ok(formats)
}

fn check_deadline(deadline: Instant) -> Result<(), String> {
    if Instant::now() >= deadline {
        Err("clipboard transaction expired before input; no automatic retry".into())
    } else {
        Ok(())
    }
}

fn check_operation(deadline: Instant, cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::SeqCst) {
        return Err("clipboard input cancelled; no input was replayed".into());
    }
    check_deadline(deadline)
}

fn while_active<T>(
    deadline: Instant,
    cancel: &AtomicBool,
    action: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    check_operation(deadline, cancel)?;
    action()
}

fn check_target(expected_hwnd: u64) -> Result<(), String> {
    // SAFETY: Read-only foreground identity; no cross-thread native resources.
    let observed = unsafe { GetForegroundWindow().0 as usize as u64 };
    if expected_hwnd == 0 || observed != expected_hwnd {
        Err("foreground target changed before input; dictation kept for review".into())
    } else {
        Ok(())
    }
}

fn check_modifiers() -> Result<(), String> {
    for virtual_key in [0x10, 0x11, 0x12, 0x5b, 0x5c] {
        // SAFETY: Read-only key state; no injected state is active before a chord.
        if unsafe { GetAsyncKeyState(virtual_key) } < 0 {
            return Err("a physical modifier is still held; dictation kept for review".into());
        }
    }
    Ok(())
}

fn key(vk: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    Default::default()
                },
                dwExtraInfo: OWN_INPUT_MARKER,
                ..Default::default()
            },
        },
    }
}

fn send_chord(vk: u16, cancel: &AtomicBool) -> Result<u32, String> {
    check_modifiers()?;
    let inputs = [
        key(0x11, false),
        key(vk, false),
        key(vk, true),
        key(0x11, true),
    ];
    // Recheck immediately before the irreversible input call, including when
    // the coordinator invalidated a session while the STA staged clipboard data.
    if cancel.load(Ordering::SeqCst) {
        return Err("clipboard input cancelled before SendInput".into());
    }
    // SAFETY: The fully initialized INPUT array remains alive for this call. A
    // single batch contains only Herro-owned synthetic down/up pairs. No retry.
    let count = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    if count != inputs.len() as u32 {
        if count > 0 {
            let release = if count >= 2 {
                vec![key(vk, true), key(0x11, true)]
            } else {
                vec![key(0x11, true)]
            };
            // SAFETY: Only release keys belonging to the incomplete synthetic batch.
            let _ = unsafe { SendInput(&release, size_of::<INPUT>() as i32) };
        }
        return Err(format!(
            "input delivery uncertain: Windows accepted {count}/4 events; input must not be retried"
        ));
    }
    Ok(count)
}

fn transaction_matches(
    expected_sequence: u32,
    observed_sequence: u32,
    expected_token: &[u8],
    observed_token: &[u8],
) -> bool {
    expected_sequence == observed_sequence && expected_token == observed_token
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_subsequent_user_copy_is_not_owned() {
        assert!(!transaction_matches(100, 101, b"session:1", b"session:1"));
    }

    #[test]
    fn another_transaction_cannot_restore_previous_snapshot() {
        assert!(!transaction_matches(100, 100, b"session:1", b"session:2"));
        assert!(transaction_matches(100, 100, b"session:1", b"session:1"));
    }

    #[test]
    fn expired_command_cannot_send_input() {
        assert!(check_deadline(Instant::now() - Duration::from_secs(1)).is_err());
    }

    #[test]
    fn chord_contains_balanced_tagged_events() {
        let down = key(0x56, false);
        let up = key(0x56, true);
        // SAFETY: key always initializes INPUT's keyboard variant.
        unsafe {
            assert_eq!(down.Anonymous.ki.wVk, up.Anonymous.ki.wVk);
            assert_eq!(down.Anonymous.ki.dwFlags.0, 0);
            assert_eq!(up.Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);
            assert_eq!(down.Anonymous.ki.dwExtraInfo, OWN_INPUT_MARKER);
        }
    }

    #[test]
    fn materialized_unicode_bytes_preserve_surrogate_pairs_without_clipboard_access() {
        let expected: Vec<u8> = "Herro 🙂\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let allocation = OwnedFormat::from_bytes(13, &expected).unwrap();
        // SAFETY: Test owns this movable allocation; no clipboard or input API
        // is called, and the allocation outlives the borrowed byte slice.
        unsafe {
            let pointer = GlobalLock(HGLOBAL(allocation.handle.0));
            assert!(!pointer.is_null());
            let observed = std::slice::from_raw_parts(pointer.cast::<u8>(), expected.len());
            assert_eq!(observed, expected);
            let _ = GlobalUnlock(HGLOBAL(allocation.handle.0));
        }
    }

    #[test]
    fn nontext_global_format_is_duplicated_independently_without_clipboard_access() {
        let bytes = b"Version:1.0\r\n<html><b>Herro</b></html>\0";
        let original = OwnedFormat::from_bytes(0xc001, bytes).unwrap();
        // SAFETY: OleDuplicateData receives our own valid movable memory handle.
        // This does not register a format, open or change the system clipboard.
        let copied =
            unsafe { OleDuplicateData(original.handle, CLIPBOARD_FORMAT(0xc001), GMEM_MOVEABLE) };
        assert!(!copied.0.is_null());
        let duplicate = OwnedFormat {
            format: 0xc001,
            handle: copied,
        };
        drop(original);
        unsafe {
            let pointer = GlobalLock(HGLOBAL(duplicate.handle.0));
            assert!(!pointer.is_null());
            assert_eq!(
                std::slice::from_raw_parts(pointer.cast::<u8>(), bytes.len()),
                bytes
            );
            let _ = GlobalUnlock(HGLOBAL(duplicate.handle.0));
        }
    }

    #[test]
    fn cancelled_paste_never_enters_owner_queue() {
        let (tx, rx) = mpsc::sync_channel(1);
        let service = ClipboardService { tx };
        let cancelled = Arc::new(AtomicBool::new(true));
        assert!(
            service
                .paste_guarded_cancelled("text", true, false, 1, cancelled)
                .unwrap_err()
                .contains("cancelled")
        );
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }

    #[test]
    fn cancelled_caret_never_enters_owner_queue() {
        let (tx, rx) = mpsc::sync_channel(1);
        let service = ClipboardService { tx };
        assert!(
            service
                .caret_to_end_guarded(1, Arc::new(AtomicBool::new(true)))
                .unwrap_err()
                .contains("cancelled")
        );
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }

    #[test]
    fn queued_paste_uses_the_coordinators_same_cancellation_flag() {
        let (tx, rx) = mpsc::sync_channel(1);
        let service = ClipboardService { tx };
        let cancelled = Arc::new(AtomicBool::new(false));
        let caller_flag = cancelled.clone();
        let caller = thread::spawn(move || {
            service.paste_guarded_cancelled("text", true, false, 1, caller_flag)
        });
        let Command::Paste {
            deadline,
            cancel,
            reply,
            ..
        } = rx.recv_timeout(COMMAND_TIMEOUT).unwrap()
        else {
            panic!("expected a queued paste");
        };
        assert!(Arc::ptr_eq(&cancelled, &cancel));
        cancelled.store(true, Ordering::SeqCst);
        reply
            .send(check_operation(deadline, &cancel).map(|()| Value::Null))
            .unwrap();
        assert!(caller.join().unwrap().unwrap_err().contains("cancelled"));
    }

    #[test]
    fn owner_rejects_cancelled_work_before_any_native_stage() {
        // No native resources were initialized, so prevent Owner's normal
        // destructor from balancing an OLE apartment that this test never opened.
        let mut owner = std::mem::ManuallyDrop::new(Owner {
            hwnd: HWND::default(),
            exclude_format: 0,
            token_format: 0,
            generation: 0,
            pending: None,
        });
        let cancelled = AtomicBool::new(true);
        let result = owner.paste(
            "text",
            true,
            false,
            1,
            Instant::now() + COMMAND_TIMEOUT,
            &cancelled,
        );
        assert!(result.unwrap_err().contains("cancelled"));
        assert_eq!(owner.generation, 0);
        assert!(owner.pending.is_none());
    }

    #[test]
    fn cancellation_after_staging_blocks_the_commit_closure() {
        let cancelled = AtomicBool::new(false);
        let commits = std::cell::Cell::new(0);
        // Model the irreversible boundary used by Owner after successful
        // clipboard staging, with an injected input closure instead of SendInput.
        cancelled.store(true, Ordering::SeqCst);
        let result = while_active(Instant::now() + COMMAND_TIMEOUT, &cancelled, || {
            commits.set(commits.get() + 1);
            Ok(4)
        });
        assert!(result.unwrap_err().contains("cancelled"));
        assert_eq!(commits.get(), 0);
        cancelled.store(false, Ordering::SeqCst);
        assert_eq!(
            while_active(Instant::now() + COMMAND_TIMEOUT, &cancelled, || {
                commits.set(commits.get() + 1);
                Ok(4)
            })
            .unwrap(),
            4
        );
        assert_eq!(commits.get(), 1);
    }

    #[test]
    fn restoration_is_independent_of_revoked_input_permission() {
        let (tx, rx) = mpsc::sync_channel(1);
        let service = ClipboardService { tx };
        let caller = thread::spawn(move || service.restore_now());
        let Command::Restore { reply } = rx.recv_timeout(COMMAND_TIMEOUT).unwrap() else {
            panic!("restoration must use its uncancelled owner command");
        };
        reply.send(Ok(Value::Null)).unwrap();
        caller.join().unwrap().unwrap();
    }
}
