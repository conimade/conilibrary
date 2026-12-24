#![allow(unused_crate_dependencies)]

//! Self-developed EPUB/TXT reader, CJK typesetting and page-curl renderer.

pub mod epub_loader;
pub mod sanitizer;
pub mod txt_loader;

pub use epub_loader::{load_epub, load_epub_reader, EpubBook, EpubChapter, ReaderError};
pub use sanitizer::{sanitize_xhtml, Sanitizer, SemanticBlock, TextSpan, TextStyle};
pub use txt_loader::{decode_text, load_txt, TextEncoding, TxtBook, TxtChapter};

pub fn crate_ready() -> bool {
    true
}
