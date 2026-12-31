//! Atomic on-disk wgpu pipeline cache keyed by backend, adapter IDs, driver
//! hash and the compile-time [`SHADER_FINGERPRINT`].
//!
//! Layout: `cache/pipelines/pipeline_cache_{backend}_{vendor}_{device}_{driver}_{shader}.bin`.
//! Files are written as `*.tmp` -> `sync_all()` -> rename. Drivers that do not
//! support pipeline caches are handled gracefully (no cache data, no panic).

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::SHADER_FINGERPRINT;

/// Magic + version prefix of the on-disk cache envelope.
pub const PIPELINE_CACHE_MAGIC: &[u8; 8] = b"VPLPIPE1";
/// Maximum number of cached entries (current + history) retained per directory.
pub const PIPELINE_CACHE_KEEP: usize = 3;
const HEADER_LEN: usize = 8 + 1 + blake3::OUT_LEN;

/// Default cache directory: `%LOCALAPPDATA%\ConiLibrary\cache\pipelines\`
/// on Windows, `$XDG_CACHE_HOME`/`~/.cache` on Unix, or a relative fallback.
pub fn default_pipeline_cache_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local)
            .join("ConiLibrary")
            .join("cache")
            .join("pipelines");
    }
    if let Some(cache) = std::env::var_os("XDG_CACHE_HOME") {
        return PathBuf::from(cache).join("conilibrary").join("pipelines");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join(".cache")
            .join("conilibrary")
            .join("pipelines");
    }
    PathBuf::from("cache").join("pipelines")
}

fn backend_slug(backend: wgpu::Backend) -> &'static str {
    match backend {
        wgpu::Backend::Vulkan => "vulkan",
        wgpu::Backend::Dx12 => "dx12",
        wgpu::Backend::Gl => "gl",
        wgpu::Backend::Metal => "metal",
        wgpu::Backend::BrowserWebGpu => "webgpu",
        _ => "unknown",
    }
}

/// Hash of driver identity strings; keeps cache file names filesystem-safe.
pub fn driver_hash(info: &wgpu::AdapterInfo) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(info.driver.as_bytes());
    hasher.update(b"|");
    hasher.update(info.driver_info.as_bytes());
    hasher.update(b"|");
    hasher.update(info.name.as_bytes());
    hasher.finalize().to_hex().as_str()[..16].to_owned()
}

/// Encodes cache payload with a magic tag and BLAKE3 checksum.
pub fn encode_cache_payload(data: &[u8]) -> Vec<u8> {
    let checksum = blake3::hash(data);
    let mut out = Vec::with_capacity(HEADER_LEN + data.len());
    out.extend_from_slice(PIPELINE_CACHE_MAGIC);
    out.push(1);
    out.extend_from_slice(checksum.as_bytes());
    out.extend_from_slice(data);
    out
}

/// Decodes and validates a cache payload. `None` means corrupt/foreign data.
pub fn decode_cache_payload(raw: &[u8]) -> Option<Vec<u8>> {
    if raw.len() < HEADER_LEN || !raw.starts_with(PIPELINE_CACHE_MAGIC) || raw[8] != 1 {
        return None;
    }
    let checksum = &raw[9..9 + blake3::OUT_LEN];
    let data = &raw[HEADER_LEN..];
    if data.is_empty() || blake3::hash(data).as_bytes() != checksum {
        return None;
    }
    Some(data.to_vec())
}

/// Identity and storage for one environment's pipeline cache file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskPipelineCache {
    dir: PathBuf,
    backend: wgpu::Backend,
    vendor_id: u32,
    device_id: u32,
    driver_hash: String,
    shader_version: String,
}

impl DiskPipelineCache {
    /// Builds a cache descriptor from an adapter info snapshot.
    pub fn from_adapter_info(dir: impl Into<PathBuf>, info: &wgpu::AdapterInfo) -> Self {
        Self {
            dir: dir.into(),
            backend: info.backend,
            vendor_id: info.vendor,
            device_id: info.device,
            driver_hash: driver_hash(info),
            shader_version: SHADER_FINGERPRINT.to_owned(),
        }
    }

    /// Explicit constructor (used by tests and hosts that override the version).
    pub fn new(
        dir: impl Into<PathBuf>,
        backend: wgpu::Backend,
        vendor_id: u32,
        device_id: u32,
        driver_hash: impl Into<String>,
        shader_version: impl Into<String>,
    ) -> Self {
        Self {
            dir: dir.into(),
            backend,
            vendor_id,
            device_id,
            driver_hash: sanitize_component(&driver_hash.into()),
            shader_version: sanitize_component(&shader_version.into()),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Environment fingerprint file name:
    /// `pipeline_cache_{backend}_{vendor}_{device}_{driver}_{shader}.bin`.
    pub fn file_name(&self) -> String {
        format!(
            "pipeline_cache_{}_{:04x}_{:04x}_{}_{}.bin",
            backend_slug(self.backend),
            self.vendor_id,
            self.device_id,
            self.driver_hash,
            self.shader_version
        )
    }

    pub fn cache_path(&self) -> PathBuf {
        self.dir.join(self.file_name())
    }

    /// Reads and validates the cache. Corrupt files are deleted and yield
    /// `None`; a missing file is simply a cache miss.
    pub fn load_data(&self) -> Option<Vec<u8>> {
        let path = self.cache_path();
        let raw = match fs::read(&path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
            Err(err) => {
                log::warn!("pipeline cache unreadable at {}: {err}", path.display());
                return None;
            }
        };
        match decode_cache_payload(&raw) {
            Some(data) => Some(data),
            None => {
                log::warn!(
                    "pipeline cache at {} is corrupt or stale; removing it",
                    path.display()
                );
                let _ = fs::remove_file(&path);
                None
            }
        }
    }

    /// Atomically writes `data`: `*.tmp` -> `sync_all()` -> rename.
    pub fn write_atomic(&self, data: &[u8]) -> std::io::Result<PathBuf> {
        fs::create_dir_all(&self.dir)?;
        let target = self.cache_path();
        let payload = encode_cache_payload(data);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
            ^ u128::from(std::process::id());
        let tmp = self.dir.join(format!(
            "{}.{}.{}.tmp",
            target
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("pipeline_cache.bin"),
            std::process::id(),
            nonce
        ));
        {
            let mut file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&tmp)?;
            file.write_all(&payload)?;
            file.flush()?;
            file.sync_all()?;
        }
        if let Err(err) = fs::rename(&tmp, &target) {
            // Windows cannot rename over an existing file. Move the old file
            // aside, rename the synced temp into place, then drop the backup.
            if target.exists() {
                let backup = target.with_extension("bin.bak");
                let _ = fs::remove_file(&backup);
                fs::rename(&target, &backup)?;
                match fs::rename(&tmp, &target) {
                    Ok(()) => {
                        let _ = fs::remove_file(&backup);
                    }
                    Err(second) => {
                        let _ = fs::rename(&backup, &target);
                        let _ = fs::remove_file(&tmp);
                        return Err(second);
                    }
                }
            } else {
                let _ = fs::remove_file(&tmp);
                return Err(err);
            }
        }
        Ok(target)
    }

    /// Keeps at most `keep` `pipeline_cache_*.bin` files, preferring the
    /// current fingerprint and the most recently modified entries.
    pub fn cleanup_old(&self, keep: usize) -> usize {
        let keep = keep.max(1);
        let current_name = self.file_name();
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return 0;
        };
        let mut files: Vec<(PathBuf, String, SystemTime)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if !path.is_file() || !name.starts_with("pipeline_cache_") || !name.ends_with(".bin") {
                continue;
            }
            let modified = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .unwrap_or(UNIX_EPOCH);
            files.push((path, name, modified));
        }
        files.sort_by(|a, b| {
            b.2.cmp(&a.2)
                .then_with(|| (b.1 == current_name).cmp(&(a.1 == current_name)))
                .then_with(|| a.1.cmp(&b.1))
        });
        // Always keep the current file, then fill remaining slots newest-first.
        let mut kept: Vec<String> = Vec::new();
        if files.iter().any(|(_, name, _)| name == &current_name) {
            kept.push(current_name);
        }
        for (_, name, _) in &files {
            if kept.len() >= keep {
                break;
            }
            if !kept.contains(name) {
                kept.push(name.clone());
            }
        }
        let mut removed = 0;
        for (path, name, _) in files {
            if !kept.contains(&name) && fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
        removed
    }

    /// Creates a wgpu pipeline cache seeded from disk; drivers without cache
    /// support simply return an empty-cache handle (and `save` becomes a no-op).
    pub fn create_wgpu_cache(&self, device: &wgpu::Device) -> wgpu::PipelineCache {
        let data = self.load_data();
        if data.is_some() {
            log::info!("pipeline cache hit: {}", self.cache_path().display());
        } else {
            log::info!(
                "pipeline cache miss for backend {} (path {})",
                backend_slug(self.backend),
                self.cache_path().display()
            );
        }
        // SAFETY: `data` is either `None` or bytes previously produced by
        // `PipelineCache::get_data`, and `fallback: true` lets wgpu start from
        // an empty cache if the driver rejects the blob.
        unsafe {
            device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
                label: Some("vplib-disk-pipeline-cache"),
                data: data.as_deref(),
                // Invalid/unsupported data falls back to a fresh empty cache.
                fallback: true,
            })
        }
    }

    /// Persists the driver cache blob if the backend produced one. Returns
    /// `true` when bytes were written. Never panics on unsupported drivers.
    pub fn save_from_wgpu_cache(&self, cache: &wgpu::PipelineCache) -> bool {
        let Some(data) = cache.get_data() else {
            log::debug!(
                "driver backend {} does not expose pipeline cache data; skipping persistence",
                backend_slug(self.backend)
            );
            return false;
        };
        if data.is_empty() {
            return false;
        }
        match self.write_atomic(&data) {
            Ok(path) => {
                let removed = self.cleanup_old(PIPELINE_CACHE_KEEP);
                log::info!(
                    "pipeline cache saved ({} bytes) to {}; pruned {} old file(s)",
                    data.len(),
                    path.display(),
                    removed
                );
                true
            }
            Err(err) => {
                log::warn!("failed to persist pipeline cache: {err}");
                false
            }
        }
    }
}

fn sanitize_component(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(32)
        .collect();
    if cleaned.is_empty() {
        "na".to_owned()
    } else {
        cleaned
    }
}

/// Ensures the cache directory exists (best-effort; failures are logged).
pub fn ensure_pipeline_cache_dir(dir: &Path) -> bool {
    match fs::create_dir_all(dir) {
        Ok(()) => true,
        Err(err) => {
            log::warn!("cannot create pipeline cache dir {}: {err}", dir.display());
            false
        }
    }
}

/// Opens a file for reading with a shared lock hint; helper kept public for
/// hosts that want to check writability of the cache directory.
pub fn cache_dir_writable(dir: &Path) -> bool {
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".probe-{}", std::process::id()));
    match File::create(&probe) {
        Ok(mut file) => {
            let ok = file.write_all(b"ok").is_ok();
            let _ = fs::remove_file(&probe);
            ok
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(dir: &Path, shader: &str) -> DiskPipelineCache {
        DiskPipelineCache::new(dir, wgpu::Backend::Vulkan, 0x10de, 0x2684, "driverhash", shader)
    }

    #[test]
    fn file_name_contains_backend_ids_driver_and_shader_fingerprint() {
        let cache = fixture(Path::new("cache"), "abcdef0123456789");
        assert_eq!(
            cache.file_name(),
            "pipeline_cache_vulkan_10de_2684_driverhash_abcdef0123456789.bin"
        );
    }

    #[test]
    fn write_is_atomic_and_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let cache = fixture(dir.path(), "shader-v1");
        assert!(cache.load_data().is_none());
        let path = cache.write_atomic(b"first-payload").unwrap();
        assert_eq!(path, cache.cache_path());
        assert_eq!(cache.load_data().unwrap(), b"first-payload");
        // No leftover temp files after an atomic write.
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
        // Overwriting an existing cache on Windows must succeed.
        cache.write_atomic(b"second-payload").unwrap();
        assert_eq!(cache.load_data().unwrap(), b"second-payload");
        let bumps: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(".bak"))
            .collect();
        assert!(bumps.is_empty());
    }

    #[test]
    fn corrupt_cache_is_removed_and_treated_as_miss() {
        let dir = tempfile::tempdir().unwrap();
        let cache = fixture(dir.path(), "shader-v1");
        let path = cache.cache_path();
        fs::create_dir_all(dir.path()).unwrap();
        fs::write(&path, b"VPLPIPE1-garbage").unwrap();
        assert!(cache.load_data().is_none());
        assert!(!path.exists(), "corrupt cache file must be deleted");

        // Bit-flipped payload is rejected by the checksum too.
        let mut encoded = encode_cache_payload(b"valid-data");
        let last = encoded.len() - 1;
        encoded[last] ^= 0xff;
        fs::write(&path, encoded).unwrap();
        assert!(cache.load_data().is_none());
        assert!(!path.exists());
    }

    #[test]
    fn fingerprint_change_invalidates_cache_and_old_files_are_pruned() {
        let dir = tempfile::tempdir().unwrap();
        let old = fixture(dir.path(), "version-old");
        old.write_atomic(b"old").unwrap();
        let current = fixture(dir.path(), "version-new");
        current.write_atomic(b"new").unwrap();
        // Different fingerprint resolves to a different file: never reads old.
        assert_eq!(current.load_data().unwrap(), b"new");
        assert!(old.load_data().unwrap() == b"old");

        // Add more historical versions; cleanup keeps at most 3 including current.
        for index in 0..5 {
            let extra = fixture(dir.path(), &format!("history-{index}"));
            extra.write_atomic(b"x").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        let removed = current.cleanup_old(PIPELINE_CACHE_KEEP);
        assert!(removed >= 3);
        let remaining: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".bin"))
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(remaining.len(), PIPELINE_CACHE_KEEP);
        assert!(remaining.contains(&current.file_name()));
        assert!(current.load_data().is_some());
    }

    #[test]
    fn shader_fingerprint_is_embedded_and_stable() {
        assert_eq!(SHADER_FINGERPRINT.len(), 32);
        assert!(SHADER_FINGERPRINT.chars().all(|c| c.is_ascii_hexdigit()));
        // build.rs must have folded in the multi-file shader set.
        assert!(crate::SHADER_FILE_COUNT >= 3);
    }
}
