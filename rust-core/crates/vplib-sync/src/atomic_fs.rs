//! Crash-safe, corruption-resistant atomic file writer.
//!
//! Write order (see `AGENTS.md` §1.2):
//! 1. write a sibling `.tmp` file;
//! 2. verify its byte length and BLAKE3 hash against the input;
//! 3. flush + `fsync` (`File::sync_all`);
//! 4. keep the previous version in a sibling `.bak` file (itself written via
//!    a verified temp file so an interrupted backup never corrupts the old backup);
//! 5. atomically rename the `.tmp` file over the target.
//!
//! Any failure before the final rename cleans up temporary files and leaves the
//! original file and its `.bak` backup untouched.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use thiserror::Error;

const TMP_SUFFIX: &str = ".tmp";
const BAK_SUFFIX: &str = ".bak";
const BAK_TMP_SUFFIX: &str = ".bak.tmp";
const HASH_BUFFER_SIZE: usize = 64 * 1024;

/// Errors returned by the atomic file writer.
#[derive(Debug, Error)]
pub enum AtomicFsError {
    /// Underlying I/O error, including simulated/injected write failures.
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),

    /// The target path has no file name and cannot produce sibling temp files.
    #[error("invalid target path: {0}")]
    InvalidPath(PathBuf),

    /// The written temp file does not have the expected byte length.
    #[error("length verification failed for {path}: expected {expected} bytes, got {actual}")]
    LengthMismatch {
        path: PathBuf,
        expected: u64,
        actual: u64,
    },

    /// The written temp file does not have the expected BLAKE3 hash.
    #[error("hash verification failed for {path}: expected {expected}, got {actual}")]
    HashMismatch {
        path: PathBuf,
        expected: String,
        actual: String,
    },
}

/// Atomically and durably writes `data` to `path`.
///
/// Creates missing parent directories. If `path` already exists, its previous
/// content is preserved in `<path>.bak` before the target is replaced.
pub fn atomic_write(path: &Path, data: &[u8]) -> Result<(), AtomicFsError> {
    atomic_write_with(path, data, |file| file.write_all(data))
}

/// Testable core: `write_tmp` performs the temp-file write so tests can inject
/// failures mid-write, truncation or corrupted bytes.
fn atomic_write_with<F>(
    path: &Path,
    expected: &[u8],
    write_tmp: F,
) -> Result<(), AtomicFsError>
where
    F: FnOnce(&mut File) -> io::Result<()>,
{
    let parent = parent_dir(path);
    fs::create_dir_all(parent)?;

    let tmp_path = sibling_path(path, TMP_SUFFIX)?;
    let bak_path = sibling_path(path, BAK_SUFFIX)?;
    let bak_tmp_path = sibling_path(path, BAK_TMP_SUFFIX)?;

    // Phase 1-3: write temp, flush + fsync, then verify length and hash.
    // On any error the temp file is removed by `prepare_verified_temp`.
    prepare_verified_temp(&tmp_path, expected, write_tmp)?;

    // Phase 4-5: back up the previous version, then atomically swap the target.
    let result = (|| -> Result<(), AtomicFsError> {
        if path.exists() {
            let previous = fs::read(path)?;
            prepare_verified_temp(&bak_tmp_path, &previous, |file| {
                file.write_all(&previous)
            })?;
            fs::rename(&bak_tmp_path, &bak_path)?;
        }
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
        let _ = fs::remove_file(&bak_tmp_path);
    } else {
        sync_parent_dir(parent);
    }
    result
}

/// Writes `tmp_path`, flushes + fsyncs it, then checks length and BLAKE3 hash.
/// Removes the temp file if anything fails.
fn prepare_verified_temp<F>(
    tmp_path: &Path,
    expected: &[u8],
    write_fn: F,
) -> Result<(), AtomicFsError>
where
    F: FnOnce(&mut File) -> io::Result<()>,
{
    let result = (|| -> Result<(), AtomicFsError> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(tmp_path)?;
        write_fn(&mut file)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        verify_file(tmp_path, expected)
    })();

    if result.is_err() {
        let _ = fs::remove_file(tmp_path);
    }
    result
}

fn verify_file(path: &Path, expected: &[u8]) -> Result<(), AtomicFsError> {
    let actual_len = fs::metadata(path)?.len();
    let expected_len = expected.len() as u64;
    if actual_len != expected_len {
        return Err(AtomicFsError::LengthMismatch {
            path: path.to_path_buf(),
            expected: expected_len,
            actual: actual_len,
        });
    }

    let expected_hash = blake3::hash(expected).to_hex().to_string();
    let actual_hash = hash_file(path)?;
    if actual_hash != expected_hash {
        return Err(AtomicFsError::HashMismatch {
            path: path.to_path_buf(),
            expected: expected_hash,
            actual: actual_hash,
        });
    }
    Ok(())
}

fn hash_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0u8; HASH_BUFFER_SIZE];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

fn sibling_path(path: &Path, suffix: &str) -> Result<PathBuf, AtomicFsError> {
    if path.file_name().is_none() {
        return Err(AtomicFsError::InvalidPath(path.to_path_buf()));
    }
    let mut raw = path.as_os_str().to_os_string();
    raw.push(suffix);
    Ok(PathBuf::from(raw))
}

fn parent_dir(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

/// Best-effort directory fsync so the rename is durable on POSIX filesystems.
#[cfg(unix)]
fn sync_parent_dir(parent: &Path) {
    if let Ok(dir) = File::open(parent) {
        let _ = dir.sync_all();
    }
}

#[cfg(not(unix))]
fn sync_parent_dir(_parent: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use tempfile::TempDir;

    fn file_names(dir: &TempDir) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn writes_new_file_atomically() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("library.json");

        atomic_write(&target, b"hello-world").unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"hello-world");
        assert_eq!(file_names(&dir), vec!["library.json"]);
    }

    #[test]
    fn overwrite_preserves_previous_version_in_bak() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("state.bin");

        atomic_write(&target, b"v1").unwrap();
        atomic_write(&target, b"v2-content").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"v2-content");
        assert_eq!(fs::read(dir.path().join("state.bin.bak")).unwrap(), b"v1");

        atomic_write(&target, b"v3").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"v3");
        assert_eq!(
            fs::read(dir.path().join("state.bin.bak")).unwrap(),
            b"v2-content"
        );
        assert_eq!(file_names(&dir), vec!["state.bin", "state.bin.bak"]);
    }

    #[test]
    fn simulated_failure_mid_write_preserves_original_and_backup() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("notes.db");

        atomic_write(&target, b"original").unwrap();
        atomic_write(&target, b"current").unwrap(); // .bak = original

        let err = atomic_write_with(&target, b"next-version", |file| {
            file.write_all(b"next-")?;
            Err(io::Error::other("simulated crash mid-write"))
        })
        .unwrap_err();

        assert!(matches!(err, AtomicFsError::Io(_)));
        assert_eq!(fs::read(&target).unwrap(), b"current");
        assert_eq!(
            fs::read(dir.path().join("notes.db.bak")).unwrap(),
            b"original"
        );
        // No half-written .tmp or .bak.tmp left behind.
        assert_eq!(file_names(&dir), vec!["notes.db", "notes.db.bak"]);
    }

    #[test]
    fn failed_first_write_leaves_no_file_behind() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("config.json");

        let result = atomic_write_with(&target, b"full-content", |file| {
            file.write_all(b"ful")?;
            Err(io::Error::other("simulated crash"))
        });

        assert!(result.is_err());
        assert!(!target.exists());
        assert!(file_names(&dir).is_empty());
    }

    #[test]
    fn truncated_write_fails_length_verification_and_cleans_up() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("book.json");
        atomic_write(&target, b"good").unwrap();

        let result = atomic_write_with(&target, b"expected-full", |file| file.write_all(b"expect"));

        match result {
            Err(AtomicFsError::LengthMismatch {
                expected, actual, ..
            }) => {
                assert_eq!(expected, 13);
                assert_eq!(actual, 6);
            }
            other => panic!("expected LengthMismatch, got {other:?}"),
        }
        assert_eq!(fs::read(&target).unwrap(), b"good");
        assert_eq!(file_names(&dir), vec!["book.json"]);
    }

    #[test]
    fn corrupted_write_fails_hash_verification_and_cleans_up() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("state.json");
        atomic_write(&target, b"stable").unwrap();

        // Same length as "newdata" but different bytes.
        let result = atomic_write_with(&target, b"newdata", |file| file.write_all(b"BADDATA"));

        assert!(matches!(result, Err(AtomicFsError::HashMismatch { .. })));
        assert_eq!(fs::read(&target).unwrap(), b"stable");
        assert_eq!(file_names(&dir), vec!["state.json"]);
    }
}
