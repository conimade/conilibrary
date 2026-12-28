//! XHTML semantic sanitizer for EPUB chapters.
//!
//! The sanitizer parses chapter XHTML with `html5ever`, resolves the
//! lightweight CSS cascade from [`crate::style`] (packaged stylesheets,
//! `<style>` blocks and inline `style` attributes), and emits a semantic block
//! tree with whitespace-safe code blocks, structured quotes, styled spans and
//! continuous global character offsets.

use std::borrow::Cow;

use html5ever::interface::{
    Attribute, ElementFlags, ExpandedName, NextParserState, NodeOrText, QualName, QuirksMode,
    TreeSink,
};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::{parse_document, ParseOpts};

use serde::{Deserialize, Serialize};

use crate::style::{ComputedStyle, ElementInfo, FontKind, StyleRuleMap, TextAlign};

/// RGBA colour stored as sRGB bytes (integers keep the IR `Eq`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StyleColor(pub [u8; 4]);

impl StyleColor {
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self([r, g, b, a])
    }

    pub fn from_rgba_f32(color: [f32; 4]) -> Self {
        let channel = |value: f32| -> u8 {
            (value.clamp(0.0, 1.0) * 255.0).round() as u8
        };
        Self([
            channel(color[0]),
            channel(color[1]),
            channel(color[2]),
            channel(color[3]),
        ])
    }

    pub fn to_rgba_f32(self) -> [f32; 4] {
        [
            f32::from(self.0[0]) / 255.0,
            f32::from(self.0[1]) / 255.0,
            f32::from(self.0[2]) / 255.0,
            f32::from(self.0[3]) / 255.0,
        ]
    }

    /// Relative luminance in `0.0..=1.0` (sRGB weighted).
    pub fn luminance(self) -> f32 {
        (0.299 * f32::from(self.0[0])
            + 0.587 * f32::from(self.0[1])
            + 0.114 * f32::from(self.0[2]))
            / 255.0
    }
}

/// Character formatting retained after sanitizing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextStyle {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub first_line_indent: bool,
    pub font_kind: FontKind,
    /// Font size relative to the block base font in percent (`0` = 100).
    pub font_size_percent: u16,
    pub text_color: Option<StyleColor>,
    pub background_color: Option<StyleColor>,
    /// True for `<code>` outside `<pre>` (rendered as a background capsule).
    pub inline_code: bool,
    /// CSS text-align inherited from the element.
    pub text_align: TextAlign,
    /// True for `<sup>` content (smaller, raised baseline).
    pub superscript: bool,
    /// True for `<sub>` content (smaller, lowered baseline).
    pub subscript: bool,
    /// Paragraph left indent in tenths of an em (`20` = 2em, used by `<dd>`).
    pub left_indent_em_x10: u16,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            bold: false,
            italic: false,
            code: false,
            first_line_indent: false,
            font_kind: FontKind::Serif,
            font_size_percent: 100,
            text_color: None,
            background_color: None,
            inline_code: false,
            text_align: TextAlign::Left,
            superscript: false,
            subscript: false,
            left_indent_em_x10: 0,
        }
    }
}

impl TextStyle {
    /// Relative font scale (`1.0` = 100%).
    pub fn font_scale(&self) -> f32 {
        if self.font_size_percent == 0 {
            1.0
        } else {
            f32::from(self.font_size_percent) / 100.0
        }
    }

    /// Effective font family class.
    pub fn effective_font_kind(&self) -> FontKind {
        if self.code {
            FontKind::Monospace
        } else {
            self.font_kind
        }
    }
}

/// One styled run of text with a global character offset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextSpan {
    pub text: String,
    pub style: TextStyle,
    pub char_offset: u64,
}

/// Block-level box style for code blocks and blockquotes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BlockStyle {
    pub background_color: Option<StyleColor>,
    pub border_color: Option<StyleColor>,
    pub border_width: u16,
    pub border_radius: u16,
    /// Top, right, bottom, left padding in pixels.
    pub padding: [u16; 4],
    /// Top, bottom margin in pixels.
    pub margin_vertical: [u16; 2],
    /// Base font size in percent (`0` = block default).
    pub font_size_percent: u16,
    pub preserve_whitespace: bool,
    pub text_align: TextAlign,
}

impl BlockStyle {
    pub fn padding_top(&self) -> f32 {
        f32::from(self.padding[0])
    }

    pub fn padding_right(&self) -> f32 {
        f32::from(self.padding[1])
    }

    pub fn padding_bottom(&self) -> f32 {
        f32::from(self.padding[2])
    }

    pub fn padding_left(&self) -> f32 {
        f32::from(self.padding[3])
    }

    pub fn border_width_f32(&self) -> f32 {
        f32::from(self.border_width)
    }
}

/// Coarse semantic block kind exposed to layout and render layers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlockKind {
    Heading {
        level: u8,
    },
    Paragraph,
    CodeBlock {
        language: Option<String>,
    },
    Blockquote,
    ListItem {
        ordered: bool,
        index: usize,
    },
    TableRow {
        header: bool,
    },
    Divider,
}

/// Clean semantic block emitted by the sanitizer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SemanticBlock {
    Heading {
        level: u8,
        spans: Vec<TextSpan>,
        char_offset: u64,
        char_len: u64,
    },
    Paragraph {
        spans: Vec<TextSpan>,
        char_offset: u64,
        char_len: u64,
    },
    Blockquote {
        spans: Vec<TextSpan>,
        style: BlockStyle,
        char_offset: u64,
        char_len: u64,
    },
    CodeBlock {
        text: String,
        spans: Vec<TextSpan>,
        language: Option<String>,
        style: BlockStyle,
        char_offset: u64,
        char_len: u64,
    },
    ListItem {
        ordered: bool,
        index: usize,
        spans: Vec<TextSpan>,
        char_offset: u64,
        char_len: u64,
    },
    Image {
        src: String,
        width: Option<u32>,
        height: Option<u32>,
        char_offset: u64,
        char_len: u64,
    },
    /// One table row. Each cell holds its own spans; `char_offset` values run
    /// continuously across cells (left to right, then next row).
    TableRow {
        cells: Vec<Vec<TextSpan>>,
        header: bool,
        char_offset: u64,
        char_len: u64,
    },
    Divider {
        char_offset: u64,
        char_len: u64,
    },
}

impl SemanticBlock {
    pub fn char_offset(&self) -> u64 {
        match self {
            SemanticBlock::Heading { char_offset, .. }
            | SemanticBlock::Paragraph { char_offset, .. }
            | SemanticBlock::Blockquote { char_offset, .. }
            | SemanticBlock::CodeBlock { char_offset, .. }
            | SemanticBlock::ListItem { char_offset, .. }
            | SemanticBlock::Image { char_offset, .. }
            | SemanticBlock::TableRow { char_offset, .. }
            | SemanticBlock::Divider { char_offset, .. } => *char_offset,
        }
    }

    pub fn char_len(&self) -> u64 {
        match self {
            SemanticBlock::Heading { char_len, .. }
            | SemanticBlock::Paragraph { char_len, .. }
            | SemanticBlock::Blockquote { char_len, .. }
            | SemanticBlock::CodeBlock { char_len, .. }
            | SemanticBlock::ListItem { char_len, .. }
            | SemanticBlock::Image { char_len, .. }
            | SemanticBlock::TableRow { char_len, .. }
            | SemanticBlock::Divider { char_len, .. } => *char_len,
        }
    }

    /// Cells of a table row; `None` for other block kinds.
    pub fn table_cells(&self) -> Option<&[Vec<TextSpan>]> {
        match self {
            SemanticBlock::TableRow { cells, .. } => Some(cells),
            _ => None,
        }
    }

    pub fn spans(&self) -> &[TextSpan] {
        match self {
            SemanticBlock::Heading { spans, .. }
            | SemanticBlock::Paragraph { spans, .. }
            | SemanticBlock::Blockquote { spans, .. }
            | SemanticBlock::CodeBlock { spans, .. }
            | SemanticBlock::ListItem { spans, .. } => spans,
            _ => &[],
        }
    }

    pub fn block_kind(&self) -> Option<BlockKind> {
        match self {
            SemanticBlock::Heading { level, .. } => Some(BlockKind::Heading { level: *level }),
            SemanticBlock::Paragraph { .. } => Some(BlockKind::Paragraph),
            SemanticBlock::Blockquote { .. } => Some(BlockKind::Blockquote),
            SemanticBlock::CodeBlock { language, .. } => Some(BlockKind::CodeBlock {
                language: language.clone(),
            }),
            SemanticBlock::ListItem {
                ordered, index, ..
            } => Some(BlockKind::ListItem {
                ordered: *ordered,
                index: *index,
            }),
            SemanticBlock::TableRow { header, .. } => Some(BlockKind::TableRow { header: *header }),
            SemanticBlock::Divider { .. } => Some(BlockKind::Divider),
            SemanticBlock::Image { .. } => None,
        }
    }

    pub fn block_style(&self) -> Option<BlockStyle> {
        match self {
            SemanticBlock::Blockquote { style, .. }
            | SemanticBlock::CodeBlock { style, .. } => Some(*style),
            _ => None,
        }
    }
}

/// Stateful sanitizer that assigns continuous, strictly increasing global
/// character offsets across all chapters of a book.
#[derive(Debug, Clone, Default)]
pub struct Sanitizer {
    next_char_offset: u64,
    stylesheet: StyleRuleMap,
}

impl Sanitizer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current_offset(&self) -> u64 {
        self.next_char_offset
    }

    /// Registers a packaged EPUB stylesheet (e.g. `OEBPS/styles.css`).
    pub fn add_stylesheet(&mut self, css: &str) {
        self.stylesheet.extend_from_css(css);
    }

    pub fn sanitize(&mut self, xhtml: &str) -> Vec<SemanticBlock> {
        let arena = parse_document(DomArena::new(), ParseOpts::default()).one(xhtml);
        let mut css = String::new();
        collect_css_text(&arena, arena.document, &mut css);
        let mut rules = self.stylesheet.clone();
        if !css.trim().is_empty() {
            rules.extend_from_css(&css);
        }

        let mut blocks = Vec::new();
        self.process_container(&arena, &rules, arena.document, None, &mut blocks);
        blocks
    }

    /// Append a plain paragraph block (used by the TXT loader).
    pub fn push_paragraph(&mut self, text: &str) -> Option<SemanticBlock> {
        let raw = vec![RawSpan {
            text: text.to_string(),
            style: TextStyle::default(),
        }];
        self.emit_inline_block(
            InlineBlockKind::Paragraph,
            raw,
            TextStyle::default(),
            false,
        )
    }

    /// Append a heading block (used by the TXT loader).
    pub fn push_heading(&mut self, level: u8, text: &str) -> Option<SemanticBlock> {
        let raw = vec![RawSpan {
            text: text.to_string(),
            style: TextStyle::default(),
        }];
        self.emit_inline_block(
            InlineBlockKind::Heading(level.clamp(1, 6)),
            raw,
            TextStyle::default(),
            false,
        )
    }

    fn process_container(
        &mut self,
        arena: &DomArena,
        rules: &StyleRuleMap,
        node: usize,
        node_cs: Option<&ComputedStyle>,
        out: &mut Vec<SemanticBlock>,
    ) {
        let container_style = node_cs
            .map(block_text_style)
            .unwrap_or_else(TextStyle::default);
        let preserve = node_cs.is_some_and(|cs| cs.preserve_whitespace);
        let mut pending: Vec<InlineItem> = Vec::new();
        let children = arena.nodes[node].children.clone();
        for child in children {
            match &arena.nodes[child].data {
                NodeData::Text(text) => {
                    pending.push(InlineItem::Span(RawSpan {
                        text: normalize_text(text, preserve),
                        style: container_style,
                    }));
                }
                NodeData::Element { name, .. } => {
                    let tag = local_tag(name);
                    if is_skip_tag(&tag) {
                        continue;
                    }
                    if is_block_element(&tag) {
                        self.flush_inline_items(
                            &mut pending,
                            InlineBlockKind::Paragraph,
                            container_style,
                            preserve,
                            out,
                        );
                        self.process_block(arena, rules, child, &tag, node_cs, out);
                    } else {
                        collect_inline_items(
                            arena,
                            rules,
                            child,
                            node_cs,
                            None,
                            preserve,
                            &mut pending,
                        );
                    }
                }
                _ => {}
            }
        }
        self.flush_inline_items(
            &mut pending,
            InlineBlockKind::Paragraph,
            container_style,
            preserve,
            out,
        );
    }

    fn process_block(
        &mut self,
        arena: &DomArena,
        rules: &StyleRuleMap,
        node: usize,
        tag: &str,
        parent_cs: Option<&ComputedStyle>,
        out: &mut Vec<SemanticBlock>,
    ) {
        if tag == "img" {
            if let Some(src) = attr_value(arena, node, "src") {
                if !src.trim().is_empty() {
                    let width = image_dimension_attr(arena, node, "width");
                    let height = image_dimension_attr(arena, node, "height");
                    out.push(self.make_image(src, width, height));
                }
            }
            return;
        }
        if tag == "hr" {
            out.push(self.make_divider());
            return;
        }

        let cs = compute_element_style(arena, rules, node, parent_cs);

        if tag == "pre" {
            if let Some(block) = self.collect_code_block(arena, rules, node, &cs) {
                out.push(block);
            }
            return;
        }

        if let Some(level) = heading_level(tag) {
            let style = block_text_style(&cs);
            let mut items = Vec::new();
            collect_children_inline(
                arena,
                rules,
                node,
                Some(&cs),
                None,
                cs.preserve_whitespace,
                &mut items,
            );
            self.flush_inline_items(
                &mut items,
                InlineBlockKind::Heading(level),
                style,
                cs.preserve_whitespace,
                out,
            );
            return;
        }

        if tag == "blockquote" {
            self.process_blockquote(arena, rules, node, &cs, out);
            return;
        }

        if tag == "ul" || tag == "ol" {
            self.process_list(arena, rules, node, tag == "ol", &cs, out);
            return;
        }

        if tag == "table" {
            self.process_table(arena, rules, node, &cs, out);
            return;
        }

        if tag == "dl" {
            self.process_definition_list(arena, rules, node, &cs, out);
            return;
        }

        if tag == "dt" {
            self.emit_styled_paragraph(arena, rules, node, &cs, true, 0, out);
            return;
        }

        if tag == "dd" {
            self.emit_styled_paragraph(arena, rules, node, &cs, false, 20, out);
            return;
        }

        if tag == "li" {
            let style = block_text_style(&cs);
            let mut items = Vec::new();
            collect_children_inline(
                arena,
                rules,
                node,
                Some(&cs),
                None,
                cs.preserve_whitespace,
                &mut items,
            );
            self.flush_inline_items(
                &mut items,
                InlineBlockKind::ListItem {
                    ordered: false,
                    index: 1,
                },
                style,
                cs.preserve_whitespace,
                out,
            );
            return;
        }

        if is_block_container(tag) {
            self.process_container(arena, rules, node, Some(&cs), out);
            return;
        }

        // Paragraph and any other block leaf.
        let style = block_text_style(&cs);
        let mut items = Vec::new();
        collect_children_inline(
            arena,
            rules,
            node,
            Some(&cs),
            None,
            cs.preserve_whitespace,
            &mut items,
        );
        self.flush_inline_items(
            &mut items,
            InlineBlockKind::Paragraph,
            style,
            cs.preserve_whitespace,
            out,
        );
    }

    /// `<dl>`: each `<dt>` becomes a bold paragraph and each `<dd>` an
    /// indented paragraph, in document order.
    fn process_definition_list(
        &mut self,
        arena: &DomArena,
        rules: &StyleRuleMap,
        node: usize,
        cs: &ComputedStyle,
        out: &mut Vec<SemanticBlock>,
    ) {
        for &child in &arena.nodes[node].children {
            let NodeData::Element { name, .. } = &arena.nodes[child].data else {
                continue;
            };
            let tag = local_tag(name);
            if is_skip_tag(&tag) {
                continue;
            }
            if tag == "dt" {
                let child_cs = compute_element_style(arena, rules, child, Some(cs));
                self.emit_styled_paragraph(arena, rules, child, &child_cs, true, 0, out);
            } else if tag == "dd" {
                let child_cs = compute_element_style(arena, rules, child, Some(cs));
                self.emit_styled_paragraph(arena, rules, child, &child_cs, false, 20, out);
            } else if tag == "dfn" || is_block_container(&tag) {
                let child_cs = compute_element_style(arena, rules, child, Some(cs));
                self.process_definition_list(arena, rules, child, &child_cs, out);
            } else {
                self.process_block(arena, rules, child, &tag, Some(cs), out);
            }
        }
    }

    /// Emits one paragraph with an optional bold override (definition terms)
    /// and left indent in tenths of an em (definition bodies).
    #[allow(clippy::too_many_arguments)]
    fn emit_styled_paragraph(
        &mut self,
        arena: &DomArena,
        rules: &StyleRuleMap,
        node: usize,
        cs: &ComputedStyle,
        bold: bool,
        left_indent_em_x10: u16,
        out: &mut Vec<SemanticBlock>,
    ) {
        let style = block_text_style(cs);
        let mut items = Vec::new();
        collect_children_inline(
            arena,
            rules,
            node,
            Some(cs),
            None,
            cs.preserve_whitespace,
            &mut items,
        );
        if bold || left_indent_em_x10 > 0 {
            for item in &mut items {
                if let InlineItem::Span(span) = item {
                    if bold {
                        span.style.bold = true;
                    }
                    if left_indent_em_x10 > 0 {
                        span.style.left_indent_em_x10 = left_indent_em_x10;
                    }
                }
            }
        }
        self.flush_inline_items(
            &mut items,
            InlineBlockKind::Paragraph,
            style,
            cs.preserve_whitespace,
            out,
        );
    }

    fn process_blockquote(
        &mut self,
        arena: &DomArena,
        rules: &StyleRuleMap,
        node: usize,
        cs: &ComputedStyle,
        out: &mut Vec<SemanticBlock>,
    ) {
        let block_style = block_style_from_computed(cs, 100, false);
        let text_style = block_text_style(cs);
        let mut pending: Vec<InlineItem> = Vec::new();
        let children = arena.nodes[node].children.clone();
        for child in children {
            let is_nested_block = match &arena.nodes[child].data {
                NodeData::Element { name, .. } => {
                    let tag = local_tag(name);
                    !is_skip_tag(&tag) && is_block_element(&tag)
                }
                _ => false,
            };
            if is_nested_block {
                self.flush_inline_items(
                    &mut pending,
                    InlineBlockKind::Blockquote(block_style),
                    text_style,
                    false,
                    out,
                );
                if let NodeData::Element { name, .. } = &arena.nodes[child].data {
                    let tag = local_tag(name);
                    self.process_block(arena, rules, child, &tag, Some(cs), out);
                }
            } else {
                collect_inline_items(
                    arena,
                    rules,
                    child,
                    Some(cs),
                    None,
                    cs.preserve_whitespace,
                    &mut pending,
                );
            }
        }
        self.flush_inline_items(
            &mut pending,
            InlineBlockKind::Blockquote(block_style),
            text_style,
            cs.preserve_whitespace,
            out,
        );
    }

    fn process_list(
        &mut self,
        arena: &DomArena,
        rules: &StyleRuleMap,
        node: usize,
        ordered: bool,
        cs: &ComputedStyle,
        out: &mut Vec<SemanticBlock>,
    ) {
        let mut index = 0usize;
        let children = arena.nodes[node].children.clone();
        for child in children {
            let NodeData::Element { name, .. } = &arena.nodes[child].data else {
                continue;
            };
            if local_tag(name) != "li" {
                continue;
            }
            index += 1;
            let li_cs = compute_element_style(arena, rules, child, Some(cs));
            let style = block_text_style(&li_cs);
            let mut items = Vec::new();
            collect_children_inline(
                arena,
                rules,
                child,
                Some(&li_cs),
                None,
                li_cs.preserve_whitespace,
                &mut items,
            );
            self.flush_inline_items(
                &mut items,
                InlineBlockKind::ListItem { ordered, index },
                style,
                li_cs.preserve_whitespace,
                out,
            );
        }
    }

    fn process_table(
        &mut self,
        arena: &DomArena,
        rules: &StyleRuleMap,
        node: usize,
        cs: &ComputedStyle,
        out: &mut Vec<SemanticBlock>,
    ) {
        let mut rows: Vec<(usize, bool)> = Vec::new();
        collect_table_rows(arena, node, false, &mut rows);
        for (row, in_thead) in rows {
            let mut raw_cells: Vec<Vec<RawSpan>> = Vec::new();
            let mut has_cell = false;
            let mut all_header_cells = true;
            for &child in &arena.nodes[row].children {
                let NodeData::Element { name, .. } = &arena.nodes[child].data else {
                    continue;
                };
                let cell_tag = local_tag(name);
                if cell_tag != "td" && cell_tag != "th" {
                    continue;
                }
                has_cell = true;
                if cell_tag != "th" {
                    all_header_cells = false;
                }
                let cell_cs = compute_element_style(arena, rules, child, Some(cs));
                let mut items = Vec::new();
                collect_children_inline(
                    arena,
                    rules,
                    child,
                    Some(&cell_cs),
                    None,
                    false,
                    &mut items,
                );
                let mut cell_raw: Vec<RawSpan> = Vec::new();
                for item in items {
                    if let InlineItem::Span(span) = item {
                        cell_raw.push(span);
                    }
                }
                let mut normalized = normalize_raw_spans(&cell_raw, false, false);
                if cell_tag == "th" {
                    for span in &mut normalized {
                        span.style.bold = true;
                    }
                }
                raw_cells.push(normalized);
            }
            if !has_cell {
                continue;
            }
            let header = in_thead || (all_header_cells && raw_cells.iter().any(|cell| !cell.is_empty()));
            let total_chars: usize = raw_cells
                .iter()
                .flat_map(|cell| cell.iter())
                .map(|span| span.text.chars().count())
                .sum();
            if total_chars == 0 {
                continue;
            }
            let start = self.next_char_offset;
            let mut cursor = start;
            let mut cells = Vec::with_capacity(raw_cells.len());
            for cell in raw_cells {
                let mut spans = Vec::with_capacity(cell.len());
                for raw in cell {
                    let len = raw.text.chars().count() as u64;
                    spans.push(TextSpan {
                        text: raw.text,
                        style: raw.style,
                        char_offset: cursor,
                    });
                    cursor += len;
                }
                cells.push(spans);
            }
            let char_len = cursor - start;
            self.next_char_offset = cursor + 1;
            out.push(SemanticBlock::TableRow {
                cells,
                header,
                char_offset: start,
                char_len,
            });
        }
    }

    fn collect_code_block(
        &mut self,
        arena: &DomArena,
        rules: &StyleRuleMap,
        node: usize,
        cs: &ComputedStyle,
    ) -> Option<SemanticBlock> {
        let mut raw: Vec<RawSpan> = Vec::new();
        let base_style = pre_text_style(cs);
        for &child in &arena.nodes[node].children {
            collect_pre_node(arena, rules, child, cs, base_style, &mut raw);
        }
        let mut spans = normalize_code_spans(raw);
        if spans.is_empty() {
            return None;
        }
        let text: String = spans.iter().map(|span| span.text.as_str()).collect();
        if text.is_empty() {
            return None;
        }
        let language = detect_code_language(arena, node);
        if let Some(lang) = language.as_deref() {
            spans = apply_syntax_highlight(spans, lang);
        }
        let start = self.next_char_offset;
        let mut cursor = start;
        let mut out_spans = Vec::with_capacity(spans.len());
        for span in spans.drain(..) {
            let len = span.text.chars().count() as u64;
            out_spans.push(TextSpan {
                text: span.text,
                style: span.style,
                char_offset: cursor,
            });
            cursor += len;
        }
        let char_len = cursor - start;
        self.next_char_offset = cursor + 1;

        let mut style = block_style_from_computed(cs, 90, true);
        style.preserve_whitespace = true;
        if style.font_size_percent == 0 {
            style.font_size_percent = 90;
        }
        Some(SemanticBlock::CodeBlock {
            text,
            spans: out_spans,
            language,
            style,
            char_offset: start,
            char_len,
        })
    }

    fn flush_inline_items(
        &mut self,
        items: &mut Vec<InlineItem>,
        kind: InlineBlockKind,
        block_style: TextStyle,
        preserve: bool,
        out: &mut Vec<SemanticBlock>,
    ) {
        let drained: Vec<InlineItem> = std::mem::take(items);
        let mut spans: Vec<RawSpan> = Vec::new();
        for item in drained {
            match item {
                InlineItem::Span(span) => spans.push(span),
                InlineItem::Image {
                    src,
                    width,
                    height,
                } => {
                    if let Some(block) =
                        self.emit_inline_block(kind.clone(), std::mem::take(&mut spans), block_style, preserve)
                    {
                        out.push(block);
                    }
                    if !src.trim().is_empty() {
                        out.push(self.make_image(src, width, height));
                    }
                }
                InlineItem::Divider => {
                    if let Some(block) =
                        self.emit_inline_block(kind.clone(), std::mem::take(&mut spans), block_style, preserve)
                    {
                        out.push(block);
                    }
                    out.push(self.make_divider());
                }
            }
        }
        if let Some(block) = self.emit_inline_block(kind, spans, block_style, preserve) {
            out.push(block);
        }
    }

    fn emit_inline_block(
        &mut self,
        kind: InlineBlockKind,
        raw: Vec<RawSpan>,
        block_style: TextStyle,
        preserve: bool,
    ) -> Option<SemanticBlock> {
        let spans = normalize_raw_spans(&raw, block_style.first_line_indent, preserve);
        if spans.is_empty() {
            return None;
        }
        let start = self.next_char_offset;
        let mut cursor = start;
        let mut out_spans = Vec::with_capacity(spans.len());
        for span in spans {
            let len = span.text.chars().count() as u64;
            out_spans.push(TextSpan {
                text: span.text,
                style: span.style,
                char_offset: cursor,
            });
            cursor += len;
        }
        let char_len = cursor - start;
        self.next_char_offset = cursor + 1;
        Some(match kind {
            InlineBlockKind::Heading(level) => SemanticBlock::Heading {
                level,
                spans: out_spans,
                char_offset: start,
                char_len,
            },
            InlineBlockKind::Paragraph => SemanticBlock::Paragraph {
                spans: out_spans,
                char_offset: start,
                char_len,
            },
            InlineBlockKind::Blockquote(style) => SemanticBlock::Blockquote {
                spans: out_spans,
                style,
                char_offset: start,
                char_len,
            },
            InlineBlockKind::ListItem { ordered, index } => SemanticBlock::ListItem {
                ordered,
                index,
                spans: out_spans,
                char_offset: start,
                char_len,
            },
        })
    }

    fn make_image(
        &mut self,
        src: String,
        width: Option<u32>,
        height: Option<u32>,
    ) -> SemanticBlock {
        let offset = self.next_char_offset;
        self.next_char_offset = offset + 1;
        SemanticBlock::Image {
            src,
            width,
            height,
            char_offset: offset,
            char_len: 0,
        }
    }

    fn make_divider(&mut self) -> SemanticBlock {
        let offset = self.next_char_offset;
        self.next_char_offset = offset + 1;
        SemanticBlock::Divider {
            char_offset: offset,
            char_len: 0,
        }
    }
}

#[derive(Debug, Clone)]
enum InlineBlockKind {
    Heading(u8),
    Paragraph,
    Blockquote(BlockStyle),
    ListItem { ordered: bool, index: usize },
}

#[derive(Debug, Clone)]
struct RawSpan {
    text: String,
    style: TextStyle,
}

#[derive(Debug, Clone)]
enum InlineItem {
    Span(RawSpan),
    Image {
        src: String,
        width: Option<u32>,
        height: Option<u32>,
    },
    Divider,
}

fn compute_element_style(
    arena: &DomArena,
    rules: &StyleRuleMap,
    node: usize,
    parent_cs: Option<&ComputedStyle>,
) -> ComputedStyle {
    let chain = element_chain(arena, node, rules.needs_sibling_context());
    let inline_style = attr_value(arena, node, "style");
    rules.resolve_inherited(&chain, inline_style.as_deref(), parent_cs)
}

fn element_chain(arena: &DomArena, node: usize, with_siblings: bool) -> Vec<ElementInfo> {
    let mut chain = Vec::new();
    let mut cursor = Some(node);
    while let Some(current) = cursor {
        if let Some(info) = element_info(arena, current, with_siblings) {
            chain.push(info);
        }
        cursor = arena.nodes[current].parent;
    }
    chain.reverse();
    chain
}

/// Builds selector-matching data for one DOM element. Sibling position and
/// preceding siblings are only collected when the stylesheet needs them.
fn element_info(arena: &DomArena, node: usize, with_siblings: bool) -> Option<ElementInfo> {
    let NodeData::Element { name, attrs } = &arena.nodes[node].data else {
        return None;
    };
    let tag = local_tag(name);
    let id = attrs
        .iter()
        .find(|(attr_name, _)| attr_name.eq_ignore_ascii_case("id"))
        .map(|(_, value)| value.as_str());
    let class = attrs
        .iter()
        .find(|(attr_name, _)| attr_name.eq_ignore_ascii_case("class"))
        .map(|(_, value)| value.as_str());
    let mut info = ElementInfo::from_parts(&tag, id, class).with_attributes(attrs);
    if with_siblings {
        if let Some(parent) = arena.nodes[node].parent {
            let siblings: Vec<usize> = arena.nodes[parent]
                .children
                .iter()
                .copied()
                .filter(|&child| matches!(arena.nodes[child].data, NodeData::Element { .. }))
                .collect();
            if let Some(position) = siblings.iter().position(|&child| child == node) {
                info = info.with_sibling_position(position, siblings.len());
                if position > 0 {
                    let previous = siblings[..position]
                        .iter()
                        .filter_map(|&child| element_info(arena, child, false))
                        .collect();
                    info = info.with_previous_siblings(previous);
                }
            }
        }
    }
    Some(info)
}

fn text_style_from_computed(
    cs: &ComputedStyle,
    inline_code: bool,
    inherited_bg: Option<StyleColor>,
) -> TextStyle {
    let font_kind = cs.font_family.unwrap_or(FontKind::Serif);
    let scale = cs
        .font_size_scale
        .map(|scale| (scale * 100.0).round().clamp(50.0, 250.0) as u16)
        .unwrap_or(100);
    TextStyle {
        bold: cs.font_weight.is_some_and(|weight| weight >= 600),
        italic: cs.is_italic,
        code: matches!(font_kind, FontKind::Monospace),
        first_line_indent: cs.first_line_indent,
        font_kind,
        font_size_percent: scale,
        text_color: cs.text_color.map(StyleColor::from_rgba_f32),
        background_color: cs
            .background_color
            .map(StyleColor::from_rgba_f32)
            .or(inherited_bg),
        inline_code,
        text_align: cs.text_align,
        superscript: cs.superscript,
        subscript: cs.subscript,
        left_indent_em_x10: 0,
    }
}

/// Text style for direct text of block containers (background belongs to the
/// block box, not to inline capsules).
fn block_text_style(cs: &ComputedStyle) -> TextStyle {
    let mut style = text_style_from_computed(cs, false, None);
    style.background_color = None;
    style.inline_code = false;
    style
}

fn pre_text_style(cs: &ComputedStyle) -> TextStyle {
    let scale = cs
        .font_size_scale
        .map(|scale| (scale * 100.0).round().clamp(50.0, 250.0) as u16)
        .unwrap_or(90);
    TextStyle {
        bold: cs.font_weight.is_some_and(|weight| weight >= 600),
        italic: cs.is_italic,
        code: true,
        first_line_indent: false,
        font_kind: FontKind::Monospace,
        font_size_percent: scale,
        text_color: cs.text_color.map(StyleColor::from_rgba_f32),
        background_color: None,
        inline_code: false,
        text_align: TextAlign::Left,
        superscript: false,
        subscript: false,
        left_indent_em_x10: 0,
    }
}

fn block_style_from_computed(
    cs: &ComputedStyle,
    default_scale_percent: u16,
    preserve_whitespace: bool,
) -> BlockStyle {
    let px = |value: f32| -> u16 { value.round().clamp(0.0, 256.0) as u16 };
    BlockStyle {
        background_color: cs.background_color.map(StyleColor::from_rgba_f32),
        border_color: cs
            .border_left
            .map(|border| StyleColor::from_rgba_f32(border.color)),
        border_width: cs
            .border_left
            .map(|border| border.width.round().clamp(0.0, 64.0) as u16)
            .unwrap_or(0),
        border_radius: cs.border_radius.round().clamp(0.0, 64.0) as u16,
        padding: [
            px(cs.padding[0]),
            px(cs.padding[1]),
            px(cs.padding[2]),
            px(cs.padding[3]),
        ],
        margin_vertical: [px(cs.margin_vertical[0]), px(cs.margin_vertical[1])],
        font_size_percent: cs
            .font_size_scale
            .map(|scale| (scale * 100.0).round().clamp(50.0, 250.0) as u16)
            .unwrap_or(default_scale_percent),
        preserve_whitespace,
        text_align: cs.text_align,
    }
}

fn collect_inline_items(
    arena: &DomArena,
    rules: &StyleRuleMap,
    node: usize,
    parent_cs: Option<&ComputedStyle>,
    parent_inline_bg: Option<StyleColor>,
    preserve: bool,
    out: &mut Vec<InlineItem>,
) {
    match &arena.nodes[node].data {
        NodeData::Text(text) => {
            let style = parent_cs
                .map(|cs| text_style_from_computed(cs, false, parent_inline_bg))
                .unwrap_or_default();
            out.push(InlineItem::Span(RawSpan {
                text: normalize_text(text, preserve),
                style,
            }));
        }
        NodeData::Element { name, .. } => {
            let tag = local_tag(name);
            if is_skip_tag(&tag) {
                return;
            }
            if tag == "br" {
                out.push(InlineItem::Span(RawSpan {
                    text: "\u{000B}".to_string(),
                    style: parent_cs
                        .map(block_text_style)
                        .unwrap_or_default(),
                }));
                return;
            }
            if tag == "img" {
                if let Some(src) = attr_value(arena, node, "src") {
                    let width = image_dimension_attr(arena, node, "width");
                    let height = image_dimension_attr(arena, node, "height");
                    out.push(InlineItem::Image {
                        src,
                        width,
                        height,
                    });
                }
                return;
            }
            if tag == "hr" {
                out.push(InlineItem::Divider);
                return;
            }
            let mut cs = compute_element_style(arena, rules, node, parent_cs);
            if tag == "sup" {
                cs.superscript = true;
            } else if tag == "sub" {
                cs.subscript = true;
            }
            let is_inline_code = tag == "code";
            let next_bg = cs
                .background_color
                .map(StyleColor::from_rgba_f32)
                .or(parent_inline_bg);
            let child_preserve = preserve || cs.preserve_whitespace;

            if is_inline_code {
                let style = text_style_from_computed(&cs, true, next_bg);
                let mut merged = style;
                merged.code = true;
                merged.font_kind = FontKind::Monospace;
                // Inline code with only whitespace collapses to its children.
                for &child in &arena.nodes[node].children {
                    match &arena.nodes[child].data {
                        NodeData::Text(text) => {
                            out.push(InlineItem::Span(RawSpan {
                                text: normalize_text(text, child_preserve),
                                style: merged,
                            }));
                        }
                        NodeData::Element { .. } => {
                            collect_inline_items(
                                arena,
                                rules,
                                child,
                                Some(&cs),
                                next_bg,
                                child_preserve,
                                out,
                            );
                        }
                        _ => {}
                    }
                }
                return;
            }

            for &child in &arena.nodes[node].children {
                collect_inline_items(
                    arena,
                    rules,
                    child,
                    Some(&cs),
                    next_bg,
                    child_preserve,
                    out,
                );
            }
        }
        _ => {}
    }
}

fn collect_children_inline(
    arena: &DomArena,
    rules: &StyleRuleMap,
    node: usize,
    parent_cs: Option<&ComputedStyle>,
    parent_inline_bg: Option<StyleColor>,
    preserve: bool,
    out: &mut Vec<InlineItem>,
) {
    for &child in &arena.nodes[node].children {
        collect_inline_items(
            arena,
            rules,
            child,
            parent_cs,
            parent_inline_bg,
            preserve,
            out,
        );
    }
}

fn collect_pre_node(
    arena: &DomArena,
    rules: &StyleRuleMap,
    node: usize,
    parent_cs: &ComputedStyle,
    inherited_style: TextStyle,
    out: &mut Vec<RawSpan>,
) {
    match &arena.nodes[node].data {
        NodeData::Text(text) => {
            let normalized = normalize_pre_text(text);
            if !normalized.is_empty() {
                out.push(RawSpan {
                    text: normalized,
                    style: inherited_style,
                });
            }
        }
        NodeData::Element { name, .. } => {
            let tag = local_tag(name);
            if is_skip_tag(&tag) {
                return;
            }
            if tag == "br" {
                out.push(RawSpan {
                    text: "\n".to_string(),
                    style: inherited_style,
                });
                return;
            }
            if tag == "img" {
                return;
            }
            let cs = compute_element_style(arena, rules, node, Some(parent_cs));
            let mut style = pre_text_style(&cs);
            // Preserve the base size and code flag even if a nested span sets
            // a font shorthand that the lightweight mapper does not parse.
            if inherited_style.font_size_percent > 0 && cs.font_size_scale.is_none() {
                style.font_size_percent = inherited_style.font_size_percent;
            }
            for &child in &arena.nodes[node].children {
                collect_pre_node(arena, rules, child, &cs, style, out);
            }
        }
        _ => {}
    }
}

fn image_dimension_attr(arena: &DomArena, node: usize, attr: &str) -> Option<u32> {
    let value = attr_value(arena, node, attr)?;
    let digits: String = value
        .trim()
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    digits.parse::<u32>().ok().filter(|value| *value > 0)
}

fn collect_table_rows(
    arena: &DomArena,
    node: usize,
    in_thead: bool,
    out: &mut Vec<(usize, bool)>,
) {
    for &child in &arena.nodes[node].children {
        if let NodeData::Element { name, .. } = &arena.nodes[child].data {
            let tag = local_tag(name);
            if tag == "tr" {
                out.push((child, in_thead));
            } else if tag != "table" {
                collect_table_rows(arena, child, in_thead || tag == "thead", out);
            }
        }
    }
}

const SYNTAX_KEYWORD_COLOR: StyleColor = StyleColor::rgba(0x00, 0x33, 0xB3, 0xFF);
const SYNTAX_STRING_COLOR: StyleColor = StyleColor::rgba(0xA3, 0x15, 0x15, 0xFF);
const SYNTAX_COMMENT_COLOR: StyleColor = StyleColor::rgba(0x6A, 0x73, 0x7D, 0xFF);
const SYNTAX_NUMBER_COLOR: StyleColor = StyleColor::rgba(0x09, 0x86, 0x58, 0xFF);

const SYNTAX_KEYWORDS_COMMON: &[&str] = &[
    "if", "else", "for", "while", "loop", "match", "switch", "case", "break", "continue",
    "return", "fn", "func", "function", "def", "class", "struct", "enum", "interface", "impl",
    "trait", "let", "const", "var", "val", "mut", "pub", "private", "public", "protected",
    "static", "final", "import", "from", "use", "mod", "module", "package", "namespace",
    "include", "using", "type", "typedef", "true", "false", "null", "nil", "None", "True",
    "False", "self", "this", "super", "async", "await", "try", "catch", "except", "finally",
    "throw", "raise", "yield", "in", "of", "as", "is", "new", "delete", "sizeof", "void",
    "int", "float", "double", "char", "bool", "boolean", "byte", "string", "str", "String",
    "u8", "u16", "u32", "u64", "i32", "i64", "usize", "f32", "f64", "error", "go", "chan",
    "map", "range", "select", "defer", "where", "unsafe", "dyn", "crate", "elif", "lambda",
    "pass", "with", "end", "then", "do", "begin", "and", "or", "not",
];

const SYNTAX_KEYWORDS_GO: &[&str] = &[
    "package", "func", "var", "const", "type", "struct", "interface", "import", "return",
    "if", "else", "for", "range", "go", "defer", "chan", "select", "switch", "case", "break",
    "continue", "fallthrough", "default", "map", "nil", "true", "false", "iota", "make", "new",
];

const SYNTAX_KEYWORDS_RUST: &[&str] = &[
    "fn", "let", "mut", "pub", "impl", "trait", "struct", "enum", "match", "use", "mod",
    "self", "super", "crate", "where", "unsafe", "dyn", "async", "await", "move", "ref",
    "loop", "while", "for", "in", "if", "else", "return", "break", "continue", "const",
    "static", "type", "as", "true", "false",
];

const SYNTAX_KEYWORDS_PY: &[&str] = &[
    "def", "class", "return", "if", "elif", "else", "for", "while", "break", "continue",
    "import", "from", "as", "pass", "with", "try", "except", "finally", "raise", "yield",
    "lambda", "None", "True", "False", "and", "or", "not", "in", "is", "async", "await",
    "self", "global", "nonlocal", "del", "assert",
];

const SYNTAX_KEYWORDS_JS: &[&str] = &[
    "function", "var", "let", "const", "class", "extends", "return", "if", "else", "for",
    "while", "do", "switch", "case", "break", "continue", "import", "export", "from",
    "default", "new", "this", "super", "try", "catch", "finally", "throw", "typeof",
    "instanceof", "void", "delete", "in", "of", "async", "await", "yield", "true", "false",
    "null", "undefined", "interface", "type", "enum", "implements", "public", "private",
    "protected", "readonly", "static", "as",
];

const SYNTAX_KEYWORDS_SQL: &[&str] = &[
    "SELECT", "FROM", "WHERE", "INSERT", "INTO", "VALUES", "UPDATE", "SET", "DELETE",
    "CREATE", "TABLE", "INDEX", "DROP", "ALTER", "JOIN", "LEFT", "RIGHT", "INNER", "ON",
    "AND", "OR", "NOT", "NULL", "IS", "AS", "ORDER", "BY", "GROUP", "HAVING", "LIMIT",
    "select", "from", "where", "insert", "into", "values", "update", "set", "delete", "create",
    "table", "join", "on", "and", "or", "not", "null", "as", "order", "by", "group",
];

fn syntax_language_family(language: &str) -> Option<&'static str> {
    let normalized = language.trim().to_ascii_lowercase();
    let language = normalized.as_str();
    match language {
        "rust" | "rs" => Some("rust"),
        "go" | "golang" => Some("go"),
        "python" | "py" | "python3" => Some("python"),
        "js" | "javascript" | "jsx" | "ts" | "typescript" | "tsx" => Some("js"),
        "c" | "h" | "cpp" | "c++" | "cc" | "cxx" | "hpp" | "java" | "kotlin" | "kt"
        | "csharp" | "cs" | "swift" | "dart" | "scala" | "php" | "objective-c" => Some("clike"),
        "sql" => Some("sql"),
        "sh" | "bash" | "shell" | "zsh" | "console" => Some("shell"),
        "ruby" | "rb" => Some("python"),
        "json" | "yaml" | "yml" | "toml" | "ini" => Some("config"),
        "html" | "xml" | "xhtml" | "svg" => Some("markup"),
        "css" | "scss" | "less" => Some("css"),
        "lua" => Some("lua"),
        _ => None,
    }
}

fn syntax_is_keyword(family: &str, ident: &str) -> bool {
    if SYNTAX_KEYWORDS_COMMON.contains(&ident) {
        return true;
    }
    let extra: &[&str] = match family {
        "go" => SYNTAX_KEYWORDS_GO,
        "rust" => SYNTAX_KEYWORDS_RUST,
        "python" | "shell" => SYNTAX_KEYWORDS_PY,
        "js" => SYNTAX_KEYWORDS_JS,
        "sql" => SYNTAX_KEYWORDS_SQL,
        _ => &[],
    };
    extra.contains(&ident)
}

fn syntax_line_comment(family: &str, chars: &[(char, TextStyle)], index: usize) -> bool {
    let rest_has = |prefix: &str| -> bool {
        let mut cursor = index;
        for expected in prefix.chars() {
            match chars.get(cursor) {
                Some((ch, _)) if *ch == expected => cursor += 1,
                _ => return false,
            }
        }
        true
    };
    if rest_has("//") || rest_has("<!--") {
        return true;
    }
    match family {
        "python" | "shell" | "config" => rest_has("#"),
        "sql" | "lua" => rest_has("--"),
        _ => false,
    }
}

/// Whether the language family uses C-style `/* ... */` block comments.
fn syntax_supports_block_comment(family: &str) -> bool {
    matches!(
        family,
        "rust" | "go" | "js" | "clike" | "css" | "sql"
    )
}

/// Lightweight lexer state carried across newlines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyntaxState {
    Normal,
    BlockComment,
    String {
        quote: char,
        triple: bool,
        multiline: bool,
        escapes: bool,
    },
}

/// Applies lightweight rule-based syntax colours when a code block has a
/// language but no colours from the source XHTML. The original character
/// sequence is always preserved.
///
/// Highlighting uses a small cross-line state machine so block comments and
/// backtick/triple-quoted strings keep their colour across line breaks, and
/// comment markers inside strings are never treated as comments.
fn apply_syntax_highlight(spans: Vec<RawSpan>, language: &str) -> Vec<RawSpan> {
    let Some(family) = syntax_language_family(language) else {
        return spans;
    };
    if spans.iter().any(|span| span.style.text_color.is_some()) {
        return spans;
    }
    let mut chars: Vec<(char, TextStyle)> = Vec::new();
    for span in &spans {
        for ch in span.text.chars() {
            chars.push((ch, span.style));
        }
    }
    if chars.is_empty() {
        return spans;
    }

    let mut out: Vec<RawSpan> = Vec::new();
    let push = |out: &mut Vec<RawSpan>, text: &str, style: TextStyle| {
        if text.is_empty() {
            return;
        }
        if let Some(last) = out.last_mut() {
            if last.style == style {
                last.text.push_str(text);
                return;
            }
        }
        out.push(RawSpan {
            text: text.to_string(),
            style,
        });
    };
    let colored = |base: TextStyle, color: StyleColor| -> TextStyle {
        let mut style = base;
        style.text_color = Some(color);
        style
    };
    let char_at = |index: usize| -> Option<char> { chars.get(index).map(|(ch, _)| *ch) };

    let mut index = 0usize;
    let mut state = SyntaxState::Normal;
    while index < chars.len() {
        match state {
            SyntaxState::BlockComment => {
                let base_style = chars[index].1;
                let mut text = String::new();
                let mut closed = false;
                while index < chars.len() {
                    let current = chars[index].0;
                    text.push(current);
                    index += 1;
                    if current == '*' && char_at(index) == Some('/') {
                        text.push('/');
                        index += 1;
                        closed = true;
                        break;
                    }
                }
                push(&mut out, &text, colored(base_style, SYNTAX_COMMENT_COLOR));
                if closed {
                    state = SyntaxState::Normal;
                }
                continue;
            }
            SyntaxState::String {
                quote,
                triple,
                multiline,
                escapes,
            } => {
                let base_style = chars[index].1;
                let mut text = String::new();
                let mut escaped = false;
                let mut closed = false;
                while index < chars.len() {
                    let current = chars[index].0;
                    if escaped {
                        text.push(current);
                        index += 1;
                        escaped = false;
                        continue;
                    }
                    if current == '\\' && escapes {
                        text.push(current);
                        index += 1;
                        escaped = true;
                        continue;
                    }
                    if triple {
                        if current == quote
                            && char_at(index + 1) == Some(quote)
                            && char_at(index + 2) == Some(quote)
                        {
                            text.push(quote);
                            text.push(quote);
                            text.push(quote);
                            index += 3;
                            closed = true;
                            break;
                        }
                    } else if current == quote {
                        text.push(current);
                        index += 1;
                        closed = true;
                        break;
                    }
                    if !multiline && current == '\n' {
                        // Leave the newline for the Normal state so the line
                        // break itself keeps the base style.
                        break;
                    }
                    text.push(current);
                    index += 1;
                }
                push(&mut out, &text, colored(base_style, SYNTAX_STRING_COLOR));
                if closed || (!multiline && char_at(index) == Some('\n')) {
                    state = SyntaxState::Normal;
                }
                continue;
            }
            SyntaxState::Normal => {}
        }

        let (ch, base_style) = chars[index];
        if ch.is_whitespace() {
            push(&mut out, &ch.to_string(), base_style);
            index += 1;
            continue;
        }
        // Line comments: consume until end of line.
        if syntax_line_comment(family, &chars, index) {
            let mut text = String::new();
            while index < chars.len() && chars[index].0 != '\n' {
                text.push(chars[index].0);
                index += 1;
            }
            push(&mut out, &text, colored(base_style, SYNTAX_COMMENT_COLOR));
            continue;
        }
        // Block comments: open a cross-line comment state.
        if ch == '/'
            && char_at(index + 1) == Some('*')
            && syntax_supports_block_comment(family)
        {
            let mut text = String::new();
            text.push('/');
            text.push('*');
            index += 2;
            let mut closed = false;
            while index < chars.len() {
                let current = chars[index].0;
                text.push(current);
                index += 1;
                if current == '*' && char_at(index) == Some('/') {
                    text.push('/');
                    index += 1;
                    closed = true;
                    break;
                }
            }
            push(&mut out, &text, colored(base_style, SYNTAX_COMMENT_COLOR));
            if !closed {
                state = SyntaxState::BlockComment;
            }
            continue;
        }
        // Strings: open a cross-line state for backticks / triple quotes.
        if ch == '"' || ch == '\'' || ch == '`' {
            let quote = ch;
            let triple = family == "python"
                && quote != '`'
                && char_at(index + 1) == Some(quote)
                && char_at(index + 2) == Some(quote);
            let multiline = triple || quote == '`';
            let escapes = quote != '`';
            let mut text = String::new();
            let open_len = if triple { 3 } else { 1 };
            for _ in 0..open_len {
                text.push(quote);
            }
            index += open_len;
            let mut escaped = false;
            let mut closed = false;
            while index < chars.len() {
                let current = chars[index].0;
                if escaped {
                    text.push(current);
                    index += 1;
                    escaped = false;
                    continue;
                }
                if current == '\\' && escapes {
                    text.push(current);
                    index += 1;
                    escaped = true;
                    continue;
                }
                if triple {
                    if current == quote
                        && char_at(index + 1) == Some(quote)
                        && char_at(index + 2) == Some(quote)
                    {
                        text.push(quote);
                        text.push(quote);
                        text.push(quote);
                        index += 3;
                        closed = true;
                        break;
                    }
                } else if current == quote {
                    text.push(current);
                    index += 1;
                    closed = true;
                    break;
                }
                if !multiline && current == '\n' {
                    break;
                }
                text.push(current);
                index += 1;
            }
            push(&mut out, &text, colored(base_style, SYNTAX_STRING_COLOR));
            if !closed && multiline {
                state = SyntaxState::String {
                    quote,
                    triple,
                    multiline,
                    escapes,
                };
            }
            continue;
        }
        // Numbers.
        if ch.is_ascii_digit() {
            let mut text = String::new();
            while index < chars.len()
                && (chars[index].0.is_ascii_alphanumeric()
                    || chars[index].0 == '_'
                    || chars[index].0 == '.')
            {
                text.push(chars[index].0);
                index += 1;
            }
            push(&mut out, &text, colored(base_style, SYNTAX_NUMBER_COLOR));
            continue;
        }
        // Identifiers / keywords.
        if ch.is_alphabetic() || ch == '_' {
            let mut text = String::new();
            while index < chars.len()
                && (chars[index].0.is_alphanumeric() || chars[index].0 == '_')
            {
                text.push(chars[index].0);
                index += 1;
            }
            let style = if syntax_is_keyword(family, &text) {
                colored(base_style, SYNTAX_KEYWORD_COLOR)
            } else {
                base_style
            };
            push(&mut out, &text, style);
            continue;
        }
        push(&mut out, &ch.to_string(), base_style);
        index += 1;
    }
    out
}

/// Accepts only known language families and returns a normalized lowercase
/// language tag; unknown values fall back to plain text (`None`).
fn normalize_code_language(candidate: &str) -> Option<String> {
    let trimmed = candidate.trim();
    if trimmed.is_empty() || syntax_language_family(trimmed).is_none() {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

fn strip_prefix_ignore_case<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    if value.len() < prefix.len() || !value.is_char_boundary(prefix.len()) {
        return None;
    }
    if value[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&value[prefix.len()..])
    } else {
        None
    }
}

/// Extracts a language from class tokens such as `language-go`, `lang-go`,
/// `brush: go`, `brush:go`, `sourceCode go`, `highlight-source-go` and
/// (optionally) a bare `<pre class="go">` token.
fn language_from_class_tokens(class: &str, allow_plain: bool) -> Option<String> {
    let tokens: Vec<&str> = class.split_whitespace().collect();
    for (index, token) in tokens.iter().enumerate() {
        if let Some(rest) = strip_prefix_ignore_case(token, "language-")
            .or_else(|| strip_prefix_ignore_case(token, "lang-"))
        {
            if let Some(language) = normalize_code_language(rest) {
                return Some(language);
            }
            continue;
        }
        if token.eq_ignore_ascii_case("brush:") {
            if let Some(next) = tokens.get(index + 1) {
                if let Some(language) = normalize_code_language(next) {
                    return Some(language);
                }
            }
            continue;
        }
        if let Some(rest) = strip_prefix_ignore_case(token, "brush:") {
            if let Some(language) = normalize_code_language(rest) {
                return Some(language);
            }
            continue;
        }
        if token.eq_ignore_ascii_case("sourcecode") {
            if let Some(next) = tokens.get(index + 1) {
                if let Some(language) = normalize_code_language(next) {
                    return Some(language);
                }
            }
            continue;
        }
        if let Some(rest) = strip_prefix_ignore_case(token, "highlight-source-") {
            if let Some(language) = normalize_code_language(rest) {
                return Some(language);
            }
            continue;
        }
        if allow_plain {
            if let Some(language) = normalize_code_language(token) {
                return Some(language);
            }
        }
    }
    None
}

fn language_from_attrs(
    arena: &DomArena,
    target: usize,
    allow_plain_class: bool,
) -> Option<String> {
    for attr in ["data-lang", "data-language", "lang"] {
        if let Some(value) = attr_value(arena, target, attr) {
            if let Some(language) = normalize_code_language(&value) {
                return Some(language);
            }
        }
    }
    if let Some(class) = attr_value(arena, target, "class") {
        if let Some(language) = language_from_class_tokens(&class, allow_plain_class) {
            return Some(language);
        }
    }
    None
}

fn detect_code_language(arena: &DomArena, node: usize) -> Option<String> {
    if let Some(language) = language_from_attrs(arena, node, true) {
        return Some(language);
    }
    // Search `<pre>` descendants (e.g. `<pre><code class="language-go">`).
    let mut stack = arena.nodes[node].children.clone();
    stack.reverse();
    while let Some(current) = stack.pop() {
        if let NodeData::Element { name, .. } = &arena.nodes[current].data {
            let tag = local_tag(name);
            let allow_plain = tag == "pre" || tag == "code";
            if let Some(language) = language_from_attrs(arena, current, allow_plain) {
                return Some(language);
            }
        }
        let mut children = arena.nodes[current].children.clone();
        children.reverse();
        stack.extend(children);
    }
    // Wrapper elements such as `<div class="highlight-source-go"><pre>...`.
    let mut cursor = arena.nodes[node].parent;
    while let Some(current) = cursor {
        if let NodeData::Element { name, .. } = &arena.nodes[current].data {
            let tag = local_tag(name);
            if tag == "body" || tag == "html" {
                break;
            }
            if let Some(language) = language_from_attrs(arena, current, false) {
                return Some(language);
            }
        }
        cursor = arena.nodes[current].parent;
    }
    None
}

fn normalize_text(text: &str, preserve: bool) -> String {
    if preserve {
        normalize_pre_text(text)
    } else {
        text.to_string()
    }
}

fn normalize_pre_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\t' => out.push_str("    "),
            other => out.push(other),
        }
    }
    out
}

fn normalize_code_spans(raw: Vec<RawSpan>) -> Vec<RawSpan> {
    let mut spans: Vec<RawSpan> = Vec::new();
    for piece in raw {
        if piece.text.is_empty() {
            continue;
        }
        if let Some(last) = spans.last_mut() {
            if last.style == piece.style {
                last.text.push_str(&piece.text);
                continue;
            }
        }
        spans.push(piece);
    }

    // Strip leading newlines from the first spans.
    while let Some(first) = spans.first_mut() {
        let trimmed = first.text.trim_start_matches('\n');
        if trimmed.is_empty() {
            spans.remove(0);
        } else {
            if trimmed.len() != first.text.len() {
                first.text = trimmed.to_string();
            }
            break;
        }
    }
    // Strip trailing newlines from the last spans.
    while let Some(last) = spans.last_mut() {
        let trimmed = last.text.trim_end_matches('\n');
        if trimmed.is_empty() {
            spans.pop();
        } else {
            if trimmed.len() != last.text.len() {
                last.text = trimmed.to_string();
            }
            break;
        }
    }
    spans.retain(|span| !span.text.is_empty());
    spans
}

fn collect_css_text(arena: &DomArena, node: usize, out: &mut String) {
    if let NodeData::Element { name, .. } = &arena.nodes[node].data {
        if local_tag(name) == "style" {
            collect_raw_text(arena, node, out);
            out.push('\n');
            return;
        }
    }
    for &child in &arena.nodes[node].children {
        collect_css_text(arena, child, out);
    }
}

fn normalize_raw_spans(raw: &[RawSpan], block_indent: bool, preserve: bool) -> Vec<RawSpan> {
    if preserve {
        return normalize_preserved_spans(raw, block_indent);
    }
    let mut out: Vec<RawSpan> = Vec::new();
    for piece in raw {
        let collapsed = collapse_inline_whitespace(&piece.text);
        if collapsed.is_empty() || collapsed.chars().all(|ch| ch == ' ' || ch == '\n') {
            continue;
        }
        let mut style = piece.style;
        style.first_line_indent |= block_indent;
        let mut text = collapsed;
        let previous_ends_space = out
            .last()
            .and_then(|span| span.text.chars().last())
            .map(|ch| ch == ' ' || ch == '\n')
            .unwrap_or(true);
        if previous_ends_space {
            text = text.trim_start_matches(' ').to_string();
        }
        if text.is_empty() {
            continue;
        }
        if let Some(last) = out.last_mut() {
            if last.style == style {
                last.text.push_str(&text);
                continue;
            }
        }
        out.push(RawSpan { text, style });
    }
    if let Some(first) = out.first_mut() {
        first.text = first
            .text
            .trim_start_matches(|ch| ch == ' ' || ch == '\n')
            .to_string();
    }
    if let Some(last) = out.last_mut() {
        last.text = last
            .text
            .trim_end_matches(|ch| ch == ' ' || ch == '\n')
            .to_string();
    }
    out.retain(|span| !span.text.is_empty());
    out
}

fn normalize_preserved_spans(raw: &[RawSpan], block_indent: bool) -> Vec<RawSpan> {
    let mut out: Vec<RawSpan> = Vec::new();
    for piece in raw {
        if piece.text.is_empty() {
            continue;
        }
        let mut style = piece.style;
        style.first_line_indent |= block_indent;
        if let Some(last) = out.last_mut() {
            if last.style == style {
                last.text.push_str(&piece.text);
                continue;
            }
        }
        out.push(RawSpan {
            text: piece.text.clone(),
            style,
        });
    }
    // Trim outer blank lines but keep indentation and interior blanks.
    while let Some(first) = out.first_mut() {
        let trimmed = first.text.trim_start_matches('\n');
        if trimmed.is_empty() {
            out.remove(0);
        } else {
            if trimmed.len() != first.text.len() {
                first.text = trimmed.to_string();
            }
            break;
        }
    }
    while let Some(last) = out.last_mut() {
        let trimmed = last.text.trim_end_matches('\n');
        if trimmed.is_empty() {
            out.pop();
        } else {
            if trimmed.len() != last.text.len() {
                last.text = trimmed.to_string();
            }
            break;
        }
    }
    out.retain(|span| !span.text.is_empty());
    out
}

fn collapse_inline_whitespace(input: &str) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for ch in input.chars() {
        if ch == '\r' {
            continue;
        }
        if ch == '\u{000B}' {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push('\n');
        } else if ch == '\n' || ch.is_whitespace() {
            pending_space = true;
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
    }
    if pending_space {
        out.push(' ');
    }
    out
}

fn collect_raw_text(arena: &DomArena, node: usize, out: &mut String) {
    match &arena.nodes[node].data {
        NodeData::Text(text) => out.push_str(text),
        NodeData::Element { name, .. } => {
            let tag = local_tag(name);
            if tag == "br" {
                out.push('\n');
                return;
            }
            for &child in &arena.nodes[node].children {
                collect_raw_text(arena, child, out);
            }
        }
        _ => {}
    }
}

fn attr_value(arena: &DomArena, node: usize, attr: &str) -> Option<String> {
    let NodeData::Element { attrs, .. } = &arena.nodes[node].data else {
        return None;
    };
    attrs
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(attr))
        .map(|(_, value)| value.clone())
}

fn local_tag(name: &QualName) -> String {
    name.local.as_ref().to_ascii_lowercase()
}

fn is_skip_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script"
            | "style"
            | "head"
            | "title"
            | "meta"
            | "link"
            | "base"
            | "noscript"
            | "svg"
            | "iframe"
            | "canvas"
            | "template"
    )
}

fn heading_level(tag: &str) -> Option<u8> {
    match tag {
        "h1" => Some(1),
        "h2" => Some(2),
        "h3" => Some(3),
        "h4" => Some(4),
        "h5" => Some(5),
        "h6" => Some(6),
        _ => None,
    }
}

fn is_block_container(tag: &str) -> bool {
    matches!(
        tag,
        "html"
            | "body"
            | "div"
            | "section"
            | "article"
            | "main"
            | "header"
            | "footer"
            | "aside"
            | "nav"
            | "figure"
            | "figcaption"
            | "dl"
            | "dt"
            | "dd"
            | "table"
            | "thead"
            | "tbody"
            | "tfoot"
            | "tr"
            | "td"
            | "th"
            | "center"
            | "details"
            | "summary"
    )
}

fn is_block_element(tag: &str) -> bool {
    heading_level(tag).is_some()
        || matches!(
            tag,
            "p" | "blockquote" | "pre" | "img" | "hr" | "ul" | "ol" | "li"
        )
        || is_block_container(tag)
}

struct DomArena {
    nodes: Vec<DomNode>,
    document: usize,
}

struct DomNode {
    parent: Option<usize>,
    children: Vec<usize>,
    data: NodeData,
}

enum NodeData {
    Document,
    Doctype,
    Text(String),
    Comment,
    Pi,
    Element {
        name: QualName,
        attrs: Vec<(String, String)>,
    },
}

impl DomArena {
    fn new() -> Self {
        Self {
            nodes: vec![DomNode {
                parent: None,
                children: Vec::new(),
                data: NodeData::Document,
            }],
            document: 0,
        }
    }

    fn alloc(&mut self, data: NodeData) -> usize {
        let id = self.nodes.len();
        self.nodes.push(DomNode {
            parent: None,
            children: Vec::new(),
            data,
        });
        id
    }

    fn detach(&mut self, node: usize) {
        if let Some(parent) = self.nodes[node].parent.take() {
            if let Some(index) = self.nodes[parent].children.iter().position(|&c| c == node) {
                self.nodes[parent].children.remove(index);
            }
        }
    }

    fn append_node(&mut self, parent: usize, child: usize) {
        self.detach(child);
        self.nodes[child].parent = Some(parent);
        self.nodes[parent].children.push(child);
    }

    fn append_text(&mut self, parent: usize, text: &str) {
        if let Some(&last) = self.nodes[parent].children.last() {
            if let NodeData::Text(existing) = &mut self.nodes[last].data {
                existing.push_str(text);
                return;
            }
        }
        let node = self.alloc(NodeData::Text(text.to_string()));
        self.nodes[node].parent = Some(parent);
        self.nodes[parent].children.push(node);
    }
}

impl TreeSink for DomArena {
    type Handle = usize;
    type Output = DomArena;

    fn finish(self) -> Self::Output {
        self
    }

    fn parse_error(&mut self, _msg: Cow<'static, str>) {}

    fn get_document(&mut self) -> Self::Handle {
        self.document
    }

    fn elem_name<'a>(&'a self, target: &'a Self::Handle) -> ExpandedName<'a> {
        match &self.nodes[*target].data {
            NodeData::Element { name, .. } => ExpandedName {
                ns: &name.ns,
                local: &name.local,
            },
            _ => panic!("elem_name called on non-element"),
        }
    }

    fn create_element(
        &mut self,
        name: QualName,
        attrs: Vec<Attribute>,
        _flags: ElementFlags,
    ) -> Self::Handle {
        let attrs = attrs
            .into_iter()
            .map(|attr| (attr.name.local.to_string(), attr.value.to_string()))
            .collect();
        self.alloc(NodeData::Element { name, attrs })
    }

    fn create_comment(&mut self, _text: StrTendril) -> Self::Handle {
        self.alloc(NodeData::Comment)
    }

    fn create_pi(&mut self, _target: StrTendril, _data: StrTendril) -> Self::Handle {
        self.alloc(NodeData::Pi)
    }

    fn append(&mut self, parent: &Self::Handle, child: NodeOrText<Self::Handle>) {
        match child {
            NodeOrText::AppendNode(node) => self.append_node(*parent, node),
            NodeOrText::AppendText(text) => self.append_text(*parent, &text),
        }
    }

    fn append_based_on_parent_node(
        &mut self,
        element: &Self::Handle,
        prev_element: &Self::Handle,
        child: NodeOrText<Self::Handle>,
    ) {
        if self.nodes[*element].parent.is_some() {
            self.append(element, child);
        } else {
            self.append(prev_element, child);
        }
    }

    fn append_doctype_to_document(
        &mut self,
        _name: StrTendril,
        _public_id: StrTendril,
        _system_id: StrTendril,
    ) {
        let node = self.alloc(NodeData::Doctype);
        self.nodes[node].parent = Some(self.document);
        self.nodes[self.document].children.push(node);
    }

    fn mark_script_already_started(&mut self, _node: &Self::Handle) {}

    fn pop(&mut self, _node: &Self::Handle) {}

    fn get_template_contents(&mut self, target: &Self::Handle) -> Self::Handle {
        *target
    }

    fn same_node(&self, x: &Self::Handle, y: &Self::Handle) -> bool {
        x == y
    }

    fn set_quirks_mode(&mut self, _mode: QuirksMode) {}

    fn append_before_sibling(&mut self, sibling: &Self::Handle, new_node: NodeOrText<Self::Handle>) {
        let Some(parent) = self.nodes[*sibling].parent else {
            return;
        };
        let sibling_index = self.nodes[parent]
            .children
            .iter()
            .position(|&child| child == *sibling)
            .unwrap_or(self.nodes[parent].children.len());
        match new_node {
            NodeOrText::AppendNode(node) => {
                self.detach(node);
                self.nodes[node].parent = Some(parent);
                self.nodes[parent].children.insert(sibling_index, node);
            }
            NodeOrText::AppendText(text) => {
                if sibling_index > 0 {
                    let previous = self.nodes[parent].children[sibling_index - 1];
                    if let NodeData::Text(existing) = &mut self.nodes[previous].data {
                        existing.push_str(&text);
                        return;
                    }
                }
                let node = self.alloc(NodeData::Text(text.to_string()));
                self.nodes[node].parent = Some(parent);
                self.nodes[parent].children.insert(sibling_index, node);
            }
        }
    }

    fn add_attrs_if_missing(&mut self, target: &Self::Handle, attrs: Vec<Attribute>) {
        if let NodeData::Element { attrs: existing, .. } = &mut self.nodes[*target].data {
            for attr in attrs {
                let name = attr.name.local.to_string();
                if !existing
                    .iter()
                    .any(|(existing_name, _)| existing_name == &name)
                {
                    existing.push((name, attr.value.to_string()));
                }
            }
        }
    }

    fn associate_with_form(
        &mut self,
        _target: &Self::Handle,
        _form: &Self::Handle,
        _nodes: (&Self::Handle, Option<&Self::Handle>),
    ) {
    }

    fn remove_from_parent(&mut self, target: &Self::Handle) {
        self.detach(*target);
    }

    fn reparent_children(&mut self, node: &Self::Handle, new_parent: &Self::Handle) {
        if node == new_parent {
            return;
        }
        let children = std::mem::take(&mut self.nodes[*node].children);
        for child in children {
            self.nodes[child].parent = Some(*new_parent);
            self.nodes[*new_parent].children.push(child);
        }
    }

    fn is_mathml_annotation_xml_integration_point(&self, _handle: &Self::Handle) -> bool {
        false
    }

    fn set_current_line(&mut self, _line_number: u64) {}

    fn complete_script(&mut self, _node: &Self::Handle) -> NextParserState {
        NextParserState::Continue
    }
}

/// Convenience helper sanitizing one XHTML chapter starting at offset zero.
pub fn sanitize_xhtml(xhtml: &str) -> Vec<SemanticBlock> {
    Sanitizer::new().sanitize(xhtml)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pre_preserves_tabs_blank_lines_and_syntax_colors() {
        let xhtml = "<html><body><style>.kw { font-weight: 700; }</style>\
<p>run <code>foo</code> now</p>\
<pre><code class=\"language-rust\">fn main() {\n\t<span class=\"kw\" style=\"color:#0000ff\">let</span> x = 1;\n\n    y();\n}</code></pre>\
<ol><li>first</li><li>second</li></ol></body></html>";
        let blocks = sanitize_xhtml(xhtml);

        let paragraph = blocks
            .iter()
            .find_map(|block| match block {
                SemanticBlock::Paragraph { spans, .. } => Some(spans),
                _ => None,
            })
            .expect("paragraph must exist");
        let inline = paragraph
            .iter()
            .find(|span| span.text == "foo")
            .expect("inline code span must exist");
        assert!(inline.style.inline_code);
        assert!(inline.style.code);

        let (text, spans, language, style) = blocks
            .iter()
            .find_map(|block| match block {
                SemanticBlock::CodeBlock {
                    text,
                    spans,
                    language,
                    style,
                    ..
                } => Some((text.as_str(), spans, language.clone(), *style)),
                _ => None,
            })
            .expect("code block must exist");
        assert_eq!(language.as_deref(), Some("rust"));
        assert!(style.preserve_whitespace);
        assert!(style.background_color.is_some());
        assert!(text.contains("    let x = 1;"), "tab must expand to 4 spaces: {text:?}");
        assert!(text.contains("\n\n"), "blank code line must be kept: {text:?}");
        let keyword = spans
            .iter()
            .find(|span| span.text.contains("let"))
            .expect("keyword span must exist");
        assert!(keyword.style.bold);
        assert_eq!(keyword.style.text_color, Some(StyleColor::rgba(0, 0, 255, 255)));

        let list_items: Vec<BlockKind> = blocks
            .iter()
            .filter_map(|block| block.block_kind())
            .filter(|kind| matches!(kind, BlockKind::ListItem { .. }))
            .collect();
        assert_eq!(list_items.len(), 2);
        assert_eq!(
            list_items[0],
            BlockKind::ListItem {
                ordered: true,
                index: 1
            }
        );
        assert_eq!(
            list_items[1],
            BlockKind::ListItem {
                ordered: true,
                index: 2
            }
        );
    }

    #[test]
    fn syntax_highlights_uncolored_code_block() {
        let xhtml = r#"<html><body><pre><code class="language-go">package main

func main() {
    fmt.Println("hi") // note
}
</code></pre></body></html>"#;
        let blocks = sanitize_xhtml(xhtml);
        let (text, spans) = blocks
            .iter()
            .find_map(|block| match block {
                SemanticBlock::CodeBlock {
                    text, spans, language, ..
                } => {
                    assert_eq!(language.as_deref(), Some("go"));
                    Some((text.as_str(), spans))
                }
                _ => None,
            })
            .expect("code block");

        // Concatenated spans must equal the original code text.
        let joined: String = spans.iter().map(|span| span.text.as_str()).collect();
        assert_eq!(joined, text);

        let mut colors: Vec<StyleColor> = spans
            .iter()
            .filter_map(|span| span.style.text_color)
            .collect();
        colors.sort_by_key(|color| color.0);
        colors.dedup();
        assert!(colors.len() >= 3, "expected keyword/string/comment colors: {colors:?}");
        let func_span = spans
            .iter()
            .find(|span| span.text.contains("func"))
            .expect("func keyword span");
        assert!(func_span.style.text_color.is_some());
        let comment_span = spans
            .iter()
            .find(|span| span.text.contains("// note"))
            .expect("comment span");
        assert_eq!(comment_span.style.text_color, Some(SYNTAX_COMMENT_COLOR));
        let string_span = spans
            .iter()
            .find(|span| span.text.contains("\"hi\""))
            .expect("string span");
        assert_eq!(string_span.style.text_color, Some(SYNTAX_STRING_COLOR));
    }

    #[test]
    fn html_colors_are_not_overwritten_by_syntax_highlight() {
        let xhtml = r#"<html><body><pre><code class="language-go"><span style="color:#ff0000">func</span> main() {}
</code></pre></body></html>"#;
        let blocks = sanitize_xhtml(xhtml);
        let spans = blocks
            .iter()
            .find_map(|block| match block {
                SemanticBlock::CodeBlock { spans, .. } => Some(spans),
                _ => None,
            })
            .unwrap();
        let colored = spans
            .iter()
            .find(|span| span.text.contains("func"))
            .unwrap();
        assert_eq!(colored.style.text_color, Some(StyleColor::rgba(255, 0, 0, 255)));
        let rest: String = spans
            .iter()
            .filter(|span| !span.text.contains("func"))
            .map(|span| span.text.as_str())
            .collect();
        assert!(spans
            .iter()
            .filter(|span| span.text.contains("main"))
            .all(|span| span.style.text_color.is_none()));
        assert!(rest.contains("main()"));
    }

    fn code_block_of(xhtml: &str) -> (String, Vec<TextSpan>, Option<String>) {
        let blocks = sanitize_xhtml(xhtml);
        blocks
            .into_iter()
            .find_map(|block| match block {
                SemanticBlock::CodeBlock {
                    text,
                    spans,
                    language,
                    ..
                } => Some((text, spans, language)),
                _ => None,
            })
            .expect("code block must exist")
    }

    #[test]
    fn syntax_highlight_tracks_block_comments_across_lines() {
        let xhtml = r#"<html><body><pre><code class="language-rust">/* first line
   still comment // not line comment
   fn not_keyword() {}
*/ let x = 1; // real
</code></pre></body></html>"#;
        let (text, spans, language) = code_block_of(xhtml);
        assert_eq!(language.as_deref(), Some("rust"));
        let joined: String = spans.iter().map(|span| span.text.as_str()).collect();
        assert_eq!(joined, text);

        let comment = spans
            .iter()
            .find(|span| span.text.contains("still comment"))
            .expect("multiline comment span");
        assert_eq!(comment.style.text_color, Some(SYNTAX_COMMENT_COLOR));
        assert!(comment.text.contains("/* first line"));
        assert!(comment.text.contains("fn not_keyword"));
        assert!(comment.text.contains("*/"));
        assert!(!comment.text.contains("let x"));

        let keyword = spans
            .iter()
            .find(|span| span.text.trim_start().starts_with("let"))
            .expect("let keyword span");
        assert_eq!(keyword.style.text_color, Some(SYNTAX_KEYWORD_COLOR));

        let trailing = spans
            .iter()
            .find(|span| span.text.contains("// real"))
            .expect("trailing line comment");
        assert_eq!(trailing.style.text_color, Some(SYNTAX_COMMENT_COLOR));
    }

    #[test]
    fn syntax_highlight_keeps_multiline_strings_colored() {
        let python = r#"<html><body><pre><code class="language-python">s = """hello
def not_a_keyword  # not a comment
return still inside
"""
x = 1  # real comment
</code></pre></body></html>"#;
        let (text, spans, language) = code_block_of(python);
        assert_eq!(language.as_deref(), Some("python"));
        let joined: String = spans.iter().map(|span| span.text.as_str()).collect();
        assert_eq!(joined, text);

        let string_span = spans
            .iter()
            .find(|span| span.text.contains("def not_a_keyword"))
            .expect("triple-quoted string span");
        assert_eq!(string_span.style.text_color, Some(SYNTAX_STRING_COLOR));
        assert!(string_span.text.contains('\n'));
        assert!(string_span.text.contains("# not a comment"));
        assert!(string_span.text.contains("return still inside"));

        let comment_span = spans
            .iter()
            .find(|span| span.text.contains("# real comment"))
            .expect("real comment span");
        assert_eq!(comment_span.style.text_color, Some(SYNTAX_COMMENT_COLOR));

        let backtick = r#"<html><body><pre><code class="language-go">s := `line one
func not_keyword() {} // not a comment
line three`
func main() {}
</code></pre></body></html>"#;
        let (text, spans, language) = code_block_of(backtick);
        assert_eq!(language.as_deref(), Some("go"));
        let joined: String = spans.iter().map(|span| span.text.as_str()).collect();
        assert_eq!(joined, text);
        let raw_string = spans
            .iter()
            .find(|span| span.text.contains("func not_keyword"))
            .expect("multiline backtick string span");
        assert_eq!(raw_string.style.text_color, Some(SYNTAX_STRING_COLOR));
        assert!(raw_string.text.contains("// not a comment"));
        assert!(raw_string.text.contains('\n'));
        let real_func = spans
            .iter()
            .find(|span| span.text == "func")
            .expect("real func keyword");
        assert_eq!(real_func.style.text_color, Some(SYNTAX_KEYWORD_COLOR));
    }

    #[test]
    fn syntax_highlight_ignores_comment_markers_inside_strings() {
        let xhtml = r#"<html><body><pre><code class="language-python">s = "http://example.com/#def return"
# real comment
x = 2
</code></pre></body></html>"#;
        let (text, spans, language) = code_block_of(xhtml);
        assert_eq!(language.as_deref(), Some("python"));
        let joined: String = spans.iter().map(|span| span.text.as_str()).collect();
        assert_eq!(joined, text);
        let string_span = spans
            .iter()
            .find(|span| span.text.contains("http://example.com"))
            .expect("string span");
        assert_eq!(string_span.style.text_color, Some(SYNTAX_STRING_COLOR));
        assert!(string_span.text.contains("#def return"));
        assert!(!spans
            .iter()
            .any(|span| span.text.contains("def") && span.text != string_span.text));
        let comment_span = spans
            .iter()
            .find(|span| span.text.contains("# real comment"))
            .expect("real comment span");
        assert_eq!(comment_span.style.text_color, Some(SYNTAX_COMMENT_COLOR));
        assert!(!comment_span.text.contains("http://"));
    }

    #[test]
    fn detects_common_code_language_markup_variants() {
        let known_cases = [
            r#"<html><body><pre class="sourceCode go"><code>func main() {}</code></pre></body></html>"#,
            r#"<html><body><pre><code class="brush: go">func main() {}</code></pre></body></html>"#,
            r#"<html><body><pre><code class="brush:go">func main() {}</code></pre></body></html>"#,
            r#"<html><body><div class="highlight highlight-source-go"><pre>func main() {}</pre></div></body></html>"#,
            r#"<html><body><pre class="go">func main() {}</pre></body></html>"#,
        ];
        for xhtml in known_cases {
            let (text, spans, language) = code_block_of(xhtml);
            assert_eq!(language.as_deref(), Some("go"), "fixture: {xhtml}");
            assert_eq!(text, "func main() {}");
            let joined: String = spans.iter().map(|span| span.text.as_str()).collect();
            assert_eq!(joined, text);
            let keyword = spans
                .iter()
                .find(|span| span.text == "func")
                .expect("func keyword span");
            assert_eq!(
                keyword.style.text_color,
                Some(SYNTAX_KEYWORD_COLOR),
                "fixture: {xhtml}"
            );
        }

        let unknown = r#"<html><body><pre><code class="language-unknown">func main() {}</code></pre></body></html>"#;
        let (text, spans, language) = code_block_of(unknown);
        assert_eq!(language, None);
        assert_eq!(text, "func main() {}");
        assert!(spans.iter().all(|span| span.style.text_color.is_none()));
        let joined: String = spans.iter().map(|span| span.text.as_str()).collect();
        assert_eq!(joined, text);
    }

    #[test]
    fn tables_emit_structured_rows_with_header_flag() {
        let xhtml = r#"<html><body><table>
<thead><tr><th>名称</th><th>说明</th></tr></thead>
<tbody><tr><td>--port</td><td>端口</td></tr></tbody>
</table></body></html>"#;
        let blocks = sanitize_xhtml(xhtml);
        let rows: Vec<&SemanticBlock> = blocks
            .iter()
            .filter(|block| matches!(block, SemanticBlock::TableRow { .. }))
            .collect();
        assert_eq!(rows.len(), 2, "one block per table row");
        let (header_cells, header) = match rows[0] {
            SemanticBlock::TableRow { cells, header, .. } => (cells, *header),
            _ => unreachable!(),
        };
        assert!(header);
        assert_eq!(header_cells.len(), 2);
        assert_eq!(header_cells[0][0].text, "名称");
        assert!(header_cells[0][0].style.bold);
        let (body_cells, body_header) = match rows[1] {
            SemanticBlock::TableRow { cells, header, .. } => (cells, *header),
            _ => unreachable!(),
        };
        assert!(!body_header);
        assert_eq!(body_cells.len(), 2);
        assert_eq!(body_cells[0][0].text, "--port");
        assert_eq!(body_cells[1][0].text, "端口");

        // char_offsets run continuously across cells and rows.
        let first_end = header_cells
            .iter()
            .flat_map(|cell| cell.iter())
            .map(|span| span.char_offset + span.text.chars().count() as u64)
            .max()
            .unwrap();
        assert_eq!(body_cells[0][0].char_offset, first_end + 1);
        assert_eq!(
            body_cells[1][0].char_offset,
            body_cells[0][0].char_offset + body_cells[0][0].text.chars().count() as u64
        );
        // Rows are no longer flattened into paragraph text.
        assert!(blocks.iter().all(|block| !matches!(
            block,
            SemanticBlock::Paragraph { spans, .. }
                if spans.iter().any(|span| span.text.contains("名称"))
        )));
    }

    #[test]
    fn definition_lists_and_scripts_emit_styled_blocks() {
        let xhtml = r#"<html><body><dl>
<dt>术语</dt><dd>定义内容</dd>
<dt>Term</dt><dd>Body text</dd>
</dl><p>E = mc<sup>2</sup> H<sub>2</sub>O<sup><b>3</b></sup></p></body></html>"#;
        let blocks = sanitize_xhtml(xhtml);
        assert_eq!(blocks.len(), 5, "two dt/dd pairs plus one paragraph");
        let expected = [
            ("术语", true, 0u16),
            ("定义内容", false, 20),
            ("Term", true, 0),
            ("Body text", false, 20),
        ];
        let mut last_end = 0u64;
        for (index, (text, bold, indent)) in expected.iter().enumerate() {
            let SemanticBlock::Paragraph {
                spans, char_offset, ..
            } = &blocks[index]
            else {
                panic!("block {index} is not a paragraph");
            };
            let joined: String = spans.iter().map(|span| span.text.as_str()).collect();
            assert_eq!(joined, *text);
            assert!(
                spans.iter().all(|span| span.style.bold == *bold),
                "dt is bold, dd is regular"
            );
            assert!(
                spans
                    .iter()
                    .all(|span| span.style.left_indent_em_x10 == *indent),
                "dd is indented, dt is not"
            );
            assert!(
                *char_offset >= last_end,
                "definition blocks keep document order"
            );
            last_end = spans
                .iter()
                .map(|span| span.char_offset + span.text.chars().count() as u64)
                .max()
                .unwrap();
        }

        let SemanticBlock::Paragraph { spans, .. } = &blocks[4] else {
            panic!("script paragraph missing");
        };
        let joined: String = spans.iter().map(|span| span.text.as_str()).collect();
        assert_eq!(joined, "E = mc2 H2O3");
        let sup = spans
            .iter()
            .find(|span| span.text == "2" && span.style.superscript)
            .expect("superscript span");
        assert!(!sup.style.subscript);
        let sub = spans
            .iter()
            .find(|span| span.text == "2" && span.style.subscript)
            .expect("subscript span");
        assert!(!sub.style.superscript);
        let nested = spans
            .iter()
            .find(|span| span.text == "3")
            .expect("nested superscript span");
        assert!(nested.style.superscript && nested.style.bold);
        assert!(spans
            .iter()
            .filter(|span| !span.style.superscript && !span.style.subscript)
            .all(|span| !span.text.contains('2') && !span.text.contains('3')));
    }
}
