//! T49: Asynchronous background loader for procedural PBR materials.
//!
//! The renderer can show its first frame immediately using the 1x1 fallback
//! bind group while MapSynth bakes (or reads the disk cache) on a worker
//! thread. When the result arrives the caller hot-swaps the bind group in place
//! through [`crate::pbr::GpuPbrMaterials::replace_with_library`].
//!
//! Requests carry a monotonically increasing generation so rapid preset
//! switching never applies stale textures: only the newest request is returned
//! by [`AsyncMaterialLoader::poll`].

use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;

use crate::material_cache::{
    load_or_bake_materials_preset, LibraryMaterials, MaterialCacheError, MaterialPreset,
};

type WakeCallback = Arc<dyn Fn() + Send + Sync>;

struct LoadOutcome {
    generation: u64,
    preset: MaterialPreset,
    result: Result<LibraryMaterials, MaterialCacheError>,
}

/// Completed material request returned by [`AsyncMaterialLoader::poll`].
#[derive(Debug)]
pub struct LoadedMaterials {
    pub preset: MaterialPreset,
    pub result: Result<LibraryMaterials, MaterialCacheError>,
}

/// Non-blocking material request queue backed by short-lived worker threads.
pub struct AsyncMaterialLoader {
    sender: Sender<LoadOutcome>,
    receiver: Receiver<LoadOutcome>,
    wake: Option<WakeCallback>,
    next_generation: u64,
    latest_generation: u64,
    latest_preset: Option<MaterialPreset>,
    pending: bool,
}

impl Default for AsyncMaterialLoader {
    fn default() -> Self {
        Self::new()
    }
}

impl AsyncMaterialLoader {
    /// Creates a loader without a completion wake callback.
    pub fn new() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            sender,
            receiver,
            wake: None,
            next_generation: 1,
            latest_generation: 0,
            latest_preset: None,
            pending: false,
        }
    }

    /// Creates a loader that invokes `wake` after a worker finishes, so hosts
    /// can request a redraw even when their event loop is idle.
    pub fn with_wake(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let mut loader = Self::new();
        loader.wake = Some(Arc::new(wake));
        loader
    }

    fn next_generation(&mut self) -> u64 {
        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        generation
    }

    fn spawn_request<F>(&mut self, preset: MaterialPreset, loader: F) -> u64
    where
        F: FnOnce() -> Result<LibraryMaterials, MaterialCacheError> + Send + 'static,
    {
        let generation = self.next_generation();
        self.latest_generation = generation;
        self.latest_preset = Some(preset);
        self.pending = true;
        let sender = self.sender.clone();
        let wake = self.wake.clone();
        let spawn = std::thread::Builder::new()
            .name(format!("conilibrary-material-{}", preset.slug()))
            .spawn(move || {
                let result = catch_unwind(AssertUnwindSafe(loader)).unwrap_or_else(|_| {
                    Err(MaterialCacheError::Io(io::Error::new(
                        io::ErrorKind::Other,
                        "material bake worker panicked",
                    )))
                });
                let _ = sender.send(LoadOutcome {
                    generation,
                    preset,
                    result,
                });
                if let Some(wake) = wake {
                    wake();
                }
            });
        if let Err(error) = spawn {
            let _ = self.sender.send(LoadOutcome {
                generation,
                preset,
                result: Err(MaterialCacheError::Io(error)),
            });
            if let Some(wake) = &self.wake {
                wake();
            }
        }
        generation
    }

    /// Starts loading/baking `preset` in the background. Returns immediately.
    pub fn request(&mut self, preset: MaterialPreset, cache_dir: impl Into<PathBuf>) -> u64 {
        let cache_dir = cache_dir.into();
        self.spawn_request(preset, move || {
            load_or_bake_materials_preset(&cache_dir, preset)
        })
    }

    /// Returns the newest completed request, discarding superseded results.
    pub fn poll(&mut self) -> Option<LoadedMaterials> {
        let mut ready = None;
        loop {
            match self.receiver.try_recv() {
                Ok(outcome) => {
                    if outcome.generation == self.latest_generation {
                        self.pending = false;
                        ready = Some(LoadedMaterials {
                            preset: outcome.preset,
                            result: outcome.result,
                        });
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.pending = false;
                    break;
                }
            }
        }
        ready
    }

    /// True while the newest request has not completed yet.
    pub fn is_pending(&self) -> bool {
        self.pending
    }

    /// Preset of the newest request, if any.
    pub fn latest_preset(&self) -> Option<MaterialPreset> {
        self.latest_preset
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    fn wait_for_poll(loader: &mut AsyncMaterialLoader) -> LoadedMaterials {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(loaded) = loader.poll() {
                return loaded;
            }
            assert!(Instant::now() < deadline, "material loader timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn request_completes_off_thread_and_wakes_host() {
        let (wake_tx, wake_rx) = channel();
        let mut loader = AsyncMaterialLoader::with_wake(move || {
            let _ = wake_tx.send(());
        });
        loader.request(MaterialPreset::SolidColor, std::env::temp_dir());
        assert!(loader.is_pending());
        assert_eq!(loader.latest_preset(), Some(MaterialPreset::SolidColor));
        wake_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("worker should wake the host");
        let loaded = wait_for_poll(&mut loader);
        assert_eq!(loaded.preset, MaterialPreset::SolidColor);
        assert_eq!(loaded.result.unwrap().preset, MaterialPreset::SolidColor);
        assert!(!loader.is_pending());
        assert!(loader.poll().is_none());
    }

    #[test]
    fn request_returns_immediately_while_worker_is_blocked() {
        let (release_tx, release_rx) = channel::<()>();
        let (started_tx, started_rx) = channel::<()>();
        let mut loader = AsyncMaterialLoader::new();
        let start = Instant::now();
        loader.spawn_request(MaterialPreset::HighPbr, move || {
            let _ = started_tx.send(());
            let _ = release_rx.recv();
            Ok(LibraryMaterials::solid_color())
        });
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_millis(100),
            "request blocked the caller for {elapsed:?}"
        );
        started_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("worker should start independently of the caller");
        assert!(loader.is_pending());
        let _ = release_tx.send(());
        let loaded = wait_for_poll(&mut loader);
        assert_eq!(loaded.preset, MaterialPreset::HighPbr);
    }

    #[test]
    fn stale_results_are_discarded_in_favor_of_latest_request() {
        let (first_started_tx, first_started_rx) = channel();
        let (release_first_tx, release_first_rx) = channel::<()>();
        let mut loader = AsyncMaterialLoader::new();

        let first = loader.spawn_request(MaterialPreset::HighPbr, move || {
            let _ = first_started_tx.send(());
            let _ = release_first_rx.recv();
            Ok(LibraryMaterials::solid_color())
        });
        first_started_rx
            .recv_timeout(Duration::from_secs(3))
            .unwrap();

        let second = loader.spawn_request(MaterialPreset::SolidColor, || {
            Ok(LibraryMaterials::solid_color())
        });
        assert!(second > first);
        let loaded = wait_for_poll(&mut loader);
        assert_eq!(loaded.preset, MaterialPreset::SolidColor);
        assert_eq!(loaded.result.unwrap().preset, MaterialPreset::SolidColor);

        // The superseded worker finishes later and is ignored by poll().
        let _ = release_first_tx.send(());
        std::thread::sleep(Duration::from_millis(50));
        assert!(loader.poll().is_none());
    }

    #[test]
    fn panicking_worker_reports_recoverable_error() {
        let mut loader = AsyncMaterialLoader::new();
        loader.spawn_request(MaterialPreset::Standard, || panic!("simulated bake panic"));
        let loaded = wait_for_poll(&mut loader);
        assert_eq!(loaded.preset, MaterialPreset::Standard);
        assert!(matches!(loaded.result, Err(MaterialCacheError::Io(_))));
    }
}
