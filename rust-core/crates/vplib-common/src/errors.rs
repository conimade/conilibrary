//! Unified error codes and error type for V2.0 shared contracts.

use thiserror::Error;

/// Stable, cross-boundary error codes. String forms are used in IPC/URI
/// payloads so Windows and Android hosts interpret failures identically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    InvalidUri,
    MissingParameter,
    PathTraversal,
    InvalidPath,
    Database,
    MigrationFailed,
    Io,
    Ipc,
    Serialization,
    NotFound,
    UnsupportedFormat,
    InvalidArgument,
}

impl ErrorCode {
    /// Stable numeric code (useful for FFI / logging).
    pub const fn as_u32(self) -> u32 {
        match self {
            Self::InvalidUri => 1001,
            Self::MissingParameter => 1002,
            Self::PathTraversal => 1003,
            Self::InvalidPath => 1004,
            Self::Database => 2001,
            Self::MigrationFailed => 2002,
            Self::Io => 2003,
            Self::Ipc => 3001,
            Self::Serialization => 3002,
            Self::NotFound => 4001,
            Self::UnsupportedFormat => 4002,
            Self::InvalidArgument => 4003,
        }
    }

    /// Stable symbolic code written to logs and IPC responses.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidUri => "COMMON_URI_INVALID",
            Self::MissingParameter => "COMMON_URI_MISSING_PARAM",
            Self::PathTraversal => "COMMON_URI_PATH_TRAVERSAL",
            Self::InvalidPath => "COMMON_PATH_INVALID",
            Self::Database => "COMMON_DB_ERROR",
            Self::MigrationFailed => "COMMON_DB_MIGRATION_FAILED",
            Self::Io => "COMMON_IO_ERROR",
            Self::Ipc => "COMMON_IPC_ERROR",
            Self::Serialization => "COMMON_SERIALIZATION_ERROR",
            Self::NotFound => "COMMON_NOT_FOUND",
            Self::UnsupportedFormat => "COMMON_UNSUPPORTED_FORMAT",
            Self::InvalidArgument => "COMMON_INVALID_ARGUMENT",
        }
    }
}

impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error type shared by common modules.
#[derive(Debug, Error)]
pub enum CommonError {
    #[error("{0}: {1}")]
    Uri(ErrorCode, String),
    #[error("{0}: {1}")]
    Database(ErrorCode, String),
    #[error("{0}: {1}")]
    Io(ErrorCode, String),
    #[error("{0}: {1}")]
    Ipc(ErrorCode, String),
    #[error("{0}: {1}")]
    Serialization(ErrorCode, String),
    #[error("{0}: {1}")]
    InvalidArgument(ErrorCode, String),
}

impl CommonError {
    pub const fn code(&self) -> ErrorCode {
        match self {
            Self::Uri(code, _)
            | Self::Database(code, _)
            | Self::Io(code, _)
            | Self::Ipc(code, _)
            | Self::Serialization(code, _)
            | Self::InvalidArgument(code, _) => *code,
        }
    }
}

impl From<std::io::Error> for CommonError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(ErrorCode::Io, err.to_string())
    }
}

/// Convenience result alias.
pub type CommonResult<T> = Result<T, CommonError>;
