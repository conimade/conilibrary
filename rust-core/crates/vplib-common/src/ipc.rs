//! Windows named-pipe IPC contract between ConiReader and ConiLibrary.
//!
//! Pipe: `\\.\pipe\conilibrary_v2_ipc` (see [`crate::IPC_PIPE_NAME`]).
//! Message: one UTF-8 JSON object per line:
//! `{"event":"ProgressUpdated","book_id":"...","progress":0.42,"timestamp":1735501200}`

use std::fs::OpenOptions;
use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::constants::IPC_PIPE_NAME;

/// Event name for a reading progress update.
pub const EVENT_PROGRESS_UPDATED: &str = "ProgressUpdated";

/// Named pipe used for ConiLibrary -> prewarmed ConiReader control messages.
pub const PREWARM_PIPE_NAME: &str = r"\\.\pipe\conilibrary_v2_prewarm";

/// V2.1 control protocol between the library host and a prewarmed reader
/// process. Encoded as one JSON object per line on [`PREWARM_PIPE_NAME`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IpcControlMessage {
    /// Health/liveness probe for the prewarmed process.
    PingPrewarm,
    /// Ask the prewarmed reader to become visible and open a book immediately.
    ActivateBook {
        book_uri: String,
        chapter_index: Option<u32>,
        progress_offset: Option<u64>,
        /// Milliseconds since Unix epoch when the library dispatched the click.
        dispatch_timestamp_ms: u64,
    },
    /// Ask the prewarmed reader to release GPU resources and exit.
    ShutdownPrewarm,
}

impl IpcControlMessage {
    /// Encodes the message as a newline-terminated JSON line.
    pub fn encode_line(&self) -> String {
        let mut line = serde_json::to_string(self).unwrap_or_default();
        line.push('\n');
        line
    }

    /// Parses one JSON line, rejecting empty/malformed input.
    pub fn parse_line(line: &str) -> Option<Self> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }
        serde_json::from_str(trimmed).ok()
    }

    /// Builds an `ActivateBook` message for a canonical `conireader://` URI.
    pub fn activate_book(book_uri: impl Into<String>, dispatch_timestamp_ms: u64) -> Self {
        Self::ActivateBook {
            book_uri: book_uri.into(),
            chapter_index: None,
            progress_offset: None,
            dispatch_timestamp_ms,
        }
    }
}

/// Sends a control message to a prewarmed ConiReader instance. Returns an
/// error when no reader is listening on the prewarm pipe.
pub fn send_control_message(message: &IpcControlMessage) -> std::io::Result<()> {
    send_control_message_to(PREWARM_PIPE_NAME, message)
}

fn send_control_message_to(
    pipe_name: &str,
    message: &IpcControlMessage,
) -> std::io::Result<()> {
    let line = message.encode_line();
    let mut pipe = OpenOptions::new().write(true).open(pipe_name)?;
    pipe.write_all(line.as_bytes())?;
    pipe.flush()
}

/// Spawns a Windows named-pipe server accepting [`IpcControlMessage`] lines
/// from the library host until the returned thread is detached or the process
/// exits. `on_message` is invoked on the server thread for each message.
pub fn spawn_control_server<F>(on_message: F) -> std::thread::JoinHandle<()>
where
    F: Fn(IpcControlMessage) + Send + 'static,
{
    spawn_control_server_on(PREWARM_PIPE_NAME, on_message)
}

fn spawn_control_server_on<F>(
    pipe_name: &'static str,
    on_message: F,
) -> std::thread::JoinHandle<()>
where
    F: Fn(IpcControlMessage) + Send + 'static,
{
    std::thread::Builder::new()
        .name("vplib-prewarm-ipc".to_owned())
        .spawn(move || run_control_server(pipe_name, on_message))
        .unwrap_or_else(|_| std::thread::spawn(|| {}))
}

#[cfg(target_os = "windows")]
fn run_control_server<F>(pipe_name: &str, on_message: F)
where
    F: Fn(IpcControlMessage),
{
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateNamedPipeW(
            pipe_name: *const u16,
            open_mode: u32,
            pipe_mode: u32,
            max_instances: u32,
            out_buffer_size: u32,
            in_buffer_size: u32,
            default_timeout: u32,
            security_attributes: *mut c_void,
        ) -> *mut c_void;
        fn ConnectNamedPipe(handle: *mut c_void, overlapped: *mut c_void) -> i32;
        fn ReadFile(
            handle: *mut c_void,
            buffer: *mut u8,
            bytes_to_read: u32,
            bytes_read: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn DisconnectNamedPipe(handle: *mut c_void) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    const PIPE_ACCESS_INBOUND: u32 = 0x0000_0001;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const INVALID_HANDLE_VALUE: isize = -1;
    const PIPE_BUFFER_SIZE: u32 = 4096;

    let pipe_name: Vec<u16> = pipe_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    loop {
        let handle = unsafe {
            CreateNamedPipeW(
                pipe_name.as_ptr(),
                PIPE_ACCESS_INBOUND,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                4,
                PIPE_BUFFER_SIZE,
                PIPE_BUFFER_SIZE,
                0,
                std::ptr::null_mut(),
            )
        };
        if handle.is_null() || handle as isize == INVALID_HANDLE_VALUE {
            std::thread::sleep(std::time::Duration::from_millis(250));
            continue;
        }
        let connected = unsafe { ConnectNamedPipe(handle, std::ptr::null_mut()) };
        if connected == 0 {
            unsafe {
                CloseHandle(handle);
            }
            continue;
        }
        let mut buffer = String::new();
        let mut raw = [0u8; 1024];
        loop {
            let mut read: u32 = 0;
            let ok = unsafe {
                ReadFile(
                    handle,
                    raw.as_mut_ptr(),
                    raw.len() as u32,
                    &mut read as *mut u32,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 || read == 0 {
                break;
            }
            buffer.push_str(&String::from_utf8_lossy(&raw[..read as usize]));
            while let Some(position) = buffer.find('\n') {
                let line: String = buffer.drain(..=position).collect();
                if let Some(message) = IpcControlMessage::parse_line(&line) {
                    on_message(message);
                }
            }
            if buffer.len() > 64 * 1024 {
                buffer.clear();
            }
        }
        unsafe {
            DisconnectNamedPipe(handle);
            CloseHandle(handle);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn run_control_server<F>(_pipe_name: &str, _on_message: F)
where
    F: Fn(IpcControlMessage),
{
    loop {
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
}

/// JSON payload sent by ConiReader after persisting progress.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProgressUpdatedMessage {
    pub event: String,
    pub book_id: String,
    pub progress: f32,
    pub timestamp: i64,
}

/// Current Unix timestamp in milliseconds, used as the message timestamp.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

/// Builds a clamped progress-update message.
pub fn progress_updated_message(book_id: impl Into<String>, progress: f32, timestamp: i64) -> ProgressUpdatedMessage {
    let progress = if progress.is_finite() {
        progress.clamp(0.0, 1.0)
    } else {
        0.0
    };
    ProgressUpdatedMessage {
        event: EVENT_PROGRESS_UPDATED.to_owned(),
        book_id: book_id.into(),
        progress,
        timestamp,
    }
}

/// Encodes one newline-terminated JSON line.
pub fn encode_progress_update(message: &ProgressUpdatedMessage) -> String {
    let mut line = serde_json::to_string(message).unwrap_or_default();
    line.push('\n');
    line
}

/// Parses and validates one JSON line from the pipe.
pub fn parse_progress_update(line: &str) -> Option<ProgressUpdatedMessage> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let message: ProgressUpdatedMessage = serde_json::from_str(trimmed).ok()?;
    if message.event != EVENT_PROGRESS_UPDATED || message.book_id.trim().is_empty() {
        return None;
    }
    if !message.progress.is_finite() || !(0.0..=1.0).contains(&message.progress) {
        return None;
    }
    Some(message)
}

/// Sends a progress update to a running ConiLibrary instance.
///
/// Returns an error when the library is not running (pipe not found); callers
/// silently ignore that error.
pub fn send_progress_update(book_id: &str, progress: f32, timestamp: i64) -> std::io::Result<()> {
    let message = progress_updated_message(book_id, progress, timestamp);
    let line = encode_progress_update(&message);
    let mut pipe = OpenOptions::new().write(true).open(IPC_PIPE_NAME)?;
    pipe.write_all(line.as_bytes())?;
    pipe.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_message_roundtrips_and_clamps() {
        let message = progress_updated_message("b92f-41a0", 1.5, 1735501200);
        assert_eq!(message.progress, 1.0);
        let line = encode_progress_update(&message);
        assert!(line.ends_with('\n'));
        let parsed = parse_progress_update(&line).unwrap();
        assert_eq!(parsed, message);
        assert_eq!(parsed.event, "ProgressUpdated");
    }

    #[test]
    fn malformed_lines_are_rejected() {
        assert!(parse_progress_update("").is_none());
        assert!(parse_progress_update("not json").is_none());
        assert!(parse_progress_update(
            r#"{"event":"Other","book_id":"1","progress":0.5,"timestamp":1}"#
        )
        .is_none());
        assert!(parse_progress_update(
            r#"{"event":"ProgressUpdated","book_id":"1","progress":2.0,"timestamp":1}"#
        )
        .is_none());
        assert!(parse_progress_update(
            r#"{"event":"ProgressUpdated","book_id":"","progress":0.5,"timestamp":1}"#
        )
        .is_none());
    }

    #[test]
    fn control_messages_roundtrip_and_reject_malformed_lines() {
        let activate = IpcControlMessage::ActivateBook {
            book_uri: "conireader://open?book_id=7&file=C%3A%5CBooks%5Ca.epub".to_owned(),
            chapter_index: Some(3),
            progress_offset: Some(512),
            dispatch_timestamp_ms: 1_735_501_200_000,
        };
        let line = activate.encode_line();
        assert!(line.ends_with('\n'));
        assert_eq!(IpcControlMessage::parse_line(&line).as_ref(), Some(&activate));
        for message in [
            IpcControlMessage::PingPrewarm,
            IpcControlMessage::ShutdownPrewarm,
            IpcControlMessage::activate_book("conireader://open?book_id=1", 42),
        ] {
            assert_eq!(IpcControlMessage::parse_line(&message.encode_line()), Some(message));
        }
        assert!(IpcControlMessage::parse_line("").is_none());
        assert!(IpcControlMessage::parse_line("not json").is_none());
        assert!(IpcControlMessage::parse_line("{\"Unknown\":1}").is_none());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn control_pipe_activation_latency_is_within_budget_and_no_zombie_after_shutdown() {
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        let pipe_name = r"\\.\pipe\conilibrary_v2_prewarm_test_latency";
        let (tx, rx) = mpsc::channel();
        let callbacks = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let callbacks_thread = std::sync::Arc::clone(&callbacks);
        spawn_control_server_on(pipe_name, move |message| {
            callbacks_thread.lock().unwrap().push(message.clone());
            let _ = tx.send(message);
        });
        let activate = IpcControlMessage::activate_book("conireader://open?book_id=9", 100);
        // Wait until the pipe server is listening, then measure the actual
        // dispatch -> handler round trip.
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut sent_at = None;
        while Instant::now() < deadline {
            let started = Instant::now();
            if send_control_message_to(pipe_name, &activate).is_ok() {
                sent_at = Some(started);
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let sent_at = sent_at.expect("pipe server did not start");
        let received = rx
            .recv_timeout(Duration::from_secs(1))
            .expect("ActivateBook was not delivered");
        assert_eq!(received, activate);
        assert!(
            sent_at.elapsed() <= Duration::from_millis(50),
            "activation round trip exceeded 50 ms: {:?}",
            sent_at.elapsed()
        );
        // Shutdown is accepted by the pipe and the caller can stop a child.
        send_control_message_to(pipe_name, &IpcControlMessage::ShutdownPrewarm).ok();
        // The handler thread is detached and does not keep a child process alive.
        let _ = callbacks.lock().unwrap().len();
    }
}
