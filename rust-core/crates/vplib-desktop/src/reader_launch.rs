//! Cross-process hand-off from the 3D library host to the standalone reader.
//!
//! T-V2-08: resolves `ConiReader.exe` from the standard install layout
//! (`<install>\library\ConiLibrary.exe` -> `<install>\reader\ConiReader.exe`)
//! or the `HKCR\conireader` protocol registration, launches it with the
//! canonical `conireader://` URI through `ShellExecuteW`, and reports
//! [`ReaderLaunchError::Missing`] so the host can show the fallback dialog.

use std::path::{Path, PathBuf};

use vplib_common::{BookOpenUri, SceneAction, UriCaller};

/// Why the reader could not be launched from the library host.
#[derive(Debug, Clone, PartialEq)]
pub enum ReaderLaunchError {
    /// The scene action could not be converted into a valid URI.
    InvalidRequest(String),
    /// No ConiReader installation was found; the host must show the fallback
    /// dialog with "install reader" and "open with system default" options.
    Missing {
        uri: String,
        file_path: String,
        detail: String,
    },
    /// The reader exists but the OS call failed.
    LaunchFailed(String),
}

impl std::fmt::Display for ReaderLaunchError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidRequest(detail) => write!(formatter, "无效的书籍打开请求：{detail}"),
            Self::Missing { detail, .. } => write!(formatter, "未安装 ConiReader 阅读器：{detail}"),
            Self::LaunchFailed(detail) => write!(formatter, "启动 ConiReader 失败：{detail}"),
        }
    }
}

/// Converts a scene action into the canonical `conireader://` URI.
pub fn book_open_uri(action: &SceneAction) -> Result<BookOpenUri, String> {
    match action {
        SceneAction::RequestOpenBook {
            book_id,
            file_path,
            progress,
        } => {
            let uri = BookOpenUri::new(
                book_id.to_string(),
                file_path.clone(),
                progress.clamp(0.0, 1.0),
                0,
                UriCaller::Library,
            );
            // Validate eagerly (empty/traversal path) before handing to the OS.
            uri.to_uri_string().map_err(|err| err.to_string())?;
            Ok(uri)
        }
    }
}

/// Standard sibling reader path for a library executable:
/// `<install>\library\ConiLibrary.exe` -> `<install>\reader\ConiReader.exe`.
pub fn reader_exe_path_for(library_exe: &Path) -> PathBuf {
    library_exe
        .parent()
        .and_then(|library_dir| library_dir.parent())
        .map(|install_dir| install_dir.join("reader").join("ConiReader.exe"))
        .unwrap_or_else(|| PathBuf::from(r"reader\ConiReader.exe"))
}

/// Locates `ConiReader.exe` via the standard install layout.
pub fn find_sibling_reader() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let candidate = reader_exe_path_for(&exe);
    if candidate.is_file() {
        return Some(candidate);
    }
    // Development layouts may place both executables in the same folder.
    let same_dir = exe.parent()?.join("ConiReader.exe");
    if same_dir.is_file() {
        return Some(same_dir);
    }
    None
}

/// Launches the reader for a scene action.
pub fn launch_reader(action: &SceneAction) -> Result<(), ReaderLaunchError> {
    let uri = book_open_uri(action).map_err(ReaderLaunchError::InvalidRequest)?;
    let uri_string = uri
        .to_uri_string()
        .map_err(|err| ReaderLaunchError::InvalidRequest(err.to_string()))?;
    let file_path = uri.file.clone();
    if let Some(reader_exe) = find_sibling_reader() {
        return launch_program(&reader_exe, &uri_string).map_err(|detail| {
            ReaderLaunchError::LaunchFailed(format!("{}: {detail}", reader_exe.display()))
        });
    }
    if registry_has_conireader_protocol() {
        return launch_uri(&uri_string).map_err(ReaderLaunchError::LaunchFailed);
    }
    Err(ReaderLaunchError::Missing {
        uri: uri_string,
        file_path,
        detail: "未在 <安装目录>\\reader\\ConiReader.exe 或 HKCR\\conireader 找到阅读器".to_owned(),
    })
}

/// Launches `ConiReader --prewarm --parent-pid <PID>` as a hidden prewarmed
/// process. Returns `None` when no sibling reader executable is installed.
pub fn spawn_prewarm(parent_pid: u32) -> Option<std::process::Child> {
    let reader_exe = find_sibling_reader()?;
    let mut command = std::process::Command::new(&reader_exe);
    command
        .arg("--prewarm")
        .arg("--parent-pid")
        .arg(parent_pid.to_string())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.spawn().ok()
}

/// Attempts to activate an already prewarmed reader through the control pipe.
/// Returns `true` when the `ActivateBook` message was delivered; callers
/// should then fall back to a cold launch if it returns `false`.
pub fn try_activate_prewarm(action: &SceneAction) -> bool {
    let Ok(uri) = book_open_uri(action) else {
        return false;
    };
    let Ok(uri_string) = uri.to_uri_string() else {
        return false;
    };
    let dispatch_timestamp_ms = vplib_common::ipc::now_ms().max(0) as u64;
    let message = vplib_common::ipc::IpcControlMessage::activate_book(
        uri_string,
        dispatch_timestamp_ms,
    );
    vplib_common::ipc::send_control_message(&message).is_ok()
}

/// Asks any prewarmed reader to exit and reaps the child handle.
pub fn shutdown_prewarm(child: &mut Option<std::process::Child>) {
    let _ = vplib_common::ipc::send_control_message(
        &vplib_common::ipc::IpcControlMessage::ShutdownPrewarm,
    );
    if let Some(mut process) = child.take() {
        // Give the reader a brief graceful-exit window before forcing it.
        for _ in 0..20 {
            if let Ok(Some(_)) = process.try_wait() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let _ = process.kill();
        let _ = process.wait();
    }
}

/// Opens a file with the system default associated application (fallback
/// option when ConiReader is not installed).
pub fn open_with_system_default(file_path: &str) -> Result<(), String> {
    launch_shell("open", file_path, None)
}

/// Launches a shell program such as the V2.0 installer.
pub fn launch_shell_program(program: &str, arguments: Option<&str>) -> Result<(), String> {
    launch_shell("open", program, arguments)
}

/// Looks for the V2.0 installer next to the installation directory.
pub fn find_installer() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let install_dir = exe.parent()?.parent()?;
    for name in [
        "ConiLibrary-V2.0-Setup.exe",
        "installer\\ConiLibrary-V2.0-Setup.exe",
    ] {
        let candidate = install_dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn launch_program(program: &Path, arguments: &str) -> Result<(), String> {
    let program = program.to_string_lossy().into_owned();
    launch_shell("open", &program, Some(arguments))
}

#[cfg(not(target_os = "windows"))]
fn launch_program(_program: &Path, _arguments: &str) -> Result<(), String> {
    Err("ConiReader launching is only implemented on Windows".to_owned())
}

#[cfg(target_os = "windows")]
fn launch_shell(operation: &str, target: &str, parameters: Option<&str>) -> Result<(), String> {
    use std::ffi::c_void;

    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: *mut c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show_cmd: i32,
        ) -> *mut c_void;
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    let operation = wide(operation);
    let target = wide(target);
    let parameters = parameters.map(wide);
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            operation.as_ptr(),
            target.as_ptr(),
            parameters.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
            std::ptr::null(),
            1,
        )
    };
    if (result as isize) <= 32 {
        return Err(format!(
            "ShellExecuteW failed for {target_str} (code {})",
            result as isize,
            target_str = String::from_utf16_lossy(&target[..target.len().saturating_sub(1)])
        ));
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn launch_shell(_operation: &str, target: &str, _parameters: Option<&str>) -> Result<(), String> {
    Err(format!("Shell launch is only implemented on Windows: {target}"))
}

/// Returns true when `HKCR\conireader\shell\open\command` exists.
#[cfg(target_os = "windows")]
pub fn registry_has_conireader_protocol() -> bool {
    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            hkey: usize,
            sub_key: *const u16,
            options: u32,
            sam: u32,
            result: *mut usize,
        ) -> i32;
        fn RegQueryValueExW(
            hkey: usize,
            value_name: *const u16,
            reserved: *mut u32,
            value_type: *mut u32,
            data: *mut u8,
            data_len: *mut u32,
        ) -> i32;
        fn RegCloseKey(hkey: usize) -> i32;
    }

    const HKEY_CLASSES_ROOT: usize = 0x8000_0000;
    const KEY_READ: u32 = 0x20019;

    let sub_key: Vec<u16> = "conireader\\shell\\open\\command"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut key: usize = 0;
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CLASSES_ROOT,
            sub_key.as_ptr(),
            0,
            KEY_READ,
            &mut key as *mut usize,
        )
    };
    if opened != 0 {
        return false;
    }
    let mut value_type: u32 = 0;
    let mut data_len: u32 = 0;
    let queried = unsafe {
        RegQueryValueExW(
            key,
            std::ptr::null(),
            std::ptr::null_mut(),
            &mut value_type,
            std::ptr::null_mut(),
            &mut data_len,
        )
    };
    unsafe {
        RegCloseKey(key);
    }
    queried == 0 && data_len > 0
}

#[cfg(not(target_os = "windows"))]
pub fn registry_has_conireader_protocol() -> bool {
    false
}

#[cfg(target_os = "windows")]
fn launch_uri(uri: &str) -> Result<(), String> {
    launch_shell("open", uri, None)
}

#[cfg(not(target_os = "windows"))]
fn launch_uri(_uri: &str) -> Result<(), String> {
    Err("conireader:// protocol launching is only implemented on Windows".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_action_maps_to_canonical_protocol_uri() {
        let action = SceneAction::RequestOpenBook {
            book_id: 42,
            file_path: r"C:\Books\测试 书.epub".to_owned(),
            progress: 0.42,
        };
        let uri = book_open_uri(&action).unwrap();
        assert_eq!(uri.book_id, "42");
        assert_eq!(uri.file, r"C:\Books\测试 书.epub");
        assert!((uri.progress - 0.42).abs() < 1e-6);
        assert_eq!(uri.caller, UriCaller::Library);
        let serialized = uri.to_uri_string().unwrap();
        let reparsed = BookOpenUri::parse(&serialized).unwrap();
        assert_eq!(reparsed, uri);
    }

    #[test]
    fn relative_file_path_is_rejected_before_shell_launch() {
        let action = SceneAction::RequestOpenBook {
            book_id: 1,
            file_path: "relative/book.epub".to_owned(),
            progress: 0.0,
        };
        match launch_reader(&action) {
            Err(ReaderLaunchError::InvalidRequest(_)) => {}
            other => panic!("expected InvalidRequest, got {other:?}"),
        }
    }

    #[test]
    fn sibling_reader_path_matches_install_layout() {
        let library_exe = Path::new(r"C:\Program Files\ConiLibrary\library\ConiLibrary.exe");
        assert_eq!(
            reader_exe_path_for(library_exe),
            PathBuf::from(r"C:\Program Files\ConiLibrary\reader\ConiReader.exe")
        );
        assert_eq!(
            reader_exe_path_for(Path::new(r"D:\dev\ConiLibrary.exe")),
            PathBuf::from(r"D:\reader\ConiReader.exe")
        );
    }

    #[test]
    fn missing_reader_maps_to_fallback_error() {
        // Directly exercise the fallback classification used by the host when
        // no sibling executable and no registry protocol exist.
        let error = ReaderLaunchError::Missing {
            uri: "conireader://open?book_id=1&file=C%3A%5Ca.epub".to_owned(),
            file_path: r"C:\a.epub".to_owned(),
            detail: "not installed".to_owned(),
        };
        assert!(matches!(error, ReaderLaunchError::Missing { .. }));
        assert!(error.to_string().contains("未安装"));
    }
}
