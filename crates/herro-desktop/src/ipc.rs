//! Bounded outgoing process messages without blocking the application owner.
//!
//! A child can keep a pipe open without reading it. Only the dedicated writer
//! thread may block on that pipe; the coordinator uses `try_send` and treats
//! congestion or a failed writer as a lost connection.

use serde_json::Value;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

pub const MAX_MESSAGE_BYTES: usize = 8 * 1024 * 1024;
const QUEUED_MESSAGES: usize = 64;

struct State {
    failed: AtomicBool,
    pending: AtomicUsize,
}

/// One outgoing pipe. The writer thread owns no sender or `OutputPipe` clone.
pub struct OutputPipe {
    messages: mpsc::SyncSender<PendingFrame>,
    state: Arc<State>,
}

pub type Output = Arc<OutputPipe>;

struct PendingFrame {
    bytes: Vec<u8>,
    state: Arc<State>,
}

impl Drop for PendingFrame {
    fn drop(&mut self) {
        // Also account for frames dropped by a failed writer or a rejected
        // try_send. No queue-drain race can strand a pending reservation.
        self.state.pending.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Start a dedicated writer. Thread-start failure produces a failed output.
///
/// Dropping the last `Output` closes the queue. No destructor waits for the
/// writer: a child that never reads must not hang application shutdown.
pub fn new_output(writer: Box<dyn Write + Send>) -> Output {
    let (messages, incoming) = mpsc::sync_channel::<PendingFrame>(QUEUED_MESSAGES);
    let state = Arc::new(State {
        failed: AtomicBool::new(false),
        pending: AtomicUsize::new(0),
    });
    let writer_state = Arc::clone(&state);
    let started = thread::Builder::new()
        .name("herro-process-writer".to_owned())
        .spawn(move || write_messages(writer, incoming, writer_state));
    if started.is_err() {
        state.failed.store(true, Ordering::Release);
    }
    Arc::new(OutputPipe { messages, state })
}

fn write_messages(
    mut writer: Box<dyn Write + Send>,
    incoming: mpsc::Receiver<PendingFrame>,
    state: Arc<State>,
) {
    while let Ok(frame) = incoming.recv() {
        if state.failed.load(Ordering::Acquire) {
            continue;
        }
        let result = writer.write_all(&frame.bytes).and_then(|()| writer.flush());
        if result.is_err() {
            state.failed.store(true, Ordering::Release);
            // Dropping the receiver drops every queued PendingFrame. Its
            // destructor updates accounting even if a concurrent sender races
            // with this failure, without keeping a sender in this thread.
            break;
        }
    }
}

struct BoundedMessage {
    bytes: Vec<u8>,
}

impl Write for BoundedMessage {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // Reserve one byte for the terminating newline. Reject before a large
        // serialization can allocate beyond the transport's frame limit.
        if bytes.len() > (MAX_MESSAGE_BYTES - 1).saturating_sub(self.bytes.len()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "outgoing process message exceeds 8 MiB",
            ));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Queue one newline-terminated JSON frame without waiting for pipe capacity.
///
/// A full queue marks the entire connection failed. Silently dropping a
/// particular reply or automatic-action event would leave the two processes
/// with conflicting state.
pub fn send(output: &Output, value: &Value) -> Result<(), String> {
    if failed(output) {
        return Err("process output is disconnected or congested".to_owned());
    }
    let mut encoded = BoundedMessage { bytes: Vec::new() };
    if let Err(error) = serde_json::to_writer(&mut encoded, value) {
        output.state.failed.store(true, Ordering::Release);
        return Err(format!("encode outgoing process message: {error}"));
    }
    encoded.bytes.push(b'\n');
    if failed(output) {
        return Err("process output failed while encoding a message".to_owned());
    }

    // Increment before handing the frame to the worker, which could finish it
    // immediately. PendingFrame releases the reservation on every drop path.
    output.state.pending.fetch_add(1, Ordering::AcqRel);
    let frame = PendingFrame {
        bytes: encoded.bytes,
        state: Arc::clone(&output.state),
    };
    match output.messages.try_send(frame) {
        Ok(()) => Ok(()),
        Err(error) => {
            output.state.failed.store(true, Ordering::Release);
            Err(match error {
                mpsc::TrySendError::Full(_) => "process output queue is full".to_owned(),
                mpsc::TrySendError::Disconnected(_) => "process output writer stopped".to_owned(),
            })
        }
    }
}

pub fn failed(output: &Output) -> bool {
    output.state.failed.load(Ordering::Acquire)
}

/// Allow already-queued frames to flush for at most `timeout`.
///
/// This does not join the writer or retry a frame. In particular, an unresponsive
/// child cannot make shutdown wait longer than the caller's bounded allowance.
pub fn drain(output: &Output, timeout: Duration) -> bool {
    let Some(deadline) = Instant::now().checked_add(timeout) else {
        return false;
    };
    loop {
        if failed(output) {
            return false;
        }
        if output.state.pending.load(Ordering::Acquire) == 0 {
            return true;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return false;
        }
        thread::sleep(remaining.min(Duration::from_millis(1)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    struct BlockingWriter {
        entered: Option<mpsc::SyncSender<()>>,
        release: mpsc::Receiver<()>,
    }

    impl Write for BlockingWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if let Some(entered) = self.entered.take() {
                let _ = entered.send(());
                self.release.recv().map_err(|_| {
                    io::Error::new(io::ErrorKind::BrokenPipe, "test writer released")
                })?;
            }
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn blocked_output() -> (Output, mpsc::SyncSender<()>) {
        let (entered, wait_entered) = mpsc::sync_channel(1);
        let (release, wait_release) = mpsc::sync_channel(1);
        let output = new_output(Box::new(BlockingWriter {
            entered: Some(entered),
            release: wait_release,
        }));
        send(&output, &json!({"event":"first"})).unwrap();
        wait_entered.recv_timeout(Duration::from_secs(1)).unwrap();
        (output, release)
    }

    #[test]
    fn a_child_that_never_reads_cannot_block_the_coordinator() {
        let (output, release) = blocked_output();
        let began = Instant::now();
        for id in 0..QUEUED_MESSAGES {
            send(&output, &json!({"id":id})).unwrap();
        }
        assert!(send(&output, &json!({"event":"overflow"})).is_err());
        assert!(began.elapsed() < Duration::from_secs(1));
        assert!(failed(&output));
        assert!(!drain(&output, Duration::from_millis(50)));
        release.send(()).unwrap();
    }

    #[test]
    fn shutdown_drain_is_bounded_even_when_the_pipe_writer_is_blocked() {
        let (output, release) = blocked_output();
        let began = Instant::now();
        assert!(!drain(&output, Duration::from_millis(20)));
        assert!(began.elapsed() < Duration::from_secs(1));
        assert!(!failed(&output));
        release.send(()).unwrap();
        assert!(drain(&output, Duration::from_secs(1)));
    }

    struct FailingWriter(mpsc::SyncSender<()>);

    impl Write for FailingWriter {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            let _ = self.0.send(());
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "fixture pipe closed",
            ))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_broken_pipe_marks_failure_and_rejects_following_frames() {
        let (entered, wait_entered) = mpsc::sync_channel(1);
        let output = new_output(Box::new(FailingWriter(entered)));
        send(&output, &json!({"id":1})).unwrap();
        wait_entered.recv_timeout(Duration::from_secs(1)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        while !failed(&output) && Instant::now() < deadline {
            thread::yield_now();
        }
        assert!(failed(&output));
        assert!(send(&output, &json!({"id":2})).is_err());
        assert!(!drain(&output, Duration::from_secs(1)));
    }

    #[derive(Clone)]
    struct CapturingWriter(Arc<Mutex<Vec<u8>>>);

    impl Write for CapturingWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn normal_messages_are_complete_ordered_newline_json_frames() {
        let captured = Arc::new(Mutex::new(Vec::new()));
        let output = new_output(Box::new(CapturingWriter(captured.clone())));
        let first = json!({"id":1,"text":"Jév\nsecond line"});
        let second = json!({"id":2,"ok":true});
        send(&output, &first).unwrap();
        send(&output, &second).unwrap();
        assert!(drain(&output, Duration::from_secs(1)));
        let bytes = captured.lock().unwrap().clone();
        assert!(bytes.ends_with(b"\n"));
        let frames: Vec<Value> = bytes
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice(line).unwrap())
            .collect();
        assert_eq!(frames, vec![first, second]);
    }

    #[test]
    fn oversized_utf8_messages_fail_before_they_can_enter_the_queue() {
        let output = new_output(Box::new(io::sink()));
        let too_large = Value::String("é".repeat(MAX_MESSAGE_BYTES / 2));
        assert!(send(&output, &too_large).is_err());
        assert!(failed(&output));
        assert_eq!(output.state.pending.load(Ordering::Acquire), 0);
    }

    struct DropWriter(mpsc::SyncSender<()>);

    impl Write for DropWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Drop for DropWriter {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    #[test]
    fn dropping_the_last_output_does_not_leave_a_sender_cycle() {
        let (dropped, wait_dropped) = mpsc::sync_channel(1);
        let output = new_output(Box::new(DropWriter(dropped)));
        send(&output, &json!({"event":"final"})).unwrap();
        assert!(drain(&output, Duration::from_secs(1)));
        drop(output);
        wait_dropped.recv_timeout(Duration::from_secs(1)).unwrap();
    }
}
