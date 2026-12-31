//! Shared V2.0 contracts for ConiLibrary and ConiReader.
//!
//! This crate intentionally has no UI or GPU dependencies so every host and
//! engine crate can share the same data models, error codes and constants.

pub mod config;
pub mod constants;
pub mod db;
pub mod errors;
pub mod events;
pub mod ipc;
pub mod models;
pub mod profiler;
pub mod uri;

pub use config::*;
pub use constants::*;
pub use profiler::{StartupPhase, StartupProfiler, StartupReport};
pub use errors::{CommonError, CommonResult, ErrorCode};
pub use events::SceneAction;
pub use models::{BookMeta, HighlightNote, ReadProgress, ReaderThemeConfig};
pub use uri::{BookOpenUri, UriCaller};
