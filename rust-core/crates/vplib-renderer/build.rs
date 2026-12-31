//! Build script: scans every WGSL shader used by the renderer (including the
//! reader's `page_curl.wgsl` / `quad.wgsl`) and exports `SHADER_FINGERPRINT`
//! as a compile-time constant so on-disk pipeline caches automatically
//! invalidate whenever shader source changes.

use std::fs;
use std::path::{Path, PathBuf};

fn collect_wgsl(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_wgsl(&path, out);
        } else if path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("wgsl"))
            .unwrap_or(false)
        {
            out.push(path);
        }
    }
}

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let mut shader_roots = vec![manifest_dir.join("shaders")];
    if let Some(crates_dir) = manifest_dir.parent() {
        shader_roots.push(crates_dir.join("vplib-reader").join("shaders"));
    }

    let mut shaders = Vec::new();
    for root in &shader_roots {
        println!("cargo:rerun-if-changed={}", root.display());
        collect_wgsl(root, &mut shaders);
    }
    shaders.sort();
    shaders.dedup();

    let mut hasher = blake3::Hasher::new();
    hasher.update(b"vplib-renderer-shaders-v1\0");
    for path in &shaders {
        println!("cargo:rerun-if-changed={}", path.display());
        let bytes = fs::read(path).unwrap_or_else(|err| {
            panic!("failed to read shader {}: {err}", path.display());
        });
        let name = path
            .strip_prefix(&manifest_dir)
            .or_else(|_| path.strip_prefix(manifest_dir.parent().unwrap_or(&manifest_dir)))
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        hasher.update(name.as_bytes());
        hasher.update(&[0]);
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
        hasher.update(&[0]);
    }
    let fingerprint = hasher.finalize().to_hex();
    // 128 bits are plenty for cache invalidation and keep file names compact.
    let short = &fingerprint.as_str()[..32];

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let generated = format!(
        "/// BLAKE3 fingerprint of all WGSL shader sources (32 hex chars).\npub const SHADER_FINGERPRINT: &str = \"{short}\";\n/// Number of WGSL files folded into [`SHADER_FINGERPRINT`].\npub const SHADER_FILE_COUNT: usize = {};\n",
        shaders.len()
    );
    fs::write(out_dir.join("shader_fingerprint.rs"), generated)
        .expect("failed to write shader_fingerprint.rs");
}
