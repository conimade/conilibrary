//! Lightweight EPUB stylesheet mapper.
//!
//! The reader does not implement a full browser CSS engine. It extracts the
//! high-value presentation properties used by technical EPUBs (code blocks,
//! blockquotes, inline code, colours, alignment, spacing) from the packaged
//! `text/css` stylesheets and inline `style` attributes with `lightningcss`.

use serde::{Deserialize, Serialize};
use lightningcss::printer::PrinterOptions;
use lightningcss::rules::CssRule;
use lightningcss::stylesheet::{ParserOptions, StyleSheet};
use lightningcss::traits::ToCss;

/// Font family class retained for typesetting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum FontKind {
    #[default]
    Serif,
    SansSerif,
    Monospace,
}

/// Block text alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

/// Left border descriptor (blockquotes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BorderSpec {
    pub width: f32,
    pub color: [f32; 4],
}

/// Resolved visual style for one HTML element.
///
/// Fields are optional where an unset value should inherit from an ancestor.
#[derive(Clone, Debug, Default)]
pub struct ComputedStyle {
    pub font_family: Option<FontKind>,
    pub font_size_scale: Option<f32>,
    pub font_weight: Option<u16>,
    pub is_italic: bool,
    pub text_color: Option<[f32; 4]>,
    pub background_color: Option<[f32; 4]>,
    pub border_left: Option<BorderSpec>,
    pub border_radius: f32,
    /// Top, right, bottom, left padding in CSS pixels.
    pub padding: [f32; 4],
    /// Top, bottom margin in CSS pixels.
    pub margin_vertical: [f32; 2],
    pub preserve_whitespace: bool,
    pub text_align: TextAlign,
    pub first_line_indent: bool,
    /// Inline `<sup>` / `<sub>` markers (inherited into nested inline children).
    pub superscript: bool,
    pub subscript: bool,
}

/// Lightweight flattened element description used for selector matching.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ElementInfo {
    pub tag: String,
    pub id: Option<String>,
    pub classes: Vec<String>,
    /// Lower-case attribute name/value pairs for attribute selectors.
    pub attrs: Vec<(String, String)>,
    /// Zero-based index among element siblings (for `:first-child`).
    pub sibling_index: usize,
    /// Element sibling count including this element (0 = unknown).
    pub sibling_count: usize,
    /// Preceding element siblings in document order (nearest last) for `+` / `~`.
    pub previous_siblings: Vec<ElementInfo>,
}

impl ElementInfo {
    pub fn from_parts(tag: &str, id: Option<&str>, class_attr: Option<&str>) -> Self {
        Self {
            tag: tag.to_ascii_lowercase(),
            id: id.map(|value| value.to_string()),
            classes: class_attr
                .map(|value| value.split_whitespace().map(|c| c.to_string()).collect())
                .unwrap_or_default(),
            ..Self::default()
        }
    }

    /// Attaches element attributes (names are normalised to lower-case).
    pub fn with_attributes(mut self, attrs: &[(String, String)]) -> Self {
        self.attrs = attrs
            .iter()
            .map(|(name, value)| (name.to_ascii_lowercase(), value.clone()))
            .collect();
        self
    }

    /// Sets the element's position among its element siblings.
    pub fn with_sibling_position(mut self, index: usize, count: usize) -> Self {
        self.sibling_index = index;
        self.sibling_count = count;
        self
    }

    /// Attaches preceding element siblings for `+` / `~` combinators.
    pub fn with_previous_siblings(mut self, siblings: Vec<ElementInfo>) -> Self {
        self.previous_siblings = siblings;
        self
    }

    /// Looks up an attribute value by case-insensitive name.
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(attr_name, _)| attr_name.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Debug, Clone, Default)]
struct AttributeSelector {
    name: String,
    value: Option<String>,
}

impl AttributeSelector {
    fn matches(&self, element: &ElementInfo) -> bool {
        let Some(actual) = element.attr(&self.name) else {
            return false;
        };
        match &self.value {
            Some(expected) => actual == expected,
            None => true,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct CompoundSelector {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attrs: Vec<AttributeSelector>,
    not: Vec<CompoundSelector>,
    first_child: bool,
    last_child: bool,
    universal: bool,
}

impl CompoundSelector {
    fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        let mut selector = CompoundSelector::default();
        let chars: Vec<char> = raw.chars().collect();
        let mut index = 0usize;
        let mut saw_tag = false;
        while index < chars.len() {
            match chars[index] {
                '.' => {
                    index += 1;
                    let class = read_compound_ident(&chars, &mut index);
                    if class.is_empty() {
                        return None;
                    }
                    selector.classes.push(class);
                }
                '#' => {
                    index += 1;
                    let id = read_compound_ident(&chars, &mut index);
                    if id.is_empty() {
                        return None;
                    }
                    selector.id = Some(id);
                }
                '[' => {
                    let close = chars[index + 1..].iter().position(|&ch| ch == ']')?
                        + index
                        + 1;
                    let content: String = chars[index + 1..close].iter().collect();
                    selector.attrs.push(parse_attribute_selector(&content)?);
                    index = close + 1;
                }
                ':' => {
                    index += 1;
                    let start = index;
                    while index < chars.len()
                        && (chars[index].is_ascii_alphanumeric() || chars[index] == '-')
                    {
                        index += 1;
                    }
                    let pseudo: String = chars[start..index]
                        .iter()
                        .collect::<String>()
                        .to_ascii_lowercase();
                    match pseudo.as_str() {
                        "first-child" => selector.first_child = true,
                        "last-child" => selector.last_child = true,
                        "not" => {
                            if chars.get(index) != Some(&'(') {
                                return None;
                            }
                            let content_start = index + 1;
                            let mut depth = 0i32;
                            let mut cursor = index;
                            while cursor < chars.len() {
                                match chars[cursor] {
                                    '(' => depth += 1,
                                    ')' => {
                                        depth -= 1;
                                        if depth == 0 {
                                            break;
                                        }
                                    }
                                    _ => {}
                                }
                                cursor += 1;
                            }
                            if depth != 0 || cursor >= chars.len() {
                                return None;
                            }
                            let inner: String =
                                chars[content_start..cursor].iter().collect();
                            selector.not.push(CompoundSelector::parse(&inner)?);
                            index = cursor + 1;
                        }
                        _ => return None,
                    }
                }
                '*' => {
                    selector.universal = true;
                    index += 1;
                }
                _ => {
                    if saw_tag {
                        return None;
                    }
                    let tag = read_compound_ident(&chars, &mut index);
                    if tag.is_empty() {
                        return None;
                    }
                    selector.tag = Some(tag.to_ascii_lowercase());
                    saw_tag = true;
                }
            }
        }
        if selector.tag.is_none()
            && selector.id.is_none()
            && selector.classes.is_empty()
            && selector.attrs.is_empty()
            && selector.not.is_empty()
            && !selector.first_child
            && !selector.last_child
            && !selector.universal
        {
            return None;
        }
        Some(selector)
    }

    fn matches(&self, element: &ElementInfo) -> bool {
        if let Some(expected_tag) = &self.tag {
            if !expected_tag.eq_ignore_ascii_case(&element.tag) {
                return false;
            }
        }
        if let Some(expected_id) = &self.id {
            if element.id.as_deref() != Some(expected_id.as_str()) {
                return false;
            }
        }
        for expected in &self.classes {
            if !element.classes.iter().any(|class| class == expected) {
                return false;
            }
        }
        for attribute in &self.attrs {
            if !attribute.matches(element) {
                return false;
            }
        }
        if self.first_child && element.sibling_count > 0 && element.sibling_index != 0 {
            return false;
        }
        if self.last_child
            && element.sibling_count > 0
            && element.sibling_index + 1 < element.sibling_count
        {
            return false;
        }
        for negated in &self.not {
            if negated.matches(element) {
                return false;
            }
        }
        true
    }

    fn specificity(&self) -> (u32, u32, u32) {
        let ids = u32::from(self.id.is_some());
        let mut classes = self.classes.len() as u32
            + self.attrs.len() as u32
            + u32::from(self.first_child)
            + u32::from(self.last_child);
        for negated in &self.not {
            let (inner_ids, inner_classes, _) = negated.specificity();
            classes += inner_ids * 100 + inner_classes.max(1);
        }
        let tags = u32::from(self.tag.is_some());
        (ids, classes, tags)
    }

    fn uses_sibling_context(&self) -> bool {
        self.first_child
            || self.last_child
            || self
                .not
                .iter()
                .any(CompoundSelector::uses_sibling_context)
    }
}

fn read_compound_ident(chars: &[char], index: &mut usize) -> String {
    let start = *index;
    while *index < chars.len()
        && !matches!(chars[*index], '.' | '#' | '[' | ':' | '(' | ')')
    {
        *index += 1;
    }
    chars[start..*index].iter().collect()
}

fn parse_attribute_selector(content: &str) -> Option<AttributeSelector> {
    let content = content.trim();
    if content.is_empty() {
        return None;
    }
    if let Some((name, value)) = content.split_once('=') {
        let name = name.trim();
        if name.is_empty()
            || name
                .chars()
                .any(|ch| matches!(ch, '~' | '^' | '$' | '*' | '|' | '!'))
        {
            return None;
        }
        let value = value.trim().trim_matches('"').trim_matches('\'').to_string();
        Some(AttributeSelector {
            name: name.to_ascii_lowercase(),
            value: Some(value),
        })
    } else {
        if content
            .chars()
            .any(|ch| matches!(ch, '~' | '^' | '$' | '*' | '|' | '!' | ' '))
        {
            return None;
        }
        Some(AttributeSelector {
            name: content.to_ascii_lowercase(),
            value: None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Combinator {
    Descendant,
    Child,
    AdjacentSibling,
    GeneralSibling,
}

#[derive(Debug, Clone, Default)]
struct CssSelector {
    parts: Vec<CompoundSelector>,
    combinators: Vec<Combinator>,
}

impl CssSelector {
    fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        let normalized = raw
            .replace('>', " > ")
            .replace('+', " + ")
            .replace('~', " ~ ");
        let tokens: Vec<&str> = normalized.split_whitespace().collect();
        if tokens.is_empty() {
            return None;
        }
        let mut parts: Vec<CompoundSelector> = Vec::new();
        let mut combinators: Vec<Combinator> = Vec::new();
        let mut pending: Option<Combinator> = None;
        for token in tokens {
            let combinator = match token {
                ">" => Some(Combinator::Child),
                "+" => Some(Combinator::AdjacentSibling),
                "~" => Some(Combinator::GeneralSibling),
                _ => None,
            };
            if let Some(combinator) = combinator {
                if parts.is_empty() || pending.is_some() {
                    return None;
                }
                pending = Some(combinator);
                continue;
            }
            let compound = CompoundSelector::parse(token)?;
            if !parts.is_empty() {
                if combinators.len() != parts.len() - 1 {
                    return None;
                }
                combinators.push(pending.take().unwrap_or(Combinator::Descendant));
            } else if pending.is_some() {
                return None;
            }
            parts.push(compound);
        }
        if parts.is_empty() || pending.is_some() || combinators.len() + 1 != parts.len() {
            return None;
        }
        Some(CssSelector {
            parts,
            combinators,
        })
    }

    fn matches_chain(&self, chain: &[ElementInfo]) -> bool {
        if chain.is_empty() || self.parts.is_empty() {
            return false;
        }
        let last = chain.len() - 1;
        self.match_from(self.parts.len() - 1, &chain[last], &chain[..last])
    }

    /// Matches `parts[part_idx]` (and everything to its left) against
    /// `element` with its ancestors given root-to-parent order.
    fn match_from(&self, part_idx: usize, element: &ElementInfo, ancestors: &[ElementInfo]) -> bool {
        if !self.parts[part_idx].matches(element) {
            return false;
        }
        if part_idx == 0 {
            return true;
        }
        let left = part_idx - 1;
        match self.combinators[left] {
            Combinator::Child => match ancestors.split_last() {
                Some((parent, rest)) => self.match_from(left, parent, rest),
                None => false,
            },
            Combinator::Descendant => (0..ancestors.len())
                .rev()
                .any(|index| self.match_from(left, &ancestors[index], &ancestors[..index])),
            Combinator::AdjacentSibling => element
                .previous_siblings
                .last()
                .is_some_and(|sibling| self.match_from(left, sibling, ancestors)),
            Combinator::GeneralSibling => element
                .previous_siblings
                .iter()
                .rev()
                .any(|sibling| self.match_from(left, sibling, ancestors)),
        }
    }

    fn specificity(&self) -> (u32, u32, u32) {
        let mut total = (0u32, 0u32, 0u32);
        for part in &self.parts {
            let (ids, classes, tags) = part.specificity();
            total.0 += ids;
            total.1 += classes;
            total.2 += tags;
        }
        total
    }

    fn uses_sibling_context(&self) -> bool {
        self.combinators.iter().any(|combinator| {
            matches!(
                combinator,
                Combinator::AdjacentSibling | Combinator::GeneralSibling
            )
        }) || self
            .parts
            .iter()
            .any(CompoundSelector::uses_sibling_context)
    }
}

#[derive(Debug, Clone, Default)]
struct StylePatch {
    font_family: Option<FontKind>,
    font_size_scale: Option<f32>,
    font_weight: Option<u16>,
    is_italic: Option<bool>,
    text_color: Option<[f32; 4]>,
    background_color: Option<[f32; 4]>,
    border_left: Option<Option<BorderSpec>>,
    border_radius: Option<f32>,
    padding_top: Option<f32>,
    padding_right: Option<f32>,
    padding_bottom: Option<f32>,
    padding_left: Option<f32>,
    margin_top: Option<f32>,
    margin_bottom: Option<f32>,
    preserve_whitespace: Option<bool>,
    text_align: Option<TextAlign>,
    first_line_indent: Option<bool>,
}

impl StylePatch {
    fn is_empty(&self) -> bool {
        self.font_family.is_none()
            && self.font_size_scale.is_none()
            && self.font_weight.is_none()
            && self.is_italic.is_none()
            && self.text_color.is_none()
            && self.background_color.is_none()
            && self.border_left.is_none()
            && self.border_radius.is_none()
            && self.padding_top.is_none()
            && self.padding_right.is_none()
            && self.padding_bottom.is_none()
            && self.padding_left.is_none()
            && self.margin_top.is_none()
            && self.margin_bottom.is_none()
            && self.preserve_whitespace.is_none()
            && self.text_align.is_none()
            && self.first_line_indent.is_none()
    }

    fn apply_to(&self, style: &mut ComputedStyle) {
        if let Some(value) = self.font_family {
            style.font_family = Some(value);
        }
        if let Some(value) = self.font_size_scale {
            style.font_size_scale = Some(value.clamp(0.5, 2.5));
        }
        if let Some(value) = self.font_weight {
            style.font_weight = Some(value);
        }
        if let Some(value) = self.is_italic {
            style.is_italic = value;
        }
        if let Some(value) = self.text_color {
            style.text_color = Some(value);
        }
        if let Some(value) = self.background_color {
            style.background_color = Some(value);
        }
        if let Some(value) = self.border_left {
            style.border_left = value;
        }
        if let Some(value) = self.border_radius {
            style.border_radius = value.clamp(0.0, 64.0);
        }
        if let Some(value) = self.padding_top {
            style.padding[0] = value.clamp(0.0, 256.0);
        }
        if let Some(value) = self.padding_right {
            style.padding[1] = value.clamp(0.0, 256.0);
        }
        if let Some(value) = self.padding_bottom {
            style.padding[2] = value.clamp(0.0, 256.0);
        }
        if let Some(value) = self.padding_left {
            style.padding[3] = value.clamp(0.0, 256.0);
        }
        if let Some(value) = self.margin_top {
            style.margin_vertical[0] = value.clamp(0.0, 256.0);
        }
        if let Some(value) = self.margin_bottom {
            style.margin_vertical[1] = value.clamp(0.0, 256.0);
        }
        if let Some(value) = self.preserve_whitespace {
            style.preserve_whitespace = value;
        }
        if let Some(value) = self.text_align {
            style.text_align = value;
        }
        if let Some(value) = self.first_line_indent {
            style.first_line_indent = value;
        }
    }
}

#[derive(Debug, Clone)]
struct CssStyleRule {
    selector: CssSelector,
    patch: StylePatch,
    important: StylePatch,
    order: u64,
}

/// Indexed stylesheet rules with simplified tag / class / descendant / child /
/// attribute / pseudo-class / sibling selectors and `!important` ordering.
#[derive(Debug, Clone, Default)]
pub struct StyleRuleMap {
    rules: Vec<CssStyleRule>,
    next_order: u64,
    sibling_context: bool,
}

impl StyleRuleMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }

    /// True when some rule needs sibling position or preceding-sibling data.
    pub fn needs_sibling_context(&self) -> bool {
        self.sibling_context
    }

    /// Parses a CSS stylesheet and appends its whitelisted rules.
    pub fn extend_from_css(&mut self, css: &str) {
        if css.trim().is_empty() {
            return;
        }
        let Ok(sheet) = StyleSheet::parse(css, ParserOptions::default()) else {
            return;
        };
        for rule in sheet.rules.0 {
            let CssRule::Style(style_rule) = rule else {
                continue;
            };
            let (patch, important) = patch_from_declaration_block(&style_rule.declarations);
            if patch.is_empty() && important.is_empty() {
                continue;
            }
            let selector_text = style_rule
                .selectors
                .to_css_string(PrinterOptions::default())
                .unwrap_or_default();
            for selector_part in selector_text.split(',') {
                if let Some(selector) = CssSelector::parse(selector_part.trim()) {
                    self.sibling_context |= selector.uses_sibling_context();
                    let order = self.next_order;
                    self.next_order += 1;
                    self.rules.push(CssStyleRule {
                        selector,
                        patch: patch.clone(),
                        important: important.clone(),
                        order,
                    });
                }
            }
        }
        self.rules.sort_by_key(|rule| (rule.selector.specificity(), rule.order));
    }

    /// Resolves the cascaded style for an element whose ancestors are given in
    /// root-to-leaf order. `parent` supplies inherited properties.
    pub fn resolve_inherited(
        &self,
        chain: &[ElementInfo],
        inline_style: Option<&str>,
        parent: Option<&ComputedStyle>,
    ) -> ComputedStyle {
        let mut style = ComputedStyle::default();
        if let Some(parent) = parent {
            style.font_family = parent.font_family;
            style.font_size_scale = parent.font_size_scale;
            style.font_weight = parent.font_weight;
            style.is_italic = parent.is_italic;
            style.text_color = parent.text_color;
            style.preserve_whitespace = parent.preserve_whitespace;
            style.text_align = parent.text_align;
            style.superscript = parent.superscript;
            style.subscript = parent.subscript;
        }
        let tag = chain.last().map(|element| element.tag.as_str()).unwrap_or("");
        user_agent_patch(tag).apply_to(&mut style);
        let matched: Vec<usize> = self
            .rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule.selector.matches_chain(chain))
            .map(|(index, _)| index)
            .collect();
        for &index in &matched {
            self.rules[index].patch.apply_to(&mut style);
        }
        let (inline_normal, inline_important) = match inline_style {
            Some(inline) => parse_inline_style(inline),
            None => (StylePatch::default(), StylePatch::default()),
        };
        inline_normal.apply_to(&mut style);
        // Author `!important` rules beat normal rules and normal inline styles;
        // inline `!important` beats everything else.
        for &index in &matched {
            self.rules[index].important.apply_to(&mut style);
        }
        inline_important.apply_to(&mut style);
        style
    }
}

/// Built-in fallback stylesheet for code, quotes and tables.
fn user_agent_patch(tag: &str) -> StylePatch {
    let mut patch = StylePatch::default();
    match tag {
        "pre" => {
            patch.font_family = Some(FontKind::Monospace);
            patch.preserve_whitespace = Some(true);
            patch.font_size_scale = Some(0.9);
            patch.background_color = Some(rgba(0xF2, 0xF2, 0xEF, 0xFF));
            patch.padding_top = Some(12.0);
            patch.padding_right = Some(16.0);
            patch.padding_bottom = Some(12.0);
            patch.padding_left = Some(16.0);
            patch.margin_top = Some(10.0);
            patch.margin_bottom = Some(10.0);
            patch.border_radius = Some(6.0);
        }
        "code" | "kbd" | "samp" | "tt" => {
            patch.font_family = Some(FontKind::Monospace);
            patch.font_size_scale = Some(0.92);
        }
        "blockquote" => {
            patch.font_family = Some(FontKind::Serif);
            patch.background_color = Some(rgba(0xF5, 0xF3, 0xEE, 0xFF));
            patch.border_left = Some(Some(BorderSpec {
                width: 3.0,
                color: [0.66, 0.64, 0.60, 1.0],
            }));
            patch.padding_top = Some(8.0);
            patch.padding_right = Some(12.0);
            patch.padding_bottom = Some(8.0);
            patch.padding_left = Some(14.0);
            patch.margin_top = Some(10.0);
            patch.margin_bottom = Some(10.0);
            patch.border_radius = Some(4.0);
        }
        "b" | "strong" => patch.font_weight = Some(700),
        "i" | "em" | "cite" | "var" => patch.is_italic = Some(true),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => patch.font_weight = Some(700),
        "table" | "td" | "th" => {
            patch.font_family = Some(FontKind::SansSerif);
        }
        _ => {}
    }
    patch
}

/// Parses an inline `style` attribute into normal and `!important` patches.
fn parse_inline_style(style: &str) -> (StylePatch, StylePatch) {
    if style.trim().is_empty() {
        return (StylePatch::default(), StylePatch::default());
    }
    let Ok(attribute) =
        lightningcss::stylesheet::StyleAttribute::parse(style, ParserOptions::default())
    else {
        return (StylePatch::default(), StylePatch::default());
    };
    patch_from_declaration_block(&attribute.declarations)
}

fn patch_from_declaration_block(
    block: &lightningcss::declaration::DeclarationBlock<'_>,
) -> (StylePatch, StylePatch) {
    let mut normal = StylePatch::default();
    let mut important = StylePatch::default();
    for (property, is_important) in block.iter() {
        let Ok(text) = property.to_css_string(false, PrinterOptions::default()) else {
            continue;
        };
        let target = if is_important {
            &mut important
        } else {
            &mut normal
        };
        apply_declaration_text(target, &text);
    }
    (normal, important)
}

fn apply_declaration_text(patch: &mut StylePatch, declaration: &str) {
    for part in split_declarations(declaration) {
        let Some((name, value)) = part.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim().to_ascii_lowercase();
        apply_property(patch, &name, &value);
    }
}

fn split_declarations(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    for ch in input.chars() {
        match ch {
            '(' => {
                depth += 1;
                current.push(ch);
            }
            ')' => {
                depth -= 1;
                current.push(ch);
            }
            ';' if depth <= 0 => {
                if !current.trim().is_empty() {
                    out.push(std::mem::take(&mut current));
                    continue;
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        out.push(current);
    }
    out
}

fn apply_property(patch: &mut StylePatch, name: &str, value: &str) {
    match name {
        "color" => {
            if let Some(color) = parse_css_color(value) {
                patch.text_color = Some(color);
            }
        }
        "background-color" => {
            if let Some(color) = parse_css_color(value) {
                patch.background_color = Some(color);
            }
        }
        "background" => {
            if let Some(color) = extract_shorthand_color(value) {
                patch.background_color = Some(color);
            }
        }
        "font-family" => {
            if value.contains("mono") || value.contains("courier") || value.contains("consol") {
                patch.font_family = Some(FontKind::Monospace);
            } else if value.contains("sans") || value.contains("arial") || value.contains("helvet")
            {
                patch.font_family = Some(FontKind::SansSerif);
            } else if value.contains("serif") || value.contains("georgia") || value.contains("times")
            {
                patch.font_family = Some(FontKind::Serif);
            }
        }
        "font-size" => {
            if let Some(scale) = parse_font_size_scale(value) {
                patch.font_size_scale = Some(scale);
            }
        }
        "font-weight" => {
            let weight = match value {
                "bold" | "bolder" => Some(700),
                "normal" | "lighter" => Some(400),
                other => other
                    .parse::<f32>()
                    .ok()
                    .map(|number| number.round().clamp(100.0, 900.0) as u16),
            };
            if let Some(weight) = weight {
                patch.font_weight = Some(weight);
            }
        }
        "font-style" => {
            patch.is_italic = Some(value.starts_with("italic") || value.starts_with("oblique"));
        }
        "text-align" => {
            patch.text_align = match value {
                "center" => Some(TextAlign::Center),
                "right" | "end" => Some(TextAlign::Right),
                "justify" => Some(TextAlign::Justify),
                "left" | "start" => Some(TextAlign::Left),
                _ => None,
            };
        }
        "white-space" => {
            patch.preserve_whitespace = match value {
                "pre" | "pre-wrap" | "pre-line" | "break-spaces" => Some(true),
                "normal" | "nowrap" => Some(false),
                _ => None,
            };
        }
        "text-indent" => {
            patch.first_line_indent = Some(parse_length_px(value).is_some_and(|px| px > 0.0));
        }
        "padding" => {
            if let Some([top, right, bottom, left]) = parse_box_four(value) {
                patch.padding_top = Some(top);
                patch.padding_right = Some(right);
                patch.padding_bottom = Some(bottom);
                patch.padding_left = Some(left);
            }
        }
        "padding-top" => {
            if let Some(px) = parse_length_px(value) {
                patch.padding_top = Some(px);
            }
        }
        "padding-right" => {
            if let Some(px) = parse_length_px(value) {
                patch.padding_right = Some(px);
            }
        }
        "padding-bottom" => {
            if let Some(px) = parse_length_px(value) {
                patch.padding_bottom = Some(px);
            }
        }
        "padding-left" => {
            if let Some(px) = parse_length_px(value) {
                patch.padding_left = Some(px);
            }
        }
        "margin" => {
            if let Some([top, _, bottom, _]) = parse_box_four(value) {
                patch.margin_top = Some(top);
                patch.margin_bottom = Some(bottom);
            }
        }
        "margin-top" => {
            if let Some(px) = parse_length_px(value) {
                patch.margin_top = Some(px);
            }
        }
        "margin-bottom" => {
            if let Some(px) = parse_length_px(value) {
                patch.margin_bottom = Some(px);
            }
        }
        "border-radius" => {
            if let Some(px) = parse_length_px(value.split_whitespace().next().unwrap_or("")) {
                patch.border_radius = Some(px);
            }
        }
        "border-left" => {
            patch.border_left = Some(parse_border_left(value));
        }
        "border-left-width" => {
            if let Some(px) = parse_length_px(value) {
                let mut spec = patch
                    .border_left
                    .and_then(|value| value)
                    .unwrap_or(BorderSpec {
                        width: 1.0,
                        color: [0.0, 0.0, 0.0, 1.0],
                    });
                spec.width = px;
                patch.border_left = Some(Some(spec));
            }
        }
        "border-left-color" => {
            if let Some(color) = parse_css_color(value) {
                let mut spec = patch
                    .border_left
                    .and_then(|value| value)
                    .unwrap_or(BorderSpec {
                        width: 1.0,
                        color,
                    });
                spec.color = color;
                patch.border_left = Some(Some(spec));
            }
        }
        "border" => {
            if let Some(spec) = parse_border_left(value) {
                patch.border_left = Some(Some(spec));
            }
        }
        _ => {}
    }
}

fn parse_border_left(value: &str) -> Option<BorderSpec> {
    if value.trim() == "none" || value.contains("none") {
        return None;
    }
    let mut width = None;
    let mut color = None;
    for token in value.split_whitespace() {
        if let Some(px) = parse_length_px(token) {
            width = Some(px);
        } else if let Some(parsed) = parse_css_color(token) {
            color = Some(parsed);
        } else if token == "thin" {
            width = Some(1.0);
        } else if token == "medium" {
            width = Some(3.0);
        } else if token == "thick" {
            width = Some(5.0);
        }
    }
    if width.is_none() && color.is_none() {
        return None;
    }
    Some(BorderSpec {
        width: width.unwrap_or(3.0),
        color: color.unwrap_or([0.66, 0.64, 0.60, 1.0]),
    })
}

fn parse_box_four(value: &str) -> Option<[f32; 4]> {
    let values: Vec<f32> = value
        .split_whitespace()
        .map(parse_length_px)
        .collect::<Option<Vec<f32>>>()?;
    match values.as_slice() {
        [all] => Some([*all, *all, *all, *all]),
        [vertical, horizontal] => Some([*vertical, *horizontal, *vertical, *horizontal]),
        [top, horizontal, bottom] => Some([*top, *horizontal, *bottom, *horizontal]),
        [top, right, bottom, left, ..] => Some([*top, *right, *bottom, *left]),
        _ => None,
    }
}

fn parse_length_px(value: &str) -> Option<f32> {
    let value = value.trim();
    if value == "0" {
        return Some(0.0);
    }
    if let Some(number) = value.strip_suffix("px") {
        return number.trim().parse::<f32>().ok().filter(|v| v.is_finite());
    }
    if let Some(number) = value
        .strip_suffix("em")
        .or_else(|| value.strip_suffix("rem"))
    {
        return number
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|em| em * 16.0);
    }
    None
}

fn parse_font_size_scale(value: &str) -> Option<f32> {
    let value = value.trim();
    if let Some(number) = value.strip_suffix('%') {
        return number
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|percent| percent / 100.0);
    }
    if let Some(number) = value
        .strip_suffix("em")
        .or_else(|| value.strip_suffix("rem"))
    {
        return number
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite());
    }
    if let Some(number) = value.strip_suffix("px") {
        return number
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|px| px / 18.0);
    }
    match value {
        "smaller" => Some(0.85),
        "larger" | "bigger" => Some(1.2),
        _ => None,
    }
}

fn extract_shorthand_color(value: &str) -> Option<[f32; 4]> {
    if value.contains("gradient(") || value.contains("url(") {
        // Still parse a trailing solid colour if one is present.
    }
    let tokens = split_whitespace_keep_functions(value);
    let mut color = None;
    for token in tokens {
        if let Some(parsed) = parse_css_color(&token) {
            color = Some(parsed);
        }
    }
    color
}

fn split_whitespace_keep_functions(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    for ch in value.chars() {
        match ch {
            '(' => {
                depth += 1;
                current.push(ch);
            }
            ')' => {
                depth -= 1;
                current.push(ch);
            }
            c if c.is_whitespace() && depth <= 0 => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Parses hex, rgb()/rgba() and common named CSS colors into `[r, g, b, a]`.
pub fn parse_css_color(value: &str) -> Option<[f32; 4]> {
    let value = value.trim().to_ascii_lowercase();
    if value.is_empty() || value == "transparent" || value == "none" {
        return None;
    }
    if let Some(hex) = value.strip_prefix('#') {
        let digits: Vec<char> = hex.chars().collect();
        let expand = |ch: char| -> Option<u8> {
            let v = ch.to_digit(16)? as u8;
            Some(v * 17)
        };
        let byte_pair = |a: char, b: char| -> Option<u8> {
            u8::from_str_radix(&format!("{a}{b}"), 16).ok()
        };
        let channels = match digits.len() {
            3 => Some([
                expand(digits[0])?,
                expand(digits[1])?,
                expand(digits[2])?,
                255,
            ]),
            4 => Some([
                expand(digits[0])?,
                expand(digits[1])?,
                expand(digits[2])?,
                expand(digits[3])?,
            ]),
            6 => Some([
                byte_pair(digits[0], digits[1])?,
                byte_pair(digits[2], digits[3])?,
                byte_pair(digits[4], digits[5])?,
                255,
            ]),
            8 => Some([
                byte_pair(digits[0], digits[1])?,
                byte_pair(digits[2], digits[3])?,
                byte_pair(digits[4], digits[5])?,
                byte_pair(digits[6], digits[7])?,
            ]),
            _ => None,
        }?;
        return Some(rgba(channels[0], channels[1], channels[2], channels[3]));
    }
    if let Some(inner) = value
        .strip_prefix("rgba(")
        .or_else(|| value.strip_prefix("rgb("))
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner
            .split(|c: char| c == ',' || c.is_whitespace() || c == '/')
            .filter(|part| !part.is_empty())
            .collect();
        if parts.len() < 3 {
            return None;
        }
        let channel = |text: &str| -> Option<f32> {
            if let Some(percent) = text.strip_suffix('%') {
                percent
                    .parse::<f32>()
                    .ok()
                    .map(|p| (p / 100.0).clamp(0.0, 1.0))
            } else {
                text.parse::<f32>()
                    .ok()
                    .map(|v| (v / 255.0).clamp(0.0, 1.0))
            }
        };
        let r = channel(parts[0])?;
        let g = channel(parts[1])?;
        let b = channel(parts[2])?;
        let a = if parts.len() >= 4 {
            let alpha = parts[3];
            if let Some(percent) = alpha.strip_suffix('%') {
                percent
                    .parse::<f32>()
                    .map(|p| (p / 100.0).clamp(0.0, 1.0))
                    .unwrap_or(1.0)
            } else {
                alpha.parse::<f32>().map(|v| v.clamp(0.0, 1.0)).unwrap_or(1.0)
            }
        } else {
            1.0
        };
        return Some([r, g, b, a]);
    }
    named_color(&value)
}

fn named_color(name: &str) -> Option<[f32; 4]> {
    let rgb = match name {
        "black" => (0x00, 0x00, 0x00),
        "white" => (0xFF, 0xFF, 0xFF),
        "red" => (0xFF, 0x00, 0x00),
        "green" => (0x00, 0x80, 0x00),
        "blue" => (0x00, 0x00, 0xFF),
        "yellow" => (0xFF, 0xFF, 0x00),
        "orange" => (0xFF, 0xA5, 0x00),
        "gray" | "grey" => (0x80, 0x80, 0x80),
        "lightgray" | "lightgrey" => (0xD3, 0xD3, 0xD3),
        "darkgray" | "darkgrey" => (0xA9, 0xA9, 0xA9),
        "whitesmoke" => (0xF5, 0xF5, 0xF5),
        "gainsboro" => (0xDC, 0xDC, 0xDC),
        "silver" => (0xC0, 0xC0, 0xC0),
        "maroon" => (0x80, 0x00, 0x00),
        "olive" => (0x80, 0x80, 0x00),
        "lime" => (0x00, 0xFF, 0x00),
        "aqua" | "cyan" => (0x00, 0xFF, 0xFF),
        "teal" => (0x00, 0x80, 0x80),
        "navy" => (0x00, 0x00, 0x80),
        "fuchsia" | "magenta" => (0xFF, 0x00, 0xFF),
        "purple" => (0x80, 0x00, 0x80),
        "pink" => (0xFF, 0xC0, 0xCB),
        "brown" => (0xA5, 0x2A, 0x2A),
        "ivory" => (0xFF, 0xFF, 0xF0),
        "beige" => (0xF5, 0xF5, 0xDC),
        "linen" => (0xFA, 0xF0, 0xE6),
        "snow" => (0xFF, 0xFA, 0xFA),
        "wheat" => (0xF5, 0xDE, 0xB3),
        "tan" => (0xD2, 0xB4, 0x8C),
        "gold" => (0xFF, 0xD7, 0x00),
        "khaki" => (0xF0, 0xE6, 0x8C),
        "crimson" => (0xDC, 0x14, 0x3C),
        "salmon" => (0xFA, 0x80, 0x72),
        "coral" => (0xFF, 0x7F, 0x50),
        "tomato" => (0xFF, 0x63, 0x47),
        "skyblue" => (0x87, 0xCE, 0xEB),
        "lightblue" => (0xAD, 0xD8, 0xE6),
        "steelblue" => (0x46, 0x82, 0xB4),
        "dodgerblue" => (0x1E, 0x90, 0xFF),
        "royalblue" => (0x41, 0x69, 0xE1),
        "darkblue" => (0x00, 0x00, 0x8B),
        "lightgreen" => (0x90, 0xEE, 0x90),
        "darkgreen" => (0x00, 0x64, 0x00),
        "seagreen" => (0x2E, 0x8B, 0x57),
        "forestgreen" => (0x22, 0x8B, 0x22),
        "yellowgreen" => (0x9A, 0xCD, 0x32),
        "darkred" => (0x8B, 0x00, 0x00),
        "firebrick" => (0xB2, 0x22, 0x22),
        "indianred" => (0xCD, 0x5C, 0x5C),
        "violet" => (0xEE, 0x82, 0xEE),
        "plum" => (0xDD, 0xA0, 0xDD),
        "orchid" => (0xDA, 0x70, 0xD6),
        "lavender" => (0xE6, 0xE6, 0xFA),
        "indigo" => (0x4B, 0x00, 0x82),
        "slategray" | "slategrey" => (0x70, 0x80, 0x90),
        "lightslategray" | "lightslategrey" => (0x77, 0x88, 0x99),
        "darkslategray" | "darkslategrey" => (0x2F, 0x4F, 0x4F),
        "dimgray" | "dimgrey" => (0x69, 0x69, 0x69),
        _ => return None,
    };
    Some(rgba(rgb.0, rgb.1, rgb.2, 0xFF))
}

fn rgba(r: u8, g: u8, b: u8, a: u8) -> [f32; 4] {
    [
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
        f32::from(a) / 255.0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain(tags: &[(&str, Option<&str>, Option<&str>)]) -> Vec<ElementInfo> {
        tags.iter()
            .map(|(tag, id, class)| ElementInfo::from_parts(tag, *id, *class))
            .collect()
    }

    #[test]
    fn parses_stylesheet_and_resolves_descendant_selectors() {
        let mut map = StyleRuleMap::new();
        map.extend_from_css(
            r#"
            pre { background-color: #f5f5f5; color: #333333; padding: 10px 12px; }
            pre code { color: #d14; font-weight: bold; }
            .keyword { color: #0000ff; font-weight: 700; }
            blockquote { border-left: 4px solid #008000; font-style: italic; }
            "#,
        );
        assert!(!map.is_empty());
        let pre = chain(&[("body", None, None), ("pre", None, None)]);
        let style = map.resolve_inherited(&pre, None, None);
        assert_eq!(style.font_family, Some(FontKind::Monospace));
        assert!(style.preserve_whitespace);
        assert_eq!(style.padding, [10.0, 12.0, 10.0, 12.0]);
        assert!(style.background_color.is_some());
        let text_color = style.text_color.unwrap();
        assert!((text_color[0] - 0.2).abs() < 0.01 && (text_color[1] - 0.2).abs() < 0.01);

        let code = chain(&[("body", None, None), ("pre", None, None), ("code", None, None)]);
        let code_style = map.resolve_inherited(&code, None, Some(&style));
        assert_eq!(code_style.font_weight, Some(700));
        let code_color = code_style.text_color.unwrap();
        assert!((code_color[0] - 0xDD as f32 / 255.0).abs() < 0.01);
        assert!((code_color[1] - 0x11 as f32 / 255.0).abs() < 0.01);

        let span = chain(&[("p", None, None), ("span", None, Some("keyword"))]);
        let span_style = map.resolve_inherited(&span, None, None);
        assert_eq!(span_style.font_weight, Some(700));
        assert!(span_style.text_color.unwrap()[2] > 0.9);

        let quote = chain(&[("blockquote", None, None)]);
        let quote_style = map.resolve_inherited(&quote, None, None);
        let border = quote_style.border_left.unwrap();
        assert_eq!(border.width, 4.0);
        assert!(border.color[1] > border.color[0]);
        assert!(quote_style.is_italic);
    }

    #[test]
    fn parses_colors_and_inline_styles() {
        assert_eq!(parse_css_color("#fff"), Some([1.0, 1.0, 1.0, 1.0]));
        assert_eq!(parse_css_color("#11223380").unwrap()[3], 128.0 / 255.0);
        let rgba_color = parse_css_color("rgba(255, 0, 0, 0.5)").unwrap();
        assert_eq!(rgba_color[0], 1.0);
        assert_eq!(rgba_color[3], 0.5);
        assert_eq!(parse_css_color("yellow"), Some([1.0, 1.0, 0.0, 1.0]));

        let mut map = StyleRuleMap::new();
        map.extend_from_css("p { font-size: 14px; text-align: center; }");
        let node = chain(&[("p", None, None)]);
        let style = map.resolve_inherited(
            &node,
            Some("background: #eeeeee; color: red; white-space: pre"),
            None,
        );
        assert_eq!(style.text_align, TextAlign::Center);
        assert!(style.background_color.is_some());
        assert!(style.preserve_whitespace);
        assert!((style.font_size_scale.unwrap() - 14.0 / 18.0).abs() < 0.001);
    }

    #[test]
    fn user_agent_defaults_apply_without_stylesheet() {
        let map = StyleRuleMap::new();
        let pre = map.resolve_inherited(&chain(&[("pre", None, None)]), None, None);
        assert_eq!(pre.font_family, Some(FontKind::Monospace));
        assert!(pre.preserve_whitespace);
        assert!(pre.background_color.is_some());
        assert_eq!(pre.padding, [12.0, 16.0, 12.0, 16.0]);
        let code = map.resolve_inherited(&chain(&[("code", None, None)]), None, None);
        assert_eq!(code.font_family, Some(FontKind::Monospace));
        let quote = map.resolve_inherited(&chain(&[("blockquote", None, None)]), None, None);
        assert!(quote.border_left.is_some());
    }

    #[test]
    fn supports_attribute_pseudo_and_sibling_selectors() {
        let mut map = StyleRuleMap::new();
        map.extend_from_css(
            r#"
            div.note > p { font-style: italic; }
            p + p { color: #ff0000; }
            h2 ~ p { font-weight: 700; }
            p:first-child { text-align: center; }
            p:last-child { text-align: right; }
            p:not(.skip) { background-color: #eeeeee; }
            p[data-kind="lead"] { color: #00ff00; }
            p[data-flag] { text-indent: 2em; }
            "#,
        );
        assert!(map.needs_sibling_context());

        let child = chain(&[
            ("body", None, None),
            ("div", None, Some("note")),
            ("p", None, None),
        ]);
        let child_style = map.resolve_inherited(&child, None, None);
        assert!(child_style.is_italic);

        let parent = ElementInfo::from_parts("div", None, None);
        let first = ElementInfo::from_parts("p", None, None).with_sibling_position(0, 2);
        let second = ElementInfo::from_parts("p", None, None)
            .with_sibling_position(1, 2)
            .with_previous_siblings(vec![
                ElementInfo::from_parts("h2", None, None),
                first.clone(),
            ]);
        let first_style = map.resolve_inherited(&[parent.clone(), first], None, None);
        let second_style = map.resolve_inherited(&[parent.clone(), second], None, None);

        // `p + p` only hits the second paragraph.
        assert_ne!(first_style.text_color, Some([1.0, 0.0, 0.0, 1.0]));
        assert_eq!(second_style.text_color, Some([1.0, 0.0, 0.0, 1.0]));
        // `h2 ~ p` bolds a later paragraph sibling.
        assert_eq!(first_style.font_weight, None);
        assert_eq!(second_style.font_weight, Some(700));
        // `:first-child` / `:last-child`.
        assert_eq!(first_style.text_align, TextAlign::Center);
        assert_eq!(second_style.text_align, TextAlign::Right);
        // `:not(.skip)`.
        assert!(first_style.background_color.is_some());
        let skipped = chain(&[("p", None, Some("skip"))]);
        let skipped_style = map.resolve_inherited(&skipped, None, None);
        assert!(skipped_style.background_color.is_none());

        // Attribute presence and value selectors.
        let mut lead = chain(&[("p", None, None)]);
        lead[0] = lead[0]
            .clone()
            .with_attributes(&[("data-kind".to_string(), "lead".to_string())]);
        let lead_style = map.resolve_inherited(&lead, None, None);
        assert_eq!(lead_style.text_color, Some([0.0, 1.0, 0.0, 1.0]));
        let mut flagged = chain(&[("p", None, None)]);
        flagged[0] = flagged[0]
            .clone()
            .with_attributes(&[("data-flag".to_string(), String::new())]);
        let flagged_style = map.resolve_inherited(&flagged, None, None);
        assert!(flagged_style.first_line_indent);
    }

    #[test]
    fn important_rules_override_normal_rules_and_inline_styles() {
        let mut map = StyleRuleMap::new();
        map.extend_from_css(
            r#"
            p { color: #0000ff !important; }
            .note { color: #ff0000; }
            .lead { color: #00ff00 !important; }
            "#,
        );
        let node = chain(&[("p", None, Some("note"))]);
        // Author !important beats a normal inline style.
        let style = map.resolve_inherited(&node, Some("color: #00ff00"), None);
        assert_eq!(style.text_color, Some([0.0, 0.0, 1.0, 1.0]));
        // Inline !important beats author !important.
        let style = map.resolve_inherited(&node, Some("color: #123456 !important"), None);
        assert_eq!(
            style.text_color,
            Some([
                0x12 as f32 / 255.0,
                0x34 as f32 / 255.0,
                0x56 as f32 / 255.0,
                1.0
            ])
        );
        // Higher-specificity !important wins.
        let lead = chain(&[("p", None, Some("note lead"))]);
        let style = map.resolve_inherited(&lead, None, None);
        assert_eq!(style.text_color, Some([0.0, 1.0, 0.0, 1.0]));
    }
}
