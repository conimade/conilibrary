//! Background named-pipe listener for ConiReader progress updates (T-V2-09).
//!
//! Listens on `\\.\pipe\conilibrary_v2_ipc`, parses newline-delimited JSON
//! `ProgressUpdated` messages and forwards each `book_id` to the winit event
//! loop as `UserEvent::RefreshBookRibbon`.

use std::thread;

/// Spawns the listener thread. Each received `book_id` is passed to `on_book`.
pub fn spawn_progress_listener<F>(on_book: F) -> std::thread::JoinHandle<()>
where
    F: Fn(String) + Send + 'static,
{
    thread::spawn(move || run_listener(on_book))
}

/// Sends `book_id` to `on_book` for each valid progress message in a chunk,
/// returning any incomplete trailing fragment.
pub fn drain_progress_lines<F>(buffer: &mut String, on_book: &mut F)
where
    F: FnMut(String),
{
    while let Some(position) = buffer.find('\n') {
        let line: String = buffer.drain(..=position).collect();
        if let Some(message) = vplib_common::ipc::parse_progress_update(&line) {
            on_book(message.book_id);
        }
    }
}

#[cfg(target_os = "windows")]
fn run_listener<F>(mut on_book: F)
where
    F: FnMut(String),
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

    let pipe_name: Vec<u16> = vplib_common::IPC_PIPE_NAME
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    loop {
        let handle = unsafe {
            CreateNamedPipeW(
                pipe_name.as_ptr(),
                PIPE_ACCESS_INBOUND,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                1,
                PIPE_BUFFER_SIZE,
                PIPE_BUFFER_SIZE,
                0,
                std::ptr::null_mut(),
            )
        };
        if handle.is_null() || handle as isize == INVALID_HANDLE_VALUE {
            thread::sleep(std::time::Duration::from_millis(500));
            continue;
        }
        let connected = unsafe { ConnectNamedPipe(handle, std::ptr::null_mut()) };
        if connected == 0 {
            // Client closed before connecting; recreate the pipe instance.
            unsafe {
                CloseHandle(handle);
            }
            thread::sleep(std::time::Duration::from_millis(50));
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
            let chunk = String::from_utf8_lossy(&raw[..read as usize]);
            buffer.push_str(&chunk);
            drain_progress_lines(&mut buffer, &mut on_book);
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
fn run_listener<F>(_on_book: F)
where
    F: Fn(String),
{
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "windows")]
    #[test]
    fn named_pipe_delivers_progress_update_to_listener() {
        let (sender, receiver) = std::sync::mpsc::channel();
        spawn_progress_listener(move |book_id| {
            let _ = sender.send(book_id);
        });
        // Give the listener thread time to create the pipe instance.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if vplib_common::ipc::send_progress_update("77", 0.5, 123).is_ok() {
                break;
            }
            if std::time::Instant::now() >= deadline {
                panic!("named pipe never became available");
            }
            thread::sleep(std::time::Duration::from_millis(25));
        }
        let got = receiver
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("listener should forward the book id");
        assert_eq!(got, "77");
    }

    #[test]
    fn drain_parses_multiple_lines_and_keeps_partial_tail() {
        let mut buffer = String::from(
            "{\"event\":\"ProgressUpdated\",\"book_id\":\"42\",\"progress\":0.42,\"timestamp\":1}\n\
             {\"event\":\"ProgressUpdated\",\"book_id\":\"43\",\"progress\":0.5,\"timestamp\":2}\n\
             {\"event\":\"ProgressUpdated\",\"book_id\":\"44\"",
        );
        let mut seen = Vec::new();
        drain_progress_lines(&mut buffer, &mut |book_id| seen.push(book_id));
        assert_eq!(seen, vec!["42".to_owned(), "43".to_owned()]);
        assert!(buffer.starts_with("{\"event\":\"ProgressUpdated\",\"book_id\":\"44\""));
    }
}
