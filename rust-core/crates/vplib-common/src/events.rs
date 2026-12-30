//! Cross-component scene/reader boundary events (V2.0).

use serde::{Deserialize, Serialize};

/// External action emitted by the 3D library scene.
///
/// In V2.0 the scene no longer switches into an internal L3 reading state;
/// clicking "start reading" only requests the host to launch ConiReader.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SceneAction {
    RequestOpenBook {
        book_id: u64,
        file_path: String,
        progress: f32,
    },
}

impl SceneAction {
    pub fn request_open_book(
        book_id: u64,
        file_path: impl Into<String>,
        progress: f32,
    ) -> Self {
        let progress = if progress.is_finite() {
            progress.clamp(0.0, 1.0)
        } else {
            0.0
        };
        Self::RequestOpenBook {
            book_id,
            file_path: file_path.into(),
            progress,
        }
    }
}
