//! XHTML semantic sanitizer for EPUB chapters.
//!
//! The sanitizer parses chapter XHTML with `html5ever`, parses inline and
//! embedded CSS declarations with `lightningcss`, removes all hard-coded
//! colours/backgrounds, and emits a small semantic block tree.

use std::borrow::Cow;
use html5ever::interface::{
    Attribute, ElementFlags, ExpandedName, NextParserState, NodeOrText, QualName, QuirksMode,
    TreeSink,
};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::{parse_document, ParseOpts};
use lightningcss::declaration::DeclarationBlock;
use lightningcss::printer::PrinterOptions;
use lightningcss::properties::font::{
    AbsoluteFontWeight, FontFamily, FontStyle, FontWeight, GenericFontFamily,
};
use lightningcss::properties::Property;
use lightningcss::rules::CssRule;
use lightningcss::stylesheet::{ParserOptions, StyleSheet};
use lightningcss::traits::{ToCss, Zero};

/// Character formatting retained after sanitizing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextStyle {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub first_line_indent: bool,
}

/// One styled run of text with a global character offset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextSpan {
    pub text: String,
    pub style: TextStyle,
    pub char_offset: u64,
}

/// Clean semantic block emitted by the sanitizer.
#[derive(Debug, Clone, PartialEq, Eq)]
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
        char_offset: u64,
        char_len: u64,
    },
    CodeBlock {
        text: String,
        char_offset: u64,
        char_len: u64,
    },
    Image {
        src: String,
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
            | SemanticBlock::Image { char_offset, .. }
            | SemanticBlock::Divider { char_offset, .. } => *char_offset,
        }
    }

    pub fn char_len(&self) -> u64 {
        match self {
            SemanticBlock::Heading { char_len, .. }
            | SemanticBlock::Paragraph { char_len, .. }
            | SemanticBlock::Blockquote { char_len, .. }
            | SemanticBlock::CodeBlock { char_len, .. }
            | SemanticBlock::Image { char_len, .. }
            | SemanticBlock::Divider { char_len, .. } => *char_len,
        }
    }

    pub fn spans(&self) -> &[TextSpan] {
        match self {
            SemanticBlock::Heading { spans, .. }
            | SemanticBlock::Paragraph { spans, .. }
            | SemanticBlock::Blockquote { spans, .. } => spans,
            _ => &[],
        }
    }
}

/// Stateful sanitizer that assigns continuous, strictly increasing global
/// character offsets across all chapters of a book.
#[derive(Debug, Clone, Default)]
pub struct Sanitizer {
    next_char_offset: u64,
}

impl Sanitizer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current_offset(&self) -> u64 {
        self.next_char_offset
    }

    pub fn sanitize(&mut self, xhtml: &str) -> Vec<SemanticBlock> {
        let arena = parse_document(DomArena::new(), ParseOpts::default()).one(xhtml);
        let mut css = String::new();
        collect_css_text(&arena, arena.document, &mut css);
        let rules = parse_stylesheet_rules(&css);

        let mut blocks = Vec::new();
        let root_style = TextStyle::default();
        self.process_container(&arena, &rules, arena.document, root_style, &mut blocks);
        blocks
    }

    /// Append a plain paragraph block (used by the TXT loader).
    pub fn push_paragraph(&mut self, text: &str) -> Option<SemanticBlock> {
        let raw = vec![RawSpan {
            text: text.to_string(),
            style: TextStyle::default(),
        }];
        self.emit_inline_block(InlineBlockKind::Paragraph, raw, TextStyle::default())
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
        )
    }

    fn process_container(
        &mut self,
        arena: &DomArena,
        rules: &[CssStyleRule],
        node: usize,
        parent_style: TextStyle,
        out: &mut Vec<SemanticBlock>,
    ) {
        let mut pending: Vec<InlineItem> = Vec::new();
        let children = arena.nodes[node].children.clone();
        for child in children {
            match &arena.nodes[child].data {
                NodeData::Text(text) => {
                    pending.push(InlineItem::Span(RawSpan {
                        text: text.clone(),
                        style: parent_style,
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
                            parent_style,
                            out,
                        );
                        self.process_block(arena, rules, child, &tag, parent_style, out);
                    } else {
                        collect_inline_items(arena, rules, child, parent_style, &mut pending);
                    }
                }
                _ => {}
            }
        }
        self.flush_inline_items(
            &mut pending,
            InlineBlockKind::Paragraph,
            parent_style,
            out,
        );
    }

    fn process_block(
        &mut self,
        arena: &DomArena,
        rules: &[CssStyleRule],
        node: usize,
        tag: &str,
        parent_style: TextStyle,
        out: &mut Vec<SemanticBlock>,
    ) {
        if tag == "img" {
            if let Some(src) = attr_value(arena, node, "src") {
                if !src.trim().is_empty() {
                    out.push(self.make_image(src));
                }
            }
            return;
        }
        if tag == "hr" {
            out.push(self.make_divider());
            return;
        }
        if tag == "pre" {
            let mut text = String::new();
            collect_raw_text(arena, node, &mut text);
            let trimmed = trim_code_newlines(&text);
            if let Some(block) = self.emit_code_block(trimmed) {
                out.push(block);
            }
            return;
        }

        let element_style = compute_element_style(arena, rules, node, parent_style);
        if let Some(level) = heading_level(tag) {
            let mut items = Vec::new();
            collect_children_inline(arena, rules, node, element_style, &mut items);
            self.flush_inline_items(
                &mut items,
                InlineBlockKind::Heading(level),
                element_style,
                out,
            );
            return;
        }

        if tag == "blockquote" {
            let mut items = Vec::new();
            collect_children_inline(arena, rules, node, element_style, &mut items);
            self.flush_inline_items(
                &mut items,
                InlineBlockKind::Blockquote,
                element_style,
                out,
            );
            return;
        }

        if is_block_container(tag) {
            self.process_container(arena, rules, node, element_style, out);
            return;
        }

        // Paragraph and any other blockleaf.
        let mut items = Vec::new();
        collect_children_inline(arena, rules, node, element_style, &mut items);
        self.flush_inline_items(
            &mut items,
            InlineBlockKind::Paragraph,
            element_style,
            out,
        );
    }

    fn flush_inline_items(
        &mut self,
        items: &mut Vec<InlineItem>,
        kind: InlineBlockKind,
        block_style: TextStyle,
        out: &mut Vec<SemanticBlock>,
    ) {
        let drained: Vec<InlineItem> = std::mem::take(items);
        let mut spans: Vec<RawSpan> = Vec::new();
        for item in drained {
            match item {
                InlineItem::Span(span) => spans.push(span),
                InlineItem::Image(src) => {
                    if let Some(block) = self.emit_inline_block(kind, std::mem::take(&mut spans), block_style) {
                        out.push(block);
                    }
                    if !src.trim().is_empty() {
                        out.push(self.make_image(src));
                    }
                }
                InlineItem::Divider => {
                    if let Some(block) = self.emit_inline_block(kind, std::mem::take(&mut spans), block_style) {
                        out.push(block);
                    }
                    out.push(self.make_divider());
                }
            }
        }
        if let Some(block) = self.emit_inline_block(kind, spans, block_style) {
            out.push(block);
        }
    }

    fn emit_inline_block(
        &mut self,
        kind: InlineBlockKind,
        raw: Vec<RawSpan>,
        block_style: TextStyle,
    ) -> Option<SemanticBlock> {
        let spans = normalize_raw_spans(&raw, block_style.first_line_indent);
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
            InlineBlockKind::Blockquote => SemanticBlock::Blockquote {
                spans: out_spans,
                char_offset: start,
                char_len,
            },
        })
    }

    fn emit_code_block(&mut self, text: &str) -> Option<SemanticBlock> {
        if text.is_empty() {
            return None;
        }
        let start = self.next_char_offset;
        let char_len = text.chars().count() as u64;
        self.next_char_offset = start + char_len + 1;
        Some(SemanticBlock::CodeBlock {
            text: text.to_string(),
            char_offset: start,
            char_len,
        })
    }

    fn make_image(&mut self, src: String) -> SemanticBlock {
        let offset = self.next_char_offset;
        self.next_char_offset = offset + 1;
        SemanticBlock::Image {
            src,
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

#[derive(Debug, Clone, Copy)]
enum InlineBlockKind {
    Heading(u8),
    Paragraph,
    Blockquote,
}

#[derive(Debug, Clone)]
struct RawSpan {
    text: String,
    style: TextStyle,
}

#[derive(Debug, Clone)]
enum InlineItem {
    Span(RawSpan),
    Image(String),
    Divider,
}

#[derive(Debug, Clone)]
struct CssStyleRule {
    selector: SimpleSelector,
    patch: StylePatch,
}

#[derive(Debug, Clone, Default)]
struct SimpleSelector {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    universal: bool,
}

impl SimpleSelector {
    fn parse(raw: &str) -> Option<Self> {
        let last = raw
            .split(|c: char| c.is_whitespace() || c == '>' || c == '+' || c == '~')
            .filter(|part| !part.is_empty())
            .last()?;
        if last.contains(':') || last.contains('[') {
            return None;
        }
        let mut selector = SimpleSelector::default();
        let mut buffer = String::new();
        let mut kind: Option<char> = None;
        for ch in last.chars() {
            if ch == '.' || ch == '#' {
                flush_selector_part(&mut selector, kind, &mut buffer);
                kind = Some(ch);
            } else {
                buffer.push(ch);
            }
        }
        flush_selector_part(&mut selector, kind, &mut buffer);
        if selector.tag.is_none()
            && selector.id.is_none()
            && selector.classes.is_empty()
            && !selector.universal
        {
            return None;
        }
        Some(selector)
    }

    fn matches(&self, tag: &str, attrs: &[(String, String)]) -> bool {
        if let Some(expected_tag) = &self.tag {
            if !expected_tag.eq_ignore_ascii_case(tag) {
                return false;
            }
        }
        if let Some(expected_id) = &self.id {
            let actual_id = attrs
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("id"))
                .map(|(_, value)| value.as_str());
            if actual_id != Some(expected_id.as_str()) {
                return false;
            }
        }
        if !self.classes.is_empty() {
            let actual_classes = attrs
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("class"))
                .map(|(_, value)| value.as_str())
                .unwrap_or("");
            let classes: Vec<&str> = actual_classes.split_whitespace().collect();
            for expected in &self.classes {
                if !classes.iter().any(|class| *class == expected) {
                    return false;
                }
            }
        }
        true
    }
}

fn flush_selector_part(selector: &mut SimpleSelector, kind: Option<char>, buffer: &mut String) {
    if buffer.is_empty() {
        return;
    }
    match kind {
        Some('.') => selector.classes.push(std::mem::take(buffer)),
        Some('#') => selector.id = Some(std::mem::take(buffer)),
        _ => {
            if buffer == "*" {
                selector.universal = true;
            } else {
                selector.tag = Some(buffer.to_ascii_lowercase());
            }
            buffer.clear();
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct StylePatch {
    bold: Option<bool>,
    italic: Option<bool>,
    code: Option<bool>,
    first_line_indent: Option<bool>,
}

impl StylePatch {
    fn is_empty(&self) -> bool {
        self.bold.is_none()
            && self.italic.is_none()
            && self.code.is_none()
            && self.first_line_indent.is_none()
    }
}

impl TextStyle {
    fn with_patch(mut self, patch: StylePatch) -> Self {
        if let Some(value) = patch.bold {
            self.bold = value;
        }
        if let Some(value) = patch.italic {
            self.italic = value;
        }
        if let Some(value) = patch.code {
            self.code = value;
        }
        if let Some(value) = patch.first_line_indent {
            self.first_line_indent = value;
        }
        self
    }
}

fn parse_stylesheet_rules(css: &str) -> Vec<CssStyleRule> {
    if css.trim().is_empty() {
        return Vec::new();
    }
    let Ok(sheet) = StyleSheet::parse(css, ParserOptions::default()) else {
        return Vec::new();
    };
    let mut rules = Vec::new();
    for rule in sheet.rules.0 {
        if let CssRule::Style(style_rule) = rule {
            let patch = patch_from_declarations(&style_rule.declarations);
            if patch.is_empty() {
                continue;
            }
            let selector_text = style_rule
                .selectors
                .to_css_string(PrinterOptions::default())
                .unwrap_or_default();
            for selector_part in selector_text.split(',') {
                if let Some(selector) = SimpleSelector::parse(selector_part.trim()) {
                    rules.push(CssStyleRule {
                        selector,
                        patch,
                    });
                }
            }
        }
    }
    rules
}

fn parse_inline_style(style: &str) -> StylePatch {
    if style.trim().is_empty() {
        return StylePatch::default();
    }
    let Ok(attribute) = lightningcss::stylesheet::StyleAttribute::parse(
        style,
        ParserOptions::default(),
    ) else {
        return StylePatch::default();
    };
    patch_from_declarations(&attribute.declarations)
}

fn patch_from_declarations(declarations: &DeclarationBlock<'_>) -> StylePatch {
    let mut patch = StylePatch::default();
    for (property, _important) in declarations.iter() {
        apply_whitelisted_property(&mut patch, property);
    }
    patch
}

fn apply_whitelisted_property(patch: &mut StylePatch, property: &Property<'_>) {
    match property {
        Property::FontWeight(weight) => {
            patch.bold = Some(match weight {
                FontWeight::Absolute(AbsoluteFontWeight::Bold) => true,
                FontWeight::Absolute(AbsoluteFontWeight::Weight(value)) => *value >= 600.0,
                FontWeight::Absolute(AbsoluteFontWeight::Normal) => false,
                FontWeight::Bolder => true,
                FontWeight::Lighter => false,
            });
        }
        Property::FontStyle(style) => {
            patch.italic = Some(!matches!(style, FontStyle::Normal));
        }
        Property::FontFamily(families) => {
            if families.iter().any(family_is_monospace) {
                patch.code = Some(true);
            }
        }
        Property::TextIndent(indent) => {
            patch.first_line_indent = Some(!indent.hanging && !indent.value.is_zero());
        }
        // Colors, backgrounds and every other presentation property are
        // intentionally discarded.
        _ => {}
    }
}

fn family_is_monospace(family: &FontFamily<'_>) -> bool {
    match family {
        FontFamily::Generic(generic) => {
            matches!(generic, GenericFontFamily::Monospace | GenericFontFamily::UIMonospace)
        }
        FontFamily::FamilyName(name) => {
            let debug = format!("{name:?}").to_ascii_lowercase();
            debug.contains("mono")
                || debug.contains("courier")
                || debug.contains("consolas")
                || debug.contains("menlo")
                || debug.contains("monaco")
        }
    }
}

fn compute_element_style(
    arena: &DomArena,
    rules: &[CssStyleRule],
    node: usize,
    parent_style: TextStyle,
) -> TextStyle {
    let NodeData::Element { name, attrs } = &arena.nodes[node].data else {
        return parent_style;
    };
    let tag = local_tag(name);
    let mut style = parent_style;
    apply_tag_defaults(&mut style, &tag);
    for rule in rules {
        if rule.selector.matches(&tag, attrs) {
            style = style.with_patch(rule.patch);
        }
    }
    if let Some(inline_style) = attrs
        .iter()
        .find(|(attr_name, _)| attr_name.eq_ignore_ascii_case("style"))
        .map(|(_, value)| value.as_str())
    {
        style = style.with_patch(parse_inline_style(inline_style));
    }
    style
}

fn apply_tag_defaults(style: &mut TextStyle, tag: &str) {
    match tag {
        "b" | "strong" => style.bold = true,
        "i" | "em" | "cite" | "var" => style.italic = true,
        "code" | "kbd" | "samp" | "tt" => style.code = true,
        _ => {}
    }
}

fn collect_inline_items(
    arena: &DomArena,
    rules: &[CssStyleRule],
    node: usize,
    parent_style: TextStyle,
    out: &mut Vec<InlineItem>,
) {
    match &arena.nodes[node].data {
        NodeData::Text(text) => out.push(InlineItem::Span(RawSpan {
            text: text.clone(),
            style: parent_style,
        })),
        NodeData::Element { name, .. } => {
            let tag = local_tag(name);
            if is_skip_tag(&tag) {
                return;
            }
            if tag == "br" {
                out.push(InlineItem::Span(RawSpan {
                    text: "\u{000B}".to_string(),
                    style: parent_style,
                }));
                return;
            }
            if tag == "img" {
                if let Some(src) = attr_value(arena, node, "src") {
                    out.push(InlineItem::Image(src));
                }
                return;
            }
            if tag == "hr" {
                out.push(InlineItem::Divider);
                return;
            }
            let style = compute_element_style(arena, rules, node, parent_style);
            for &child in &arena.nodes[node].children {
                collect_inline_items(arena, rules, child, style, out);
            }
        }
        _ => {}
    }
}

fn collect_children_inline(
    arena: &DomArena,
    rules: &[CssStyleRule],
    node: usize,
    parent_style: TextStyle,
    out: &mut Vec<InlineItem>,
) {
    for &child in &arena.nodes[node].children {
        collect_inline_items(arena, rules, child, parent_style, out);
    }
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

fn normalize_raw_spans(raw: &[RawSpan], block_indent: bool) -> Vec<RawSpan> {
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

fn trim_code_newlines(text: &str) -> &str {
    text.trim_matches(|ch| ch == '\n' || ch == '\r')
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
            | "ul"
            | "ol"
            | "li"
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
        || matches!(tag, "p" | "blockquote" | "pre" | "img" | "hr")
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
