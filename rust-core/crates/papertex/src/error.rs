use std::fmt;

/// Unified error type for all `papertex` operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaperError {
    /// File system or I/O failure.
    Io(String),
    /// Encoded image decoding failure.
    Decode(String),
    /// Invalid image / texture dimensions.
    InvalidDimensions { width: u32, height: u32 },
    /// Invalid builder parameter.
    InvalidParameter(String),
}

impl fmt::Display for PaperError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PaperError::Io(msg) => write!(f, "I/O error: {msg}"),
            PaperError::Decode(msg) => write!(f, "image decode error: {msg}"),
            PaperError::InvalidDimensions { width, height } => {
                write!(f, "invalid dimensions: {width}x{height}")
            }
            PaperError::InvalidParameter(msg) => write!(f, "invalid parameter: {msg}"),
        }
    }
}

impl std::error::Error for PaperError {}

impl From<std::io::Error> for PaperError {
    fn from(value: std::io::Error) -> Self {
        PaperError::Io(value.to_string())
    }
}
