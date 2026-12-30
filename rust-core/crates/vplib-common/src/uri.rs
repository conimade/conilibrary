//! `conireader://open?...` custom URI parser and serializer.
//!
//! The deep link is shared by Windows (ShellExecuteW / single-instance
//! forwarding) and Android (explicit Intent extras), so parsing is strict:
//! only absolute paths without `..` components are accepted.

use std::path::{Component, Path};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::constants::{URI_OPEN_HOST, URI_SCHEME};
use crate::errors::{CommonError, CommonResult, ErrorCode};

/// Which host initiated the open-book request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UriCaller {
    Library,
    Standalone,
}

impl UriCaller {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Library => "library",
            Self::Standalone => "standalone",
        }
    }

    fn parse(value: &str) -> CommonResult<Self> {
        match value {
            "library" => Ok(Self::Library),
            "standalone" => Ok(Self::Standalone),
            other => Err(CommonError::Uri(
                ErrorCode::InvalidArgument,
                format!("unsupported caller: {other}"),
            )),
        }
    }
}

/// Decoded `conireader://open?...` request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookOpenUri {
    pub book_id: String,
    pub file: String,
    pub progress: f32,
    pub page: u32,
    pub caller: UriCaller,
}

impl BookOpenUri {
    pub fn new(
        book_id: impl Into<String>,
        file: impl Into<String>,
        progress: f32,
        page: u32,
        caller: UriCaller,
    ) -> Self {
        Self {
            book_id: book_id.into(),
            file: file.into(),
            progress,
            page,
            caller,
        }
    }

    /// Parse and validate a `conireader://open?...` URI.
    pub fn parse(input: &str) -> CommonResult<Self> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(CommonError::Uri(
                ErrorCode::InvalidUri,
                "empty URI".to_owned(),
            ));
        }
        let url = Url::parse(trimmed).map_err(|err| {
            CommonError::Uri(ErrorCode::InvalidUri, format!("malformed URI: {err}"))
        })?;
        if url.scheme() != URI_SCHEME {
            return Err(CommonError::Uri(
                ErrorCode::InvalidUri,
                format!("unsupported scheme: {}", url.scheme()),
            ));
        }
        if url.host_str() != Some(URI_OPEN_HOST) {
            return Err(CommonError::Uri(
                ErrorCode::InvalidUri,
                format!("unsupported host: {:?}", url.host_str()),
            ));
        }

        let mut book_id: Option<String> = None;
        let mut file: Option<String> = None;
        let mut progress: Option<f32> = None;
        let mut page: Option<u32> = None;
        let mut caller: Option<UriCaller> = None;

        for (key, value) in url.query_pairs() {
            match key.as_ref() {
                "book_id" => book_id = Some(value.into_owned()),
                "file" => file = Some(value.into_owned()),
                "progress" => {
                    let parsed = value.parse::<f32>().map_err(|_| {
                        CommonError::Uri(
                            ErrorCode::InvalidArgument,
                            format!("invalid progress: {value}"),
                        )
                    })?;
                    if !parsed.is_finite() || !(0.0..=1.0).contains(&parsed) {
                        return Err(CommonError::Uri(
                            ErrorCode::InvalidArgument,
                            format!("progress out of range: {value}"),
                        ));
                    }
                    progress = Some(parsed);
                }
                "page" => {
                    let parsed = value.parse::<u32>().map_err(|_| {
                        CommonError::Uri(
                            ErrorCode::InvalidArgument,
                            format!("invalid page: {value}"),
                        )
                    })?;
                    page = Some(parsed);
                }
                "caller" => caller = Some(UriCaller::parse(&value)?),
                _ => {}
            }
        }

        let book_id = book_id.filter(|v| !v.trim().is_empty()).ok_or_else(|| {
            CommonError::Uri(ErrorCode::MissingParameter, "missing book_id".to_owned())
        })?;
        let file = file.filter(|v| !v.trim().is_empty()).ok_or_else(|| {
            CommonError::Uri(ErrorCode::MissingParameter, "missing file".to_owned())
        })?;
        validate_file_path(&file)?;

        Ok(Self {
            book_id,
            file,
            progress: progress.unwrap_or(0.0),
            page: page.unwrap_or(0),
            caller: caller.unwrap_or(UriCaller::Library),
        })
    }

    /// Serialize into a canonical, percent-encoded URI.
    pub fn to_uri_string(&self) -> CommonResult<String> {
        validate_book_id(&self.book_id)?;
        validate_file_path(&self.file)?;
        if !self.progress.is_finite() || !(0.0..=1.0).contains(&self.progress) {
            return Err(CommonError::Uri(
                ErrorCode::InvalidArgument,
                format!("progress out of range: {}", self.progress),
            ));
        }

        let mut url = Url::parse(&format!("{URI_SCHEME}://{URI_OPEN_HOST}")).map_err(|err| {
            CommonError::Uri(ErrorCode::InvalidUri, format!("cannot build base URI: {err}"))
        })?;
        url.query_pairs_mut()
            .append_pair("book_id", &self.book_id)
            .append_pair("file", &self.file)
            .append_pair("progress", &format_progress(self.progress))
            .append_pair("page", &self.page.to_string())
            .append_pair("caller", self.caller.as_str());
        Ok(url.into())
    }
}

fn format_progress(progress: f32) -> String {
    let mut value = format!("{progress:.6}");
    if value.contains('.') {
        while value.ends_with('0') {
            value.pop();
        }
        if value.ends_with('.') {
            value.pop();
        }
    }
    value
}

fn validate_book_id(book_id: &str) -> CommonResult<()> {
    if book_id.trim().is_empty() || book_id.contains('\0') {
        return Err(CommonError::Uri(
            ErrorCode::InvalidArgument,
            "invalid book_id".to_owned(),
        ));
    }
    Ok(())
}

fn validate_file_path(file: &str) -> CommonResult<()> {
    if file.contains('\0') {
        return Err(CommonError::Uri(
            ErrorCode::PathTraversal,
            "path contains NUL byte".to_owned(),
        ));
    }
    // Reject both Windows and POSIX separators regardless of host OS so a
    // URI crafted on one platform cannot traverse on the other.
    let uniform = file.replace('\\', "/");
    let path = Path::new(&uniform);
    if !(file.starts_with('/') || file.starts_with('\\') || looks_like_windows_absolute(file)) {
        return Err(CommonError::Uri(
            ErrorCode::InvalidPath,
            format!("file path must be absolute: {file}"),
        ));
    }
    for component in path.components() {
        if matches!(component, Component::ParentDir) {
            return Err(CommonError::Uri(
                ErrorCode::PathTraversal,
                format!("path traversal component rejected: {file}"),
            ));
        }
    }
    for segment in uniform.split('/') {
        if segment == ".." {
            return Err(CommonError::Uri(
                ErrorCode::PathTraversal,
                format!("path traversal segment rejected: {file}"),
            ));
        }
    }
    Ok(())
}

fn looks_like_windows_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_chinese_and_space_path() {
        let file = r"C:\Users\测试 用户\书库\我的 书.epub";
        let uri = BookOpenUri::new("book-001", file, 0.42, 7, UriCaller::Library);
        let encoded = uri.to_uri_string().unwrap();
        assert!(encoded.starts_with("conireader://open?"));
        assert!(!encoded.contains("我的 书"));
        let parsed = BookOpenUri::parse(&encoded).unwrap();
        assert_eq!(parsed.book_id, "book-001");
        assert_eq!(parsed.file, file);
        assert!((parsed.progress - 0.42).abs() < 1e-6);
        assert_eq!(parsed.page, 7);
        assert_eq!(parsed.caller, UriCaller::Library);
    }

    #[test]
    fn parses_hand_written_uri_with_standalone_caller() {
        let uri = "conireader://open?book_id=abc&file=C%3A%5CBooks%5C%E4%B8%AD%E6%96%87.txt&progress=1.0&page=12&caller=standalone";
        let parsed = BookOpenUri::parse(uri).unwrap();
        assert_eq!(parsed.file, r"C:\Books\中文.txt");
        assert_eq!(parsed.page, 12);
        assert_eq!(parsed.caller, UriCaller::Standalone);
    }

    #[test]
    fn missing_required_parameters_are_rejected() {
        assert_eq!(
            BookOpenUri::parse("conireader://open?file=C%3A%5Ca.epub")
                .unwrap_err()
                .code(),
            ErrorCode::MissingParameter
        );
        assert_eq!(
            BookOpenUri::parse("conireader://open?book_id=1")
                .unwrap_err()
                .code(),
            ErrorCode::MissingParameter
        );
    }

    #[test]
    fn rejects_invalid_scheme_host_and_values() {
        assert_eq!(
            BookOpenUri::parse("https://open?book_id=1&file=C%3A%5Ca.epub")
                .unwrap_err()
                .code(),
            ErrorCode::InvalidUri
        );
        assert_eq!(
            BookOpenUri::parse("conireader://other?book_id=1&file=C%3A%5Ca.epub")
                .unwrap_err()
                .code(),
            ErrorCode::InvalidUri
        );
        assert_eq!(
            BookOpenUri::parse("conireader://open?book_id=1&file=C%3A%5Ca.epub&caller=evil")
                .unwrap_err()
                .code(),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            BookOpenUri::parse("conireader://open?book_id=1&file=C%3A%5Ca.epub&progress=1.5")
                .unwrap_err()
                .code(),
            ErrorCode::InvalidArgument
        );
        assert!(BookOpenUri::parse("not a uri").is_err());
    }

    #[test]
    fn rejects_path_traversal_and_relative_paths() {
        let traversal = "conireader://open?book_id=1&file=C%3A%5CBooks%5C..%5C..%5CWindows%5Cwin.ini";
        assert_eq!(
            BookOpenUri::parse(traversal).unwrap_err().code(),
            ErrorCode::PathTraversal
        );
        let posix = "conireader://open?book_id=1&file=%2Fhome%2F..%2Fetc%2Fpasswd";
        assert_eq!(
            BookOpenUri::parse(posix).unwrap_err().code(),
            ErrorCode::PathTraversal
        );
        let relative = "conireader://open?book_id=1&file=books%2Fa.epub";
        assert_eq!(
            BookOpenUri::parse(relative).unwrap_err().code(),
            ErrorCode::InvalidPath
        );
        let uri = BookOpenUri::new("1", r"C:\Books\..\secret.txt", 0.0, 0, UriCaller::Library);
        assert_eq!(
            uri.to_uri_string().unwrap_err().code(),
            ErrorCode::PathTraversal
        );
    }
}
