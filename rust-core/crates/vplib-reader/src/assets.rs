//! V2.0 asset location for the standalone reader.
//!
//! `ConiReader` must be able to initialise its renderer and Chinese font
//! atlas even when it is installed in a different directory from the 3D
//! library host. Public assets (bundled fonts, shaders, PBR textures) are
//! resolved through [`AssetLocator`] using the priority order defined in
//! `docs/v2.0/TECH_SPEC.md`:
//!
//! 1. `VPLIB_COMMON_DIR` (debug / test override);
//! 2. `../common/assets/` relative to the executable directory;
//! 3. `./assets/` relative to the process working directory.
//!
//! Embedded copies of the default shader and monospace font remain as a last
//! resort so the reader can still render if the common component is missing.

use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use crate::layout::BUNDLED_MONOSPACE_FONT;
use crate::render_pass::PAGE_CURL_WGSL;

/// Environment variable overriding the common assets directory.
pub const COMMON_DIR_ENV: &str = "VPLIB_COMMON_DIR";
/// Relative path of the page-curl shader under the common assets root.
pub const PAGE_CURL_ASSET_PATH: &str = "shaders/page_curl.wgsl";
/// Relative path of the bundled monospace font under the common assets root.
pub const MONOSPACE_FONT_ASSET_PATH: &str = "fonts/JetBrainsMono-Regular.ttf";
/// Relative paths of the bundled default CJK fonts under the common assets root.
///
/// The WenJin Mincho files cover Unicode planes 0, 2 and 3 respectively. They
/// are loaded in this order so the plane-0 face is the primary default family
/// while the remaining planes fill in rare CJK extension glyphs.
pub const BUNDLED_CJK_FONT_ASSET_PATHS: &[&str] = &[
    "fonts/WenJinMinchoP0-Regular.ttf",
    "fonts/WenJinMinchoP2-Regular.ttf",
    "fonts/WenJinMinchoP3-Regular.ttf",
];

/// Resolves public assets relative to a set of candidate asset roots.
pub trait AssetLocator: Send + Sync {
    /// Candidate asset roots in priority order.
    fn asset_roots(&self) -> Vec<PathBuf>;

    /// Locates an existing asset by its relative path.
    fn locate(&self, relative: &str) -> Option<PathBuf> {
        let relative = Path::new(relative);
        if !is_safe_relative(relative) {
            return None;
        }
        self.asset_roots()
            .into_iter()
            .map(|root| root.join(relative))
            .find(|candidate| candidate.is_file())
    }

    /// Reads an asset's bytes from the first existing candidate root.
    fn read_asset(&self, relative: &str) -> Option<Vec<u8>> {
        let path = self.locate(relative)?;
        fs::read(path).ok()
    }
}

fn is_safe_relative(path: &Path) -> bool {
    if path.as_os_str().is_empty() || path.is_absolute() {
        return false;
    }
    path.components().all(|component| {
        matches!(component, Component::Normal(_) | Component::CurDir)
    })
}

/// Default locator implementing the V2.0 search order.
#[derive(Debug, Clone)]
pub struct DefaultAssetLocator {
    roots: Vec<PathBuf>,
}

impl DefaultAssetLocator {
    /// Builds the locator from process environment, current exe and cwd.
    pub fn from_env() -> Self {
        let common_dir = env::var_os(COMMON_DIR_ENV).map(PathBuf::from);
        let exe_dir = env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(Path::to_path_buf));
        let cwd = env::current_dir().ok();
        Self {
            roots: resolve_roots(
                common_dir.as_deref(),
                exe_dir.as_deref(),
                cwd.as_deref(),
            ),
        }
    }

    /// Builds a locator from explicit roots (primarily for tests).
    pub fn with_roots(roots: Vec<PathBuf>) -> Self {
        Self { roots }
    }
}

impl AssetLocator for DefaultAssetLocator {
    fn asset_roots(&self) -> Vec<PathBuf> {
        self.roots.clone()
    }
}

/// Computes the ordered asset roots from the three location sources.
///
/// `VPLIB_COMMON_DIR` is accepted both as an assets directory itself and as a
/// common root containing an `assets/` child (the standard install layout).
pub fn resolve_roots(
    common_dir: Option<&Path>,
    exe_dir: Option<&Path>,
    cwd: Option<&Path>,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !path.as_os_str().is_empty() && !roots.contains(&path) {
            roots.push(path);
        }
    };

    if let Some(common_dir) = common_dir.filter(|dir| !dir.as_os_str().is_empty()) {
        let nested = common_dir.join("assets");
        if nested.is_dir() || !common_dir.is_dir() {
            push_unique(nested);
        }
        push_unique(common_dir.to_path_buf());
    }
    if let Some(exe_dir) = exe_dir {
        if let Some(install_root) = exe_dir.parent() {
            push_unique(install_root.join("common").join("assets"));
        }
        push_unique(exe_dir.join("../common/assets"));
    }
    if let Some(cwd) = cwd {
        push_unique(cwd.join("assets"));
    }
    roots
}

/// Process-wide default locator, initialised once on first use.
pub fn default_asset_locator() -> &'static DefaultAssetLocator {
    static LOCATOR: OnceLock<DefaultAssetLocator> = OnceLock::new();
    LOCATOR.get_or_init(DefaultAssetLocator::from_env)
}

/// Locates an asset using the process-wide default locator.
pub fn locate_asset(relative: &str) -> Option<PathBuf> {
    default_asset_locator().locate(relative)
}

/// Loads a shader from the common assets directory, falling back to the
/// embedded shader when the common component is not installed.
pub fn load_shader_asset(locator: &dyn AssetLocator, relative: &str, embedded: &str) -> String {
    match locator.read_asset(relative) {
        Some(bytes) => match String::from_utf8(bytes) {
            Ok(source) => source,
            Err(_) => embedded.to_owned(),
        },
        None => embedded.to_owned(),
    }
}

/// Loads `page_curl.wgsl` from common assets or the embedded copy.
pub fn load_page_curl_wgsl(locator: &dyn AssetLocator) -> String {
    let candidates = [PAGE_CURL_ASSET_PATH, "page_curl.wgsl"];
    for candidate in candidates {
        if let Some(source) = locator
            .read_asset(candidate)
            .and_then(|bytes| String::from_utf8(bytes).ok())
        {
            return source;
        }
    }
    PAGE_CURL_WGSL.to_owned()
}

/// Loads the monospace font from common assets or the embedded copy.
pub fn load_monospace_font(locator: &dyn AssetLocator) -> Vec<u8> {
    let candidates = [MONOSPACE_FONT_ASSET_PATH, "JetBrainsMono-Regular.ttf"];
    for candidate in candidates {
        if let Some(bytes) = locator.read_asset(candidate) {
            return bytes;
        }
    }
    BUNDLED_MONOSPACE_FONT.to_vec()
}

/// Loads every present bundled WenJin CJK font in default fallback order.
///
/// Missing or unreadable files are skipped so the host can still fall back to
/// system fonts; the returned byte vectors are never empty.
pub fn load_bundled_cjk_fonts(locator: &dyn AssetLocator) -> Vec<Vec<u8>> {
    BUNDLED_CJK_FONT_ASSET_PATHS
        .iter()
        .filter_map(|path| locator.read_asset(path))
        .filter(|bytes| !bytes.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!(
            "vplib_reader_assets_{label}_{}_{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn resolves_env_then_exe_then_cwd_priority() {
        let base = temp_dir("priority");
        let env_assets = base.join("env");
        let exe_dir = base.join("install").join("library");
        let exe_assets = base.join("install").join("common").join("assets");
        let cwd = base.join("work");
        let cwd_assets = cwd.join("assets");

        fs::create_dir_all(env_assets.join("shaders")).unwrap();
        fs::create_dir_all(exe_assets.join("shaders")).unwrap();
        fs::create_dir_all(cwd_assets.join("shaders")).unwrap();
        fs::write(env_assets.join("shaders/page_curl.wgsl"), "env-shader").unwrap();
        fs::write(exe_assets.join("shaders/page_curl.wgsl"), "exe-shader").unwrap();
        fs::write(cwd_assets.join("shaders/page_curl.wgsl"), "cwd-shader").unwrap();

        let roots = resolve_roots(Some(&env_assets), Some(&exe_dir), Some(&cwd));
        let locator = DefaultAssetLocator::with_roots(roots);
        assert_eq!(
            locator.locate(PAGE_CURL_ASSET_PATH),
            Some(env_assets.join("shaders/page_curl.wgsl"))
        );

        let roots = resolve_roots(None, Some(&exe_dir), Some(&cwd));
        let locator = DefaultAssetLocator::with_roots(roots);
        assert_eq!(
            locator.locate(PAGE_CURL_ASSET_PATH),
            Some(exe_assets.join("shaders/page_curl.wgsl"))
        );

        let roots = resolve_roots(None, None, Some(&cwd));
        let locator = DefaultAssetLocator::with_roots(roots);
        assert_eq!(
            locator.locate(PAGE_CURL_ASSET_PATH),
            Some(cwd_assets.join("shaders/page_curl.wgsl"))
        );

        fs::remove_dir_all(base).ok();
    }

    #[test]
    fn accepts_common_dir_with_nested_assets_folder() {
        let base = temp_dir("nested");
        let common = base.join("common");
        let nested = common.join("assets");
        fs::create_dir_all(nested.join("fonts")).unwrap();
        fs::write(nested.join("fonts/JetBrainsMono-Regular.ttf"), b"font-bytes").unwrap();

        let roots = resolve_roots(Some(&common), None, None);
        let locator = DefaultAssetLocator::with_roots(roots);
        assert_eq!(
            locator.read_asset(MONOSPACE_FONT_ASSET_PATH),
            Some(b"font-bytes".to_vec())
        );
        fs::remove_dir_all(base).ok();
    }

    #[test]
    fn rejects_traversal_and_absolute_paths() {
        let base = temp_dir("traversal");
        let locator = DefaultAssetLocator::with_roots(vec![base.clone()]);
        assert!(locator.locate("../secret.txt").is_none());
        assert!(locator.locate("/etc/passwd").is_none());
        assert!(locator.locate("").is_none());
        fs::remove_dir_all(base).ok();
    }

    #[test]
    fn falls_back_to_embedded_shader_and_font() {
        let base = temp_dir("fallback");
        let locator = DefaultAssetLocator::with_roots(vec![base.clone()]);
        assert_eq!(load_page_curl_wgsl(&locator), PAGE_CURL_WGSL);
        assert_eq!(load_monospace_font(&locator), BUNDLED_MONOSPACE_FONT);
        assert!(load_page_curl_wgsl(&locator).contains("@"));
        fs::remove_dir_all(base).ok();
    }

    #[test]
    fn loads_bundled_cjk_fonts_in_default_plane_order() {
        let base = temp_dir("cjk_fonts");
        let assets = base.join("assets");
        fs::create_dir_all(assets.join("fonts")).unwrap();
        for (index, relative) in BUNDLED_CJK_FONT_ASSET_PATHS.iter().enumerate() {
            fs::write(assets.join(relative), vec![index as u8; 8]).unwrap();
        }
        let locator = DefaultAssetLocator::with_roots(vec![assets]);
        let loaded = load_bundled_cjk_fonts(&locator);
        assert_eq!(loaded.len(), BUNDLED_CJK_FONT_ASSET_PATHS.len());
        assert_eq!(loaded[0], vec![0u8; 8]);
        assert_eq!(loaded[1], vec![1u8; 8]);
        assert_eq!(loaded[2], vec![2u8; 8]);
        fs::remove_dir_all(base).ok();
    }

    #[test]
    fn prefers_external_shader_and_font_when_present() {
        let base = temp_dir("external");
        let assets = base.join("assets");
        fs::create_dir_all(assets.join("shaders")).unwrap();
        fs::create_dir_all(assets.join("fonts")).unwrap();
        fs::write(assets.join(PAGE_CURL_ASSET_PATH), "// external shader").unwrap();
        fs::write(assets.join(MONOSPACE_FONT_ASSET_PATH), b"external-font").unwrap();
        let locator = DefaultAssetLocator::with_roots(vec![assets]);
        assert_eq!(load_page_curl_wgsl(&locator), "// external shader");
        assert_eq!(load_monospace_font(&locator), b"external-font");
        fs::remove_dir_all(base).ok();
    }
}
