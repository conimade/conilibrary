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
}
