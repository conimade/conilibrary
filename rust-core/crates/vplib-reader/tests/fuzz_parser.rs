//! T-FV-12: Proptest fuzz suite for the EPUB/TXT/CSS cleaning pipeline and
//! paginator. Malformed input must never panic, loop forever or blow memory.

use proptest::prelude::*;
use vplib_reader::{
    load_epub, load_txt, paginate_chapter, sanitize_xhtml, LayoutConfig, SemanticBlock, TextMeasurer,
};

fn configured() -> ProptestConfig {
    ProptestConfig {
        cases: 1024,
        max_shrink_iters: 64,
        ..ProptestConfig::default()
    }
}

fn paginate_blocks(blocks: &[SemanticBlock], width: f32, height: f32, font: f32) -> usize {
    let measurer = TextMeasurer::shared();
    let config = LayoutConfig::new(width, height, font);
    let pages = paginate_chapter(0, blocks, &config, &measurer, None);
    for page in &pages {
        assert!(
            page.char_offset_end >= page.char_offset_start,
            "page end must not precede page start"
        );
    }
    pages.len()
}

proptest! {
    #![proptest_config(configured())]

    /// Arbitrary byte streams into the EPUB and TXT loaders must return
    /// (Ok or Err) without panicking.
    #[test]
    fn arbitrary_bytes_to_loaders_never_panic(
        bytes in prop::collection::vec(any::<u8>(), 0..4096),
    ) {
        let epub = load_epub(&bytes);
        if let Ok(book) = epub {
            let _ = book.chapters.len();
            let _ = book.title;
        }
        let txt = load_txt(&bytes);
        prop_assert!(txt.chapters.len() <= bytes.len() + 1);
    }

    /// Arbitrary UTF-8 strings (including HTML-looking text) through the
    /// sanitizer and paginator must terminate and keep monotonic offsets.
    #[test]
    fn arbitrary_text_through_sanitizer_and_paginator(
        text in ".{0,600}",
        width in 1.0f32..400.0,
        height in 1.0f32..600.0,
        font in 1.0f32..64.0,
    ) {
        let blocks = sanitize_xhtml(&text);
        for block in &blocks {
            let _ = block.char_offset();
            let _ = block.char_len();
        }
        let page_count = paginate_blocks(&blocks, width.max(1.0), height.max(1.0), font.max(1.0));
        prop_assert!(page_count <= text.chars().count() + blocks.len() + 2);
    }

    /// Extremely deep nested HTML and unbalanced tags must not panic or
    /// overflow the stack.
    #[test]
    fn deeply_nested_markup_is_handled(
        depth in 1usize..80,
        tag in prop_oneof![Just("div"), Just("span"), Just("b"), Just("i"), Just("p")],
    ) {
        let mut html = String::new();
        for _ in 0..depth {
            html.push('<');
            html.push_str(&tag);
            html.push('>');
        }
        html.push_str("深层嵌套正文文本 <b><i>未闭合");
        for _ in 0..depth {
            html.push_str("</div>");
        }
        let blocks = sanitize_xhtml(&html);
        let _ = paginate_blocks(&blocks, 120.0, 160.0, 18.0);
    }

    /// Adversarial CSS rules and pseudo-element selectors in XHTML/CSS.
    #[test]
    fn adversarial_css_rules_do_not_panic(
        selector in "[a-zA-Z0-9 .#:>+~_-]{1,60}",
        prop_text in "[a-zA-Z-]{1,30}",
        value in "[a-zA-Z0-9%#(),. -]{0,40}",
    ) {
        let template = concat!(
            "<html><head><style>",
            "@@SEL@@ { @@PROP@@: @@VAL@@; }",
            "@import url('../../x');",
            "@media screen { @@SEL@@ { @@PROP@@: @@VAL@@ !important } }",
            "</style></head><body><p class=\"x\">正文</p></body></html>"
        );
        let html = template
            .replace("@@SEL@@", &selector)
            .replace("@@PROP@@", &prop_text)
            .replace("@@VAL@@", &value);
        let blocks = sanitize_xhtml(&html);
        let _ = paginate_blocks(&blocks, 300.0, 400.0, 18.0);
    }

    /// Random structural SemanticBlocks with extreme offsets must paginate
    /// monotonically without underflow.
    #[test]
    fn random_blocks_paginate_monotonically(
        count in 0usize..30,
        texts in prop::collection::vec(".{0,40}", 0..30),
    ) {
        let mut blocks = Vec::new();
        let mut offset = 0u64;
        for index in 0..count {
            let text = texts.get(index).cloned().unwrap_or_default();
            let len = text.chars().count() as u64;
            blocks.push(SemanticBlock::Paragraph {
                spans: vec![vplib_reader::TextSpan {
                    text,
                    style: vplib_reader::TextStyle::default(),
                    char_offset: offset,
                }],
                char_offset: offset,
                char_len: len,
            });
            offset = offset.saturating_add(len).saturating_add(1);
        }
        let _ = paginate_blocks(&blocks, 200.0, 300.0, 16.0);
    }
}

#[test]
fn zero_byte_and_oversized_epub_like_inputs_are_rejected_safely() {
    // Empty buffer and a ZIP magic header with no central directory.
    assert!(load_epub(&[]).is_err());
    assert!(load_epub(b"PK\x03\x04").is_err());
    let mut garbage = vec![0u8; 1024 * 64];
    garbage[0] = 0x50;
    garbage[1] = 0x4b;
    assert!(load_epub(&garbage).is_err());
    // Invalid UTF-8 TXT is decoded lossily instead of panicking.
    let txt = load_txt(&[0xff, 0xfe, 0xfd, 0x00, 0x41, 0x42]);
    assert!(txt.chapters.len() <= 2);
}

#[test]
fn one_character_narrow_column_terminates() {
    // 1-char wide viewport is the worst case for kinsoku fallback loops.
    let text = "，。！？》」～……——".repeat(40);
    let blocks = sanitize_xhtml(&format!("<p>{text}</p>"));
    let measurer = TextMeasurer::shared();
    let config = LayoutConfig::new(2.0, 2.0, 18.0);
    let pages = paginate_chapter(0, &blocks, &config, &measurer, None);
    assert!(!pages.is_empty());
    for pair in pages.windows(2) {
        assert!(pair[1].char_offset_start >= pair[0].char_offset_start);
    }
}
