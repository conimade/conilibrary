#![allow(unused_crate_dependencies)]

//! Self-developed EPUB/TXT reader, CJK typesetting and page-curl renderer.

pub mod assets;
pub mod classifier;
pub mod cjk_rules;
pub mod dual_page;
pub mod epub_loader;
pub mod layout;
pub mod paginator;
pub mod pdf_bridge;
pub mod reader_cache;
pub mod render;
pub mod render_pass;
pub mod sanitizer;
pub mod selection;
pub mod style;
pub mod texture;
pub mod txt_loader;

pub use assets::{
    default_asset_locator, load_bundled_cjk_fonts, load_monospace_font, load_page_curl_wgsl,
    load_shader_asset, locate_asset, resolve_roots, AssetLocator, DefaultAssetLocator,
    BUNDLED_CJK_FONT_ASSET_PATHS, COMMON_DIR_ENV, MONOSPACE_FONT_ASSET_PATH,
    PAGE_CURL_ASSET_PATH,
};
pub use classifier::{
    active_semantic_classifiers, app_category_zone_and_color, model_category_to_app_category,
    BookClassificationInput, BookClassifierPipeline, ClassificationResult, ClassificationSource,
    SemanticClassifier, SemanticError, APP_CATEGORY_COUNT, CLASSIFIER_CATEGORY_COUNT,
};
pub use cjk_rules::{
    adjust_break_index, is_break_opportunity_between, is_cjk, is_cjk_ideograph,
    is_fullwidth_punctuation, is_latin_alnum, is_line_end_prohibited, is_line_start_prohibited,
    needs_quarter_space, should_compress_punctuation, QUARTER_SPACE_EM,
    PUNCTUATION_COMPRESSION_RATIO,
};
pub use dual_page::{
    compose_spread_plan, dual_page_layout_config, offset_visible_in_mode,
    spread_mode_for_viewport, spread_pair_for_page, spread_selection_for_anchor,
    spine_shadow_strips, viewport_aspect_ratio, AdaptiveSpreadLayout, PageSpreadMode,
    SpineGutter, SpreadChrome, SpreadPageContent, SpreadPaneChrome, SpreadReflow,
    SpreadSelection, SpreadSide, SpreadViewport, DUAL_PAGE_ASPECT_THRESHOLD, MAX_BLANK_LINES,
    SPREAD_CURL_SHADER_MODE, SPINE_GUTTER_HALF_WIDTH_FRACTION, SPINE_GUTTER_STRENGTH,
    SPREAD_GUTTER_STRIPS, SPINE_X_FRACTION,
};
pub use epub_loader::{
    load_epub, load_epub_metadata_reader, load_epub_reader, read_epub_resource,
    resolve_chapter_resource, EpubBook, EpubChapter, EpubMetadata, ReaderError,
    MAX_EMBEDDED_RESOURCE_BYTES,
};
pub use layout::{
    code_block_at, code_block_badge_label, code_block_badge_width, find_page_for_offset,
    paginate_chapter, paginate_chapter_cancellable, CodeBlockHit, LayoutBlockBox, LayoutConfig,
    LayoutGlyph, LayoutLine, LayoutLineKind, PageLayout, TextMeasurer, CODE_BADGE_FONT_SIZE,
    CODE_BADGE_HEIGHT, CODE_BADGE_HORIZONTAL_PADDING, CODE_BADGE_MARGIN, CODE_BADGE_TOP_RESERVE,
    BUNDLED_MONOSPACE_FAMILY, BUNDLED_MONOSPACE_FONT, SYSTEM_FONT_DIRS,
};
pub use paginator::{
    AnchorRelocation, BookPaginationSummary, ChapterContent, Paginator, PaginatorBook,
    ReadingAnchor, PRIORITY_RADIUS,
};
pub use reader_cache::{
    cache_file_path, cleanup_cache_for_missing_sources, cleanup_reader_cache,
    cleanup_stale_versions, content_hash_bytes, content_hash_file, decode_payload, encode_payload,
    enforce_cache_size_limit, load_book_cached, load_cache_index, load_cache_index_for_hash,
    load_cached_chapter, load_cached_resource, parse_invocation_count, read_cache,
    read_cache_header, read_cache_index, reset_parse_invocation_count, warm_cache,
    write_cache_atomic, write_tmp_and_rename, CacheCleanupReport, CachedBook, LoadedReaderBook,
    LoadedReaderChapter, ReaderCacheChapter, ReaderCacheError, ReaderCacheHeader, ReaderCacheIndex,
    ReaderCacheIndexChapter, ReaderCacheIndexResource, ReaderCacheMeta, ReaderCachePayload,
    ReaderFormat, CACHE_FILE_EXTENSION, CACHE_MAGIC, CACHE_SCHEMA_VERSION,
    DEFAULT_CACHE_SIZE_LIMIT_BYTES, PARSER_VERSION,
};
pub use pdf_bridge::{
    PdfBridgeError, PdfPageFrame, PdfPageTextureCache, PdfPixelFormat,
    PDF_PIXEL_FORMAT_BGRA8888, PDF_PIXEL_FORMAT_RGBA8888,
};
pub use render_pass::{
    build_page_plan, expand_wavy_stroke, fit_aspect_rect, CodeBlockBadgePlan, ColoredRect,
    DecorationQuad, HighlightRange, ImagePlacement, ImageUploadError, PageContent, PageCurlState,
    PageCurlUniform, PageRenderPlan,
    PageTurnMode, PaperStyle, ReaderChrome, ReaderRenderPass, ReaderTheme, Rect, RgbaColor,
    TextLinePlan, TextRole, TextSpanPlan, ThemeError, WaveSegment, WavyStroke,
    WavyUnderlineRange, DEFAULT_WAVE_AMPLITUDE, DEFAULT_WAVE_THICKNESS,
    DEFAULT_WAVE_WAVELENGTH, FOOTER_BAR_HEIGHT, HEADER_BAR_HEIGHT, PAGE_CURL_WGSL, QUAD_WGSL,
};
pub use render::{
    create_instance_and_surface, initialize_gpu_context, spawn_gpu_init, CpuFrameStats,
    CpuPixelFormat, CpuSoftwareRenderer, FirstFrameFlag, GpuInitInput, ProgressiveRenderDriver,
    ReaderGpuPipelines, ReaderPageState, ReaderPageStateSnapshot, ReaderRenderBackend,
    ReadyGpuContext, WgpuReaderRenderer, CPU_TARGET_FRAME_BUDGET_MS,
};
pub use sanitizer::{
    sanitize_xhtml, BlockKind, BlockStyle, Sanitizer, SemanticBlock, StyleColor, TextSpan,
    TextStyle,
};
pub use style::{BorderSpec, ComputedStyle, ElementInfo, FontKind, StyleRuleMap, TextAlign};
pub use selection::{
    segment_cjk_run, GlyphHitBox, GlyphHitBoxIndex, HandleKind, LineHitBoxes,
    ReaderTextSelection, SelectionController, SelectionHandle, SelectionRange, SelectionState,
    SelectionVisual, DEFAULT_DRAG_SLOP, DEFAULT_HANDLE_HIT_PADDING, DEFAULT_HANDLE_RADIUS,
    DEFAULT_HANDLE_TIP_LENGTH,
};
pub use texture::{
    bake_paper_texture, bake_paper_texture_sized, build_mip_chain, decode_paper_texture_cache,
    encode_paper_texture_cache, load_or_bake_paper_texture, load_paper_texture_cache,
    mip_level_count, paper_texture_cache_dir, paper_texture_cache_file,
    paper_texture_vram_bytes, save_paper_texture_cache, texture_seed, MipLevel,
    PaperAppearanceUniform, PaperTextureData, PaperTextureLru, PaperTextureManager,
    MAX_ACTIVE_PAPER_TEXTURES, PAPER_APPEARANCE_UNIFORM_SIZE, PAPER_TEXTURE_CACHE_DIR,
    PAPER_TEXTURE_CACHE_MAGIC, PAPER_TEXTURE_CACHE_VERSION, PAPER_TEXTURE_SEED,
    PAPER_TEXTURE_SIZE, PAPER_TEXTURE_VRAM_LIMIT_BYTES,
};
pub use txt_loader::{decode_text, load_txt, TextEncoding, TxtBook, TxtChapter};

pub fn crate_ready() -> bool {
    true
}
