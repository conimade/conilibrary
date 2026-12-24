#![allow(unused_crate_dependencies)]

//! Self-developed EPUB/TXT reader, CJK typesetting and page-curl renderer.

pub mod cjk_rules;
pub mod epub_loader;
pub mod layout;
pub mod paginator;
pub mod sanitizer;
pub mod txt_loader;

pub use cjk_rules::{
    adjust_break_index, is_break_opportunity_between, is_cjk, is_cjk_ideograph,
    is_fullwidth_punctuation, is_latin_alnum, is_line_end_prohibited, is_line_start_prohibited,
    needs_quarter_space, should_compress_punctuation, QUARTER_SPACE_EM,
    PUNCTUATION_COMPRESSION_RATIO,
};
pub use epub_loader::{load_epub, load_epub_reader, EpubBook, EpubChapter, ReaderError};
pub use layout::{
    find_page_for_offset, paginate_chapter, paginate_chapter_cancellable, LayoutConfig,
    LayoutGlyph, LayoutLine, LayoutLineKind, PageLayout, TextMeasurer, SYSTEM_FONT_DIRS,
};
pub use paginator::{
    AnchorRelocation, BookPaginationSummary, ChapterContent, Paginator, PaginatorBook,
    ReadingAnchor, PRIORITY_RADIUS,
};
pub use sanitizer::{sanitize_xhtml, Sanitizer, SemanticBlock, TextSpan, TextStyle};
pub use txt_loader::{decode_text, load_txt, TextEncoding, TxtBook, TxtChapter};

pub fn crate_ready() -> bool {
    true
}
