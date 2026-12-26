//! Text selection engine for the reader: per-page line/glyph spatial index,
//! touch state machine (Idle -> LongPressWordSelected -> DraggingHandle ->
//! MenuActive), water-drop handle geometry and annotation anchors.

use std::collections::HashSet;
use std::sync::OnceLock;

use crate::cjk_rules::{
    is_cjk, is_cjk_ideograph, is_fullwidth_punctuation,
};
use crate::layout::{LayoutLineKind, PageLayout};
use crate::render_pass::Rect;

/// Default radius of the circular part of a water-drop handle in page pixels.
pub const DEFAULT_HANDLE_RADIUS: f32 = 11.0;
/// Default distance from the handle tip to the circle edge.
pub const DEFAULT_HANDLE_TIP_LENGTH: f32 = 13.0;
/// Extra touch target padding around handles.
pub const DEFAULT_HANDLE_HIT_PADDING: f32 = 8.0;
/// Pointer movement (page pixels) before a long press turns into a drag.
pub const DEFAULT_DRAG_SLOP: f32 = 8.0;

const MAX_CJK_WORD_LEN: usize = 4;

/// Small built-in high-frequency Chinese lexicon used for deterministic
/// forward maximum matching without adding a heavy segmentation dependency.
const COMMON_CJK_WORDS: &[&str] = &[
    "你好", "世界", "中国", "人民", "我们", "他们", "你们", "自己", "这个", "那个",
    "什么", "怎么", "为什么", "因为", "所以", "但是", "如果", "已经", "还是", "或者",
    "以及", "通过", "进行", "使用", "需要", "发现", "问题", "方法", "内容", "时间",
    "今天", "明天", "昨天", "现在", "开始", "结束", "完成", "继续", "返回", "打开",
    "关闭", "选择", "操作", "设置", "主题", "阅读", "图书", "图书馆", "电子书", "书籍",
    "文字", "段落", "章节", "页面", "翻页", "划线", "波浪", "波浪线", "批注", "笔记",
    "想法", "荧光", "复制", "查词", "词典", "汉词", "汉字", "词语", "句子", "文章",
    "小说", "作者", "故事", "生活", "学习", "工作", "知识", "理解", "知道", "觉得",
    "可以", "能够", "应该", "必须", "喜欢", "希望", "喜欢", "看见", "听到", "说话",
    "朋友", "家人", "老师", "学生", "孩子", "父亲", "母亲", "大家", "社会", "国家",
    "地方", "东西", "事情", "东西", "方面", "情况", "结果", "原因", "目标", "计划",
    "测试", "长按", "手势", "光标", "水滴", "状态", "切换", "字号", "重新", "分页",
    "覆盖", "对应", "精准", "持久", "保存", "删除", "确认", "取消", "搜索", "查找",
    "显示", "隐藏", "颜色", "背景", "前景", "夜间", "护眼", "羊皮纸", "纸张", "渲染",
    "引擎", "系统", "应用", "功能", "界面", "交互", "触摸", "拖动", "滑动", "点击",
];

fn cjk_lexicon() -> &'static HashSet<&'static str> {
    static LEXICON: OnceLock<HashSet<&'static str>> = OnceLock::new();
    LEXICON.get_or_init(|| COMMON_CJK_WORDS.iter().copied().collect())
}

fn is_cjk_word_char(ch: char) -> bool {
    is_cjk_ideograph(ch) || (is_cjk(ch) && !is_fullwidth_punctuation(ch))
}

fn is_latin_word_char(ch: char) -> bool {
    !is_cjk(ch) && (ch.is_alphanumeric() || ch == '_' || ch == '\'' || ch == '-')
}

/// Segments a CJK run into (start, end) character index ranges using forward
/// maximum matching against the built-in common-word lexicon.
pub fn segment_cjk_run(run: &[char]) -> Vec<(usize, usize)> {
    let lexicon = cjk_lexicon();
    let mut segments = Vec::new();
    let mut pos = 0;
    while pos < run.len() {
        if !is_cjk_word_char(run[pos]) {
            pos += 1;
            continue;
        }
        let max_len = (run.len() - pos).min(MAX_CJK_WORD_LEN);
        let mut matched = None;
        if max_len >= 2 {
            for len in (2..=max_len).rev() {
                let candidate: String = run[pos..pos + len].iter().collect();
                if lexicon.contains(candidate.as_str()) {
                    matched = Some(len);
                    break;
                }
            }
        }
        let len = matched.unwrap_or(1);
        segments.push((pos, pos + len));
        pos += len;
    }
    segments
}

/// Ordered character range in chapter character offsets (end exclusive).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SelectionRange {
    pub start_offset: u64,
    pub end_offset: u64,
}

impl SelectionRange {
    pub fn new(start_offset: u64, end_offset: u64) -> Self {
        if start_offset <= end_offset {
            Self {
                start_offset,
                end_offset,
            }
        } else {
            Self {
                start_offset: end_offset,
                end_offset: start_offset,
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.end_offset <= self.start_offset
    }

    pub fn len(&self) -> u64 {
        self.end_offset.saturating_sub(self.start_offset)
    }

    pub fn contains(&self, offset: u64) -> bool {
        offset >= self.start_offset && offset < self.end_offset
    }
}

/// One glyph hit box positioned in absolute page pixel coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct GlyphHitBox {
    pub char_offset: u64,
    pub ch: char,
    pub rect: Rect,
    pub line_index: usize,
    pub glyph_index: usize,
    pub font_size: f32,
}

/// Per-line bucket of glyph hit boxes. Lines are sorted by page Y coordinate
/// and glyphs within a line are sorted by X coordinate so hit testing can use
/// binary search on both axes.
#[derive(Debug, Clone, PartialEq)]
pub struct LineHitBoxes {
    pub line_index: usize,
    pub bounds: Rect,
    pub glyphs: Vec<GlyphHitBox>,
    pub char_offset_start: u64,
    pub char_offset_end: u64,
}

/// Line-level spatial index for one paginated page.
#[derive(Debug, Clone, PartialEq)]
pub struct GlyphHitBoxIndex {
    page_size: [f32; 2],
    content_origin: [f32; 2],
    chapter_index: usize,
    page_index: usize,
    lines: Vec<LineHitBoxes>,
}

fn clip_to_page(rect: Rect, page_size: [f32; 2]) -> Option<Rect> {
    let x0 = rect.x.max(0.0);
    let y0 = rect.y.max(0.0);
    let x1 = rect.right().min(page_size[0].max(1.0));
    let y1 = rect.bottom().min(page_size[1].max(1.0));
    if x1 <= x0 || y1 <= y0 {
        None
    } else {
        Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
    }
}

impl GlyphHitBoxIndex {
    // Hit boxes stay aligned with glyph advances; capsule overhang is handled
    // in `hit_test` so selection visuals keep exact character bounds.
    /// Builds the spatial index using the page layout's canonical content-box
    /// origin (the same origin used by the render pass and hit conversion).
    pub fn from_page_layout(page: &PageLayout, page_size: [f32; 2]) -> Self {
        let page_w = page_size[0].max(1.0);
        let page_h = page_size[1].max(1.0);
        // content-box origin in viewport-pane coordinates
        let padding_x = page.content_origin[0].max(0.0);
        let padding_y = page.content_origin[1].max(0.0);

        let mut lines = Vec::new();
        for (line_index, line) in page.lines.iter().enumerate() {
            if !matches!(line.kind, LayoutLineKind::Text) || line.glyphs.is_empty() {
                continue;
            }
            let top = padding_y + line.y;
            let height = line.height.max(line.font_size.max(1.0) * 1.05).max(1.0);
            let base_x = padding_x + line.x;
            let mut glyphs = Vec::with_capacity(line.glyphs.len());
            for (glyph_index, glyph) in line.glyphs.iter().enumerate() {
                // List markers are decoration prepended to the block and share
                // its first source offset, so they are excluded from the
                // selectable hit boxes.
                if glyph.is_marker {
                    continue;
                }
                let width = glyph.width.max(1.0);
                // Superscript / subscript glyphs sit on a shifted, smaller box
                // that still stays inside the line bounds.
                let shift = crate::layout::script_baseline_shift(&glyph.style, glyph.font_size.max(1.0));
                let (glyph_y, glyph_height) = if shift.abs() > 0.01 {
                    let script_height = (glyph.font_size.max(1.0) * 1.2).clamp(1.0, height);
                    let shifted = (top + shift).clamp(top, (top + height - script_height).max(top));
                    (shifted, script_height)
                } else {
                    (top, height)
                };
                glyphs.push(GlyphHitBox {
                    char_offset: glyph.char_offset,
                    ch: glyph.ch,
                    rect: Rect::new(base_x + glyph.x, glyph_y, width, glyph_height),
                    line_index,
                    glyph_index,
                    font_size: glyph.font_size.max(1.0),
                });
            }
            let last_right = glyphs
                .iter()
                .map(|glyph| glyph.rect.right())
                .fold(base_x, f32::max);
            let bounds_width = line.width.max(last_right - base_x).max(1.0);
            lines.push(LineHitBoxes {
                line_index,
                bounds: Rect::new(base_x, top, bounds_width, height),
                glyphs,
                char_offset_start: line.char_offset_start,
                char_offset_end: line.char_offset_end,
            });
        }
        lines.sort_by(|a, b| {
            a.bounds
                .y
                .partial_cmp(&b.bounds.y)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Self {
            page_size: [page_w, page_h],
            content_origin: [padding_x, padding_y],
            chapter_index: page.chapter_index,
            page_index: page.page_index,
            lines,
        }
    }

    pub fn page_size(&self) -> [f32; 2] {
        self.page_size
    }

    pub fn content_origin(&self) -> [f32; 2] {
        self.content_origin
    }

    pub fn chapter_index(&self) -> usize {
        self.chapter_index
    }

    pub fn page_index(&self) -> usize {
        self.page_index
    }

    pub fn lines(&self) -> &[LineHitBoxes] {
        &self.lines
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    fn line_index_containing_y(&self, y: f32) -> Option<usize> {
        if self.lines.is_empty() {
            return None;
        }
        let idx = self.lines.partition_point(|line| line.bounds.y <= y);
        let mut cursor = idx;
        let mut checked = 0;
        while cursor > 0 && checked < 4 {
            cursor -= 1;
            checked += 1;
            let line = &self.lines[cursor];
            if y >= line.bounds.y && y <= line.bounds.bottom() {
                return Some(cursor);
            }
        }
        None
    }

    fn nearest_line_index(&self, y: f32) -> Option<usize> {
        if self.lines.is_empty() {
            return None;
        }
        let idx = self.lines.partition_point(|line| line.bounds.y <= y);
        let mut best: Option<(usize, f32)> = None;
        for candidate in [
            idx.checked_sub(1),
            if idx < self.lines.len() { Some(idx) } else { None },
        ]
        .into_iter()
        .flatten()
        {
            let line = &self.lines[candidate];
            let distance = if y < line.bounds.y {
                line.bounds.y - y
            } else if y > line.bounds.bottom() {
                y - line.bounds.bottom()
            } else {
                0.0
            };
            if best.map_or(true, |(_, best_distance)| distance < best_distance) {
                best = Some((candidate, distance));
            }
        }
        best.map(|(index, _)| index)
    }

    /// Exact hit test at page coordinates.
    pub fn hit_test(&self, x: f32, y: f32) -> Option<&GlyphHitBox> {
        let line_idx = self.line_index_containing_y(y)?;
        let line = &self.lines[line_idx];
        let gidx = line.glyphs.partition_point(|glyph| glyph.rect.x <= x);
        if gidx > 0 {
            let candidate = &line.glyphs[gidx - 1];
            if candidate.rect.contains(x, y) {
                return Some(candidate);
            }
        }
        if gidx < line.glyphs.len() {
            let candidate = &line.glyphs[gidx];
            if candidate.rect.contains(x, y) {
                return Some(candidate);
            }
        }
        // Inline-code capsules overhang their glyphs slightly; include that
        // small horizontal padding in hit testing without changing glyph
        // boxes or character offsets.
        const CAPSULE_OVERHANG: f32 = 2.0;
        for offset in [gidx.checked_sub(1), Some(gidx)].into_iter().flatten() {
            let Some(candidate) = line.glyphs.get(offset) else {
                continue;
            };
            let expanded = Rect::new(
                candidate.rect.x - CAPSULE_OVERHANG,
                candidate.rect.y,
                candidate.rect.width + CAPSULE_OVERHANG * 2.0,
                candidate.rect.height,
            );
            if expanded.contains(x, y) {
                return Some(candidate);
            }
        }
        None
    }

    /// Hit test allowing a touch tolerance around glyph boxes.
    pub fn hit_test_tolerant(&self, x: f32, y: f32, tolerance: f32) -> Option<&GlyphHitBox> {
        if let Some(hit) = self.hit_test(x, y) {
            return Some(hit);
        }
        let tolerance = tolerance.max(0.0);
        let line_idx = self.nearest_line_index(y)?;
        let line = &self.lines[line_idx];
        if line.glyphs.is_empty() {
            return None;
        }
        let gidx = line.glyphs.partition_point(|glyph| glyph.rect.x <= x);
        let start = gidx.saturating_sub(2);
        let end = (gidx + 2).min(line.glyphs.len());
        for glyph in &line.glyphs[start..end] {
            let expanded = Rect::new(
                glyph.rect.x - tolerance,
                glyph.rect.y - tolerance,
                glyph.rect.width + tolerance * 2.0,
                glyph.rect.height + tolerance * 2.0,
            );
            if expanded.contains(x, y) {
                return Some(glyph);
            }
        }
        None
    }

    pub fn glyph_at_offset(&self, char_offset: u64) -> Option<&GlyphHitBox> {
        for line in &self.lines {
            if char_offset < line.char_offset_start || char_offset >= line.char_offset_end {
                continue;
            }
            if let Ok(index) = line
                .glyphs
                .binary_search_by_key(&char_offset, |glyph| glyph.char_offset)
            {
                return Some(&line.glyphs[index]);
            }
        }
        for line in &self.lines {
            if let Some(glyph) = line
                .glyphs
                .iter()
                .find(|glyph| glyph.char_offset == char_offset)
            {
                return Some(glyph);
            }
        }
        None
    }

    pub fn line_for_offset(&self, char_offset: u64) -> Option<&LineHitBoxes> {
        for line in &self.lines {
            if char_offset < line.char_offset_start || char_offset >= line.char_offset_end {
                continue;
            }
            if line
                .glyphs
                .iter()
                .any(|glyph| glyph.char_offset == char_offset)
            {
                return Some(line);
            }
        }
        None
    }

    /// Returns the glyph whose horizontal center is closest to (x, y).
    pub fn nearest_offset(&self, x: f32, y: f32) -> Option<u64> {
        let line_idx = self.nearest_line_index(y)?;
        let line = &self.lines[line_idx];
        if line.glyphs.is_empty() {
            return None;
        }
        let idx = line
            .glyphs
            .partition_point(|glyph| glyph.rect.x + glyph.rect.width * 0.5 <= x);
        let mut best: Option<(u64, f32)> = None;
        for candidate in [
            idx.checked_sub(1),
            if idx < line.glyphs.len() { Some(idx) } else { None },
        ]
        .into_iter()
        .flatten()
        {
            let glyph = &line.glyphs[candidate];
            let distance = if x < glyph.rect.x {
                glyph.rect.x - x
            } else if x > glyph.rect.right() {
                x - glyph.rect.right()
            } else {
                0.0
            };
            if best.map_or(true, |(_, best_distance)| distance < best_distance) {
                best = Some((glyph.char_offset, distance));
            }
        }
        best.map(|(offset, _)| offset)
    }

    fn line_word_range(&self, line: &LineHitBoxes, glyph_pos: usize) -> Option<SelectionRange> {
        let glyph = line.glyphs.get(glyph_pos)?;
        let ch = glyph.ch;
        if ch.is_whitespace() {
            return None;
        }
        if is_cjk_word_char(ch) {
            let mut start = glyph_pos;
            while start > 0
                && is_cjk_word_char(line.glyphs[start - 1].ch)
                && line.glyphs[start - 1].char_offset + 1 == line.glyphs[start].char_offset
            {
                start -= 1;
            }
            let mut end = glyph_pos + 1;
            while end < line.glyphs.len()
                && is_cjk_word_char(line.glyphs[end].ch)
                && line.glyphs[end - 1].char_offset + 1 == line.glyphs[end].char_offset
            {
                end += 1;
            }
            if is_cjk_ideograph(ch) {
                let chars: Vec<char> = line.glyphs[start..end]
                    .iter()
                    .map(|glyph| glyph.ch)
                    .collect();
                let relative = glyph_pos - start;
                for (segment_start, segment_end) in segment_cjk_run(&chars) {
                    if relative >= segment_start && relative < segment_end {
                        return Some(SelectionRange::new(
                            line.glyphs[start + segment_start].char_offset,
                            line.glyphs[start + segment_end - 1].char_offset + 1,
                        ));
                    }
                }
            }
            return Some(SelectionRange::new(
                line.glyphs[start].char_offset,
                line.glyphs[end - 1].char_offset + 1,
            ));
        }
        if is_latin_word_char(ch) {
            let mut start = glyph_pos;
            while start > 0
                && is_latin_word_char(line.glyphs[start - 1].ch)
                && line.glyphs[start - 1].char_offset + 1 == line.glyphs[start].char_offset
            {
                start -= 1;
            }
            let mut end = glyph_pos + 1;
            while end < line.glyphs.len()
                && is_latin_word_char(line.glyphs[end].ch)
                && line.glyphs[end - 1].char_offset + 1 == line.glyphs[end].char_offset
            {
                end += 1;
            }
            return Some(SelectionRange::new(
                line.glyphs[start].char_offset,
                line.glyphs[end - 1].char_offset + 1,
            ));
        }
        Some(SelectionRange::new(glyph.char_offset, glyph.char_offset + 1))
    }

    /// Selects a word containing the given chapter character offset.
    pub fn word_range_at_offset(&self, char_offset: u64) -> Option<SelectionRange> {
        let line = self.line_for_offset(char_offset)?;
        let glyph_pos = line
            .glyphs
            .iter()
            .position(|glyph| glyph.char_offset == char_offset)?;
        self.line_word_range(line, glyph_pos)
    }

    /// Long-press word lookup at page coordinates with touch tolerance.
    pub fn word_range_at_point(
        &self,
        x: f32,
        y: f32,
        tolerance: f32,
    ) -> Option<SelectionRange> {
        let glyph = self.hit_test_tolerant(x, y, tolerance)?;
        self.word_range_at_offset(glyph.char_offset)
    }

    /// Selection highlight rects for a range, split and merged per line using
    /// the same vertical proportions as the render pass highlight overlay.
    pub fn selection_rects(&self, range: SelectionRange) -> Vec<Rect> {
        if range.is_empty() {
            return Vec::new();
        }
        let mut rects = Vec::new();
        for line in &self.lines {
            let mut run_start: Option<f32> = None;
            let mut run_end = 0.0f32;
            let mut flush = |start: f32, end: f32| {
                let y = line.bounds.y + line.bounds.height * 0.08;
                let height = (line.bounds.height * 0.84).max(1.0);
                let rect = Rect::new(start, y, (end - start).max(1.0), height);
                if let Some(clipped) = clip_to_page(rect, self.page_size) {
                    rects.push(clipped);
                }
            };
            for glyph in &line.glyphs {
                if range.contains(glyph.char_offset) {
                    let gx0 = glyph.rect.x;
                    let gx1 = glyph.rect.right();
                    match run_start {
                        Some(_) => {
                            if gx1 > run_end {
                                run_end = gx1;
                            }
                        }
                        None => {
                            run_start = Some(gx0);
                            run_end = gx1;
                        }
                    }
                } else if let Some(start) = run_start.take() {
                    flush(start, run_end);
                }
            }
            if let Some(start) = run_start.take() {
                flush(start, run_end);
            }
        }
        rects
    }

    pub fn glyphs_in_range(&self, range: SelectionRange) -> Vec<&GlyphHitBox> {
        let mut glyphs = Vec::new();
        for line in &self.lines {
            for glyph in &line.glyphs {
                if range.contains(glyph.char_offset) {
                    glyphs.push(glyph);
                }
            }
        }
        glyphs
    }

    pub fn text_in_range(&self, range: SelectionRange) -> String {
        self.glyphs_in_range(range)
            .into_iter()
            .map(|glyph| glyph.ch)
            .collect()
    }

    /// Text of all lines intersecting the selection. Wrapped lines within the
    /// same paragraph are joined directly; paragraph gaps become newlines.
    pub fn paragraph_text_for_range(&self, range: SelectionRange) -> String {
        let mut lines = Vec::new();
        for line in &self.lines {
            if line
                .glyphs
                .iter()
                .any(|glyph| range.contains(glyph.char_offset))
            {
                lines.push(line);
            }
        }
        let mut out = String::new();
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                let previous = lines[index - 1];
                let gap = line.bounds.y - previous.bounds.bottom();
                if gap > previous.bounds.height * 0.15 {
                    out.push('\n');
                }
            }
            for glyph in &line.glyphs {
                out.push(glyph.ch);
            }
        }
        out
    }

    pub fn range_bounds(&self, range: SelectionRange) -> Option<Rect> {
        let mut bounds: Option<Rect> = None;
        for rect in self.selection_rects(range) {
            bounds = Some(match bounds {
                None => rect,
                Some(current) => {
                    let x0 = current.x.min(rect.x);
                    let y0 = current.y.min(rect.y);
                    let x1 = current.right().max(rect.right());
                    let y1 = current.bottom().max(rect.bottom());
                    Rect::new(x0, y0, x1 - x0, y1 - y0)
                }
            });
        }
        bounds
    }

    fn handles_for_range(
        &self,
        range: SelectionRange,
        radius: f32,
        tip_length: f32,
    ) -> Option<[SelectionHandle; 2]> {
        let glyphs = self.glyphs_in_range(range);
        let first = glyphs.first()?;
        let last = glyphs.last()?;
        let start_anchor = [first.rect.x, first.rect.bottom()];
        let end_anchor = [last.rect.right(), last.rect.bottom()];
        let make = |kind: HandleKind, anchor: [f32; 2]| SelectionHandle {
            kind,
            anchor,
            center: [anchor[0], anchor[1] + tip_length + radius],
            radius,
            tip_length,
        };
        Some([
            make(HandleKind::Start, start_anchor),
            make(HandleKind::End, end_anchor),
        ])
    }
}

/// Touch state machine states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SelectionState {
    #[default]
    Idle,
    LongPressWordSelected,
    DraggingHandle,
    MenuActive,
}

impl SelectionState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::LongPressWordSelected => "LongPressWordSelected",
            Self::DraggingHandle => "DraggingHandle",
            Self::MenuActive => "MenuActive",
        }
    }
}

/// Which boundary handle is being dragged or rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandleKind {
    Start,
    End,
}

/// Water-drop handle anchored at a selection boundary.
#[derive(Debug, Clone, PartialEq)]
pub struct SelectionHandle {
    pub kind: HandleKind,
    /// Tip touching the text selection boundary in page pixels.
    pub anchor: [f32; 2],
    /// Center of the circular bulb below the tip.
    pub center: [f32; 2],
    pub radius: f32,
    /// Distance from tip to the top of the circular bulb.
    pub tip_length: f32,
}

impl SelectionHandle {
    /// Distance from the tip to the bulb center.
    pub fn tip_to_center(&self) -> f32 {
        self.tip_length + self.radius
    }

    /// Closed teardrop outline points (starting at the tip, followed by the
    /// bulb arc). Useful for Canvas/GPU rendering and geometry tests.
    pub fn outline(&self, segments: u32) -> Vec<[f32; 2]> {
        let segments = segments.max(4);
        let radius = self.radius.max(0.5);
        let distance = self.tip_to_center().max(radius + 0.01);
        let tip_angle = (self.anchor[1] - self.center[1]).atan2(self.anchor[0] - self.center[0]);
        let beta = (radius / distance).clamp(-1.0, 1.0).acos();
        let start_angle = tip_angle + beta;
        let sweep = std::f32::consts::TAU - 2.0 * beta;
        let mut points = Vec::with_capacity(segments as usize + 2);
        points.push(self.anchor);
        for index in 0..=segments {
            let t = index as f32 / segments as f32;
            let angle = start_angle + sweep * t;
            points.push([
                self.center[0] + angle.cos() * radius,
                self.center[1] + angle.sin() * radius,
            ]);
        }
        points
    }

    /// Hit test with optional extra touch padding around the capsule joining
    /// the tip and the bulb center.
    pub fn contains(&self, x: f32, y: f32, padding: f32) -> bool {
        let padding = padding.max(0.0);
        let radius = self.radius.max(0.5);
        let dx = x - self.center[0];
        let dy = y - self.center[1];
        if dx * dx + dy * dy <= (radius + padding) * (radius + padding) {
            return true;
        }
        let ax = self.anchor[0];
        let ay = self.anchor[1];
        let abx = self.center[0] - ax;
        let aby = self.center[1] - ay;
        let length_sq = abx * abx + aby * aby;
        if length_sq <= 0.0001 {
            return false;
        }
        let t = (((x - ax) * abx + (y - ay) * aby) / length_sq).clamp(0.0, 1.0);
        let px = ax + abx * t;
        let py = ay + aby * t;
        let ex = x - px;
        let ey = y - py;
        let capsule_radius = radius * 0.65 + padding;
        ex * ex + ey * ey <= capsule_radius * capsule_radius
    }
}

/// Selection payload matching UniFFI TextSelectionDto (minus book_id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaderTextSelection {
    pub chapter_index: u32,
    pub start_char_offset: u32,
    pub end_char_offset: u32,
    pub selected_text: String,
    pub paragraph_text: String,
}

/// Visual description of the selection overlay for rendering.
#[derive(Debug, Clone, PartialEq)]
pub struct SelectionVisual {
    pub state: SelectionState,
    pub range: Option<SelectionRange>,
    pub highlight_rects: Vec<Rect>,
    pub handles: Option<[SelectionHandle; 2]>,
    pub menu_anchor: Option<[f32; 2]>,
    pub menu_visible: bool,
}

/// Stateful selection controller driving one page index.
#[derive(Debug, Clone)]
pub struct SelectionController {
    index: GlyphHitBoxIndex,
    state: SelectionState,
    range: Option<SelectionRange>,
    active_handle: Option<HandleKind>,
    press_point: Option<[f32; 2]>,
    handle_radius: f32,
    handle_tip_length: f32,
    handle_hit_padding: f32,
    drag_slop: f32,
}

impl SelectionController {
    pub fn new(index: GlyphHitBoxIndex) -> Self {
        Self {
            index,
            state: SelectionState::Idle,
            range: None,
            active_handle: None,
            press_point: None,
            handle_radius: DEFAULT_HANDLE_RADIUS,
            handle_tip_length: DEFAULT_HANDLE_TIP_LENGTH,
            handle_hit_padding: DEFAULT_HANDLE_HIT_PADDING,
            drag_slop: DEFAULT_DRAG_SLOP,
        }
    }

    pub fn with_handle_metrics(mut self, radius: f32, tip_length: f32, hit_padding: f32) -> Self {
        self.handle_radius = radius.max(2.0);
        self.handle_tip_length = tip_length.max(1.0);
        self.handle_hit_padding = hit_padding.max(0.0);
        self
    }

    pub fn with_drag_slop(mut self, drag_slop: f32) -> Self {
        self.drag_slop = drag_slop.max(0.0);
        self
    }

    pub fn index(&self) -> &GlyphHitBoxIndex {
        &self.index
    }

    /// Loads a new page index and resets the selection to Idle.
    pub fn load_page(&mut self, index: GlyphHitBoxIndex) {
        self.index = index;
        self.dismiss();
    }

    pub fn state(&self) -> SelectionState {
        self.state
    }

    pub fn range(&self) -> Option<SelectionRange> {
        self.range
    }

    pub fn active_handle(&self) -> Option<HandleKind> {
        self.active_handle
    }

    pub fn handles(&self) -> Option<[SelectionHandle; 2]> {
        let range = self.range?;
        if range.is_empty() {
            return None;
        }
        self.index
            .handles_for_range(range, self.handle_radius, self.handle_tip_length)
    }

    pub fn visual(&self) -> SelectionVisual {
        let Some(range) = self.range else {
            return SelectionVisual {
                state: self.state,
                range: None,
                highlight_rects: Vec::new(),
                handles: None,
                menu_anchor: None,
                menu_visible: false,
            };
        };
        let highlight_rects = self.index.selection_rects(range);
        let handles = if self.state == SelectionState::Idle {
            None
        } else {
            self.handles()
        };
        let menu_anchor = self.index.range_bounds(range).map(|bounds| {
            [
                bounds.x + bounds.width * 0.5,
                bounds.y,
            ]
        });
        SelectionVisual {
            state: self.state,
            range: Some(range),
            highlight_rects,
            handles,
            menu_anchor,
            menu_visible: self.state == SelectionState::MenuActive,
        }
    }

    pub fn to_text_selection(&self) -> Option<ReaderTextSelection> {
        if self.state == SelectionState::Idle {
            return None;
        }
        let range = self.range?;
        if range.is_empty() {
            return None;
        }
        let selected_text = self.index.text_in_range(range);
        if selected_text.is_empty() {
            return None;
        }
        let paragraph_text = self.index.paragraph_text_for_range(range);
        Some(ReaderTextSelection {
            chapter_index: self.index.chapter_index.min(u32::MAX as usize) as u32,
            start_char_offset: range.start_offset.min(u32::MAX as u64) as u32,
            end_char_offset: range.end_offset.min(u32::MAX as u64) as u32,
            selected_text,
            paragraph_text,
        })
    }

    /// Long press selects the word under the pointer.
    pub fn on_long_press(&mut self, x: f32, y: f32) -> SelectionState {
        let range = self
            .index
            .word_range_at_point(x, y, self.handle_hit_padding);
        match range {
            Some(range) if !range.is_empty() => {
                self.range = Some(range);
                self.state = SelectionState::LongPressWordSelected;
                self.active_handle = None;
                self.press_point = Some([x, y]);
            }
            _ => {
                self.dismiss();
            }
        }
        self.state
    }

    fn handle_at(&self, x: f32, y: f32) -> Option<HandleKind> {
        let handles = self.handles()?;
        handles
            .iter()
            .find(|handle| handle.contains(x, y, self.handle_hit_padding))
            .map(|handle| handle.kind)
    }

    /// Touch down: grabs a handle if hit, dismisses a menu on outside taps.
    pub fn on_touch_down(&mut self, x: f32, y: f32) -> SelectionState {
        match self.state {
            SelectionState::Idle => {}
            SelectionState::LongPressWordSelected
            | SelectionState::DraggingHandle
            | SelectionState::MenuActive => {
                if let Some(kind) = self.handle_at(x, y) {
                    self.active_handle = Some(kind);
                    self.state = SelectionState::DraggingHandle;
                    self.press_point = Some([x, y]);
                    return self.state;
                }
                if self.state == SelectionState::MenuActive {
                    let inside = self
                        .index
                        .range_bounds(self.range.unwrap_or(SelectionRange::new(0, 0)))
                        .is_some_and(|bounds| bounds.contains(x, y));
                    if !inside {
                        self.dismiss();
                    }
                }
            }
        }
        self.state
    }

    fn apply_drag(&mut self, kind: HandleKind, x: f32, y: f32) {
        let Some(range) = self.range else {
            return;
        };
        let Some(offset) = self.index.nearest_offset(x, y) else {
            return;
        };
        match kind {
            HandleKind::Start => {
                let max_start = range.end_offset.saturating_sub(1);
                let new_start = offset.min(max_start);
                self.range = Some(SelectionRange::new(new_start, range.end_offset));
            }
            HandleKind::End => {
                let min_end = range.start_offset.saturating_add(1);
                let new_end = offset.saturating_add(1).max(min_end);
                self.range = Some(SelectionRange::new(range.start_offset, new_end));
            }
        }
    }

    /// Touch move: drags active handle or starts dragging from a fresh word.
    pub fn on_touch_move(&mut self, x: f32, y: f32) -> SelectionState {
        match self.state {
            SelectionState::DraggingHandle => {
                if let Some(kind) = self.active_handle {
                    self.apply_drag(kind, x, y);
                }
            }
            SelectionState::LongPressWordSelected => {
                let moved = self.press_point.map_or(false, |start| {
                    let dx = x - start[0];
                    let dy = y - start[1];
                    dx * dx + dy * dy > self.drag_slop * self.drag_slop
                });
                if moved {
                    if let Some(handles) = self.handles() {
                        let midpoint = (handles[0].anchor[0] + handles[1].anchor[0]) * 0.5;
                        let kind = if x >= midpoint {
                            HandleKind::End
                        } else {
                            HandleKind::Start
                        };
                        self.active_handle = Some(kind);
                        self.state = SelectionState::DraggingHandle;
                        self.apply_drag(kind, x, y);
                    }
                }
            }
            SelectionState::Idle | SelectionState::MenuActive => {}
        }
        self.state
    }

    /// Touch up: dragging opens the action menu; a long-press release also
    /// transitions directly to MenuActive.
    pub fn on_touch_up(&mut self, x: f32, y: f32) -> SelectionState {
        match self.state {
            SelectionState::DraggingHandle => {
                if let Some(kind) = self.active_handle {
                    self.apply_drag(kind, x, y);
                }
                self.active_handle = None;
                self.press_point = None;
                self.state = if self.range.is_some_and(|range| !range.is_empty()) {
                    SelectionState::MenuActive
                } else {
                    SelectionState::Idle
                };
            }
            SelectionState::LongPressWordSelected => {
                self.press_point = None;
                self.state = SelectionState::MenuActive;
            }
            SelectionState::Idle | SelectionState::MenuActive => {}
        }
        self.state
    }

    pub fn begin_handle_drag(&mut self, kind: HandleKind) -> SelectionState {
        if self.range.is_some_and(|range| !range.is_empty()) {
            self.active_handle = Some(kind);
            self.state = SelectionState::DraggingHandle;
        }
        self.state
    }

    pub fn drag_handle_to(&mut self, kind: HandleKind, x: f32, y: f32) -> SelectionState {
        if self.range.is_some_and(|range| !range.is_empty()) {
            self.active_handle = Some(kind);
            self.state = SelectionState::DraggingHandle;
            self.apply_drag(kind, x, y);
        }
        self.state
    }

    pub fn end_handle_drag(&mut self) -> SelectionState {
        if self.state == SelectionState::DraggingHandle {
            self.active_handle = None;
            self.state = if self.range.is_some_and(|range| !range.is_empty()) {
                SelectionState::MenuActive
            } else {
                SelectionState::Idle
            };
        }
        self.state
    }

    pub fn open_menu(&mut self) -> SelectionState {
        if self.range.is_some_and(|range| !range.is_empty()) {
            self.state = SelectionState::MenuActive;
        } else {
            self.state = SelectionState::Idle;
        }
        self.state
    }

    /// Selects an explicit chapter range (used when restoring saved notes or
    /// programmatically selecting text after search).
    pub fn select_range(&mut self, range: SelectionRange) -> SelectionState {
        if range.is_empty() {
            self.dismiss();
            return self.state;
        }
        self.range = Some(range);
        if self.state == SelectionState::Idle {
            self.state = SelectionState::LongPressWordSelected;
        }
        self.state
    }

    pub fn dismiss(&mut self) -> SelectionState {
        self.state = SelectionState::Idle;
        self.range = None;
        self.active_handle = None;
        self.press_point = None;
        self.state
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{
        paginate_chapter, LayoutConfig, LayoutGlyph, LayoutLine, LayoutLineKind, PageLayout,
        TextMeasurer,
    };
    use crate::render_pass::{
        build_page_plan, HighlightRange, PageContent, ReaderTheme, WavyUnderlineRange,
    };
    use crate::sanitizer::{SemanticBlock, TextSpan, TextStyle};

    fn glyph(ch: char, offset: u64, x: f32, width: f32) -> LayoutGlyph {
        LayoutGlyph {
            ch,
            char_offset: offset,
            is_marker: false,
            x,
            width,
            style: TextStyle::default(),
            font_size: 18.0,
        }
    }

    fn sample_layout() -> PageLayout {
        let line1 = LayoutLine {
            kind: LayoutLineKind::Text,
            glyphs: vec![
                glyph('你', 0, 0.0, 18.0),
                glyph('好', 1, 18.0, 18.0),
                glyph('世', 2, 36.0, 18.0),
                glyph('界', 3, 54.0, 18.0),
            ],
            x: 0.0,
            y: 0.0,
            width: 72.0,
            height: 28.8,
            font_size: 18.0,
            char_offset_start: 0,
            char_offset_end: 4,
            code_line_number: None,
            code_overflow: false,
        };
        let line2 = LayoutLine {
            kind: LayoutLineKind::Text,
            glyphs: vec![
                glyph('阅', 4, 0.0, 18.0),
                glyph('读', 5, 18.0, 18.0),
                glyph('笔', 6, 36.0, 18.0),
                glyph('记', 7, 54.0, 18.0),
            ],
            x: 12.0,
            y: 28.8,
            width: 72.0,
            height: 28.8,
            font_size: 18.0,
            char_offset_start: 4,
            char_offset_end: 8,
            code_line_number: None,
            code_overflow: false,
        };
        PageLayout {
            chapter_index: 2,
            page_index: 7,
            char_offset_start: 0,
            char_offset_end: 8,
            width: 312.0,
            height: 576.0,
            content_origin: [24.0, 32.0],
            lines: vec![line1, line2],
            block_boxes: Vec::new(),
        }
    }

    fn sample_index() -> GlyphHitBoxIndex {
        GlyphHitBoxIndex::from_page_layout(&sample_layout(), [360.0, 640.0])
    }

    #[test]
    fn spatial_index_hits_glyphs_and_maps_page_coordinates() {
        let index = sample_index();
        assert_eq!(index.lines().len(), 2);
        assert_eq!(index.content_origin(), [24.0, 32.0]);
        assert_eq!(index.chapter_index(), 2);
        assert_eq!(index.page_index(), 7);

        // Line 1 starts at padding_x 24, padding_y 32.
        let hit = index.hit_test(24.0 + 5.0, 32.0 + 10.0).unwrap();
        assert_eq!(hit.ch, '你');
        assert_eq!(hit.char_offset, 0);
        assert_eq!(hit.line_index, 0);

        // Line 2 has line.x = 12 indent added on top of padding.
        let hit = index.hit_test(24.0 + 12.0 + 20.0, 32.0 + 28.8 + 6.0).unwrap();
        assert_eq!(hit.ch, '读');
        assert_eq!(hit.char_offset, 5);
        assert_eq!(hit.line_index, 1);

        assert!(index.hit_test(0.0, 0.0).is_none());
        let tolerant = index.hit_test_tolerant(24.0 - 5.0, 32.0 + 10.0, 8.0).unwrap();
        assert_eq!(tolerant.ch, '你');

        assert_eq!(index.glyph_at_offset(6).unwrap().ch, '笔');
        assert_eq!(index.line_for_offset(6).unwrap().line_index, 1);
        assert_eq!(index.nearest_offset(359.0, 639.0), Some(7));
        assert_eq!(index.nearest_offset(24.0 + 12.0 + 1.0, 32.0 + 28.8 + 1.0), Some(4));

        // Range [1, 6) covers 好世界 on line 1 and 阅读 on line 2.
        let rects = index.selection_rects(SelectionRange::new(1, 6));
        assert_eq!(rects.len(), 2);
        assert!((rects[0].x - (24.0 + 18.0)).abs() < 0.01);
        assert!((rects[0].width - 54.0).abs() < 0.01);
        assert!((rects[1].x - (24.0 + 12.0)).abs() < 0.01);
        assert!((rects[1].width - 36.0).abs() < 0.01);
        assert_eq!(index.text_in_range(SelectionRange::new(1, 6)), "好世界阅读");
        assert_eq!(
            index.paragraph_text_for_range(SelectionRange::new(1, 6)),
            "你好世界阅读笔记"
        );
        assert!(index.text_in_range(SelectionRange::new(4, 4)).is_empty());
    }

    #[test]
    fn cjk_segmentation_and_long_press_select_words() {
        let segments = segment_cjk_run(&['你', '好', '世', '界']);
        assert_eq!(segments, vec![(0, 2), (2, 4)]);
        let segments = segment_cjk_run(&['图', '书', '馆', '里']);
        assert_eq!(segments, vec![(0, 3), (3, 4)]);
        assert_eq!(segment_cjk_run(&['测', '试']), vec![(0, 2)]);

        let index = sample_index();
        assert_eq!(
            index.word_range_at_offset(1),
            Some(SelectionRange::new(0, 2))
        );
        assert_eq!(
            index.word_range_at_offset(2),
            Some(SelectionRange::new(2, 4))
        );
        assert_eq!(
            index.word_range_at_offset(5),
            Some(SelectionRange::new(4, 6))
        );
        // Point-based selection uses the same spatial index.
        assert_eq!(
            index.word_range_at_point(24.0 + 60.0, 32.0 + 10.0, 4.0),
            Some(SelectionRange::new(2, 4))
        );

        // Latin words and punctuation.
        let mut layout = sample_layout();
        layout.lines[1].glyphs = vec![
            glyph('A', 4, 0.0, 10.0),
            glyph('B', 5, 10.0, 10.0),
            glyph('C', 6, 20.0, 10.0),
            glyph('，', 7, 30.0, 18.0),
        ];
        let index = GlyphHitBoxIndex::from_page_layout(&layout, [360.0, 640.0]);
        assert_eq!(
            index.word_range_at_offset(5),
            Some(SelectionRange::new(4, 7))
        );
        assert_eq!(
            index.word_range_at_offset(7),
            Some(SelectionRange::new(7, 8))
        );
    }

    #[test]
    fn state_machine_transitions_through_handle_drag_to_menu() {
        let index = sample_index();
        let mut controller = SelectionController::new(index);
        assert_eq!(controller.state(), SelectionState::Idle);
        assert!(!controller.visual().menu_visible);

        // Idle touch does not select.
        assert_eq!(controller.on_touch_down(24.0, 32.0), SelectionState::Idle);
        assert!(controller.range().is_none());

        // Long press on 好 selects the word 你好.
        assert_eq!(
            controller.on_long_press(24.0 + 24.0, 32.0 + 10.0),
            SelectionState::LongPressWordSelected
        );
        assert_eq!(controller.range(), Some(SelectionRange::new(0, 2)));
        let visual = controller.visual();
        assert_eq!(visual.state, SelectionState::LongPressWordSelected);
        assert_eq!(visual.highlight_rects.len(), 1);
        assert!(!visual.menu_visible);
        let handles = controller.handles().unwrap();
        assert_eq!(handles[0].kind, HandleKind::Start);
        assert_eq!(handles[1].kind, HandleKind::End);
        assert!((handles[0].anchor[0] - 24.0).abs() < 0.01);
        assert!((handles[1].anchor[0] - (24.0 + 36.0)).abs() < 0.01);
        assert!(handles[0].center[1] > handles[0].anchor[1]);

        // Touch down on the End handle enters DraggingHandle.
        let end_handle = handles[1].clone();
        assert_eq!(
            controller.on_touch_down(end_handle.center[0], end_handle.center[1]),
            SelectionState::DraggingHandle
        );
        assert_eq!(controller.active_handle(), Some(HandleKind::End));

        // Drag to 记 (offset 7) extends end to 8.
        assert_eq!(
            controller.on_touch_move(24.0 + 12.0 + 65.0, 32.0 + 28.8 + 10.0),
            SelectionState::DraggingHandle
        );
        assert_eq!(controller.range(), Some(SelectionRange::new(0, 8)));

        // Release opens the action menu.
        assert_eq!(
            controller.on_touch_up(24.0 + 12.0 + 65.0, 32.0 + 28.8 + 10.0),
            SelectionState::MenuActive
        );
        assert!(controller.visual().menu_visible);
        assert_eq!(controller.active_handle(), None);

        let selection = controller.to_text_selection().unwrap();
        assert_eq!(selection.chapter_index, 2);
        assert_eq!(selection.start_char_offset, 0);
        assert_eq!(selection.end_char_offset, 8);
        assert_eq!(selection.selected_text, "你好世界阅读笔记");

        // Dragging the Start handle updates the start boundary.
        assert_eq!(
            controller.drag_handle_to(HandleKind::Start, 24.0 + 60.0, 32.0 + 10.0),
            SelectionState::DraggingHandle
        );
        assert_eq!(controller.range(), Some(SelectionRange::new(3, 8)));
        assert_eq!(controller.end_handle_drag(), SelectionState::MenuActive);
        assert_eq!(
            controller.to_text_selection().unwrap().selected_text,
            "界阅读笔记"
        );

        // Dismiss returns to Idle.
        assert_eq!(controller.dismiss(), SelectionState::Idle);
        assert!(controller.range().is_none());
        assert!(controller.to_text_selection().is_none());
    }

    #[test]
    fn fresh_word_drag_switches_to_dragging_and_cross_line_extends() {
        let mut controller = SelectionController::new(sample_index());
        assert_eq!(
            controller.on_long_press(24.0 + 5.0, 32.0 + 5.0),
            SelectionState::LongPressWordSelected
        );
        assert_eq!(controller.range(), Some(SelectionRange::new(0, 2)));
        // Move right beyond the slop threshold extends the end handle.
        assert_eq!(
            controller.on_touch_move(24.0 + 70.0, 32.0 + 10.0),
            SelectionState::DraggingHandle
        );
        assert_eq!(controller.active_handle(), Some(HandleKind::End));
        assert_eq!(controller.range(), Some(SelectionRange::new(0, 4)));
        // Continue to line 2 and release.
        assert_eq!(
            controller.on_touch_move(24.0 + 12.0 + 20.0, 32.0 + 28.8 + 5.0),
            SelectionState::DraggingHandle
        );
        assert_eq!(controller.range(), Some(SelectionRange::new(0, 6)));
        assert_eq!(
            controller.on_touch_up(24.0 + 12.0 + 20.0, 32.0 + 28.8 + 5.0),
            SelectionState::MenuActive
        );

        // Long press on empty space resets to Idle.
        assert_eq!(
            controller.on_long_press(1.0, 1.0),
            SelectionState::Idle
        );
        assert!(controller.range().is_none());
    }

    #[test]
    fn water_drop_handles_have_closed_teardrop_outline_and_hit_area() {
        let index = sample_index();
        let mut controller = SelectionController::new(index);
        controller.select_range(SelectionRange::new(0, 4));
        let handles = controller.handles().unwrap();
        assert_eq!(handles[0].kind, HandleKind::Start);
        assert_eq!(handles[1].kind, HandleKind::End);
        for handle in &handles {
            let outline = handle.outline(16);
            assert!(outline.len() >= 18);
            assert_eq!(outline[0], handle.anchor);
            // Tip is the top-most point; bulb extends below.
            let min_y = outline
                .iter()
                .map(|point| point[1])
                .fold(f32::MAX, f32::min);
            let max_y = outline
                .iter()
                .map(|point| point[1])
                .fold(f32::MIN, f32::max);
            assert!((min_y - handle.anchor[1]).abs() < 0.01);
            assert!(max_y > handle.center[1] + handle.radius * 0.9);
            assert!(handle.contains(handle.center[0], handle.center[1], 0.0));
            assert!(handle.contains(handle.anchor[0], handle.anchor[1], 0.0));
            assert!(!handle.contains(handle.center[0] + 100.0, handle.center[1], 0.0));
        }
        // Start handle is left of end handle.
        assert!(handles[0].anchor[0] < handles[1].anchor[0]);

        // Visual menu anchor sits above the selection bounds center.
        controller.open_menu();
        let visual = controller.visual();
        assert!(visual.menu_visible);
        let anchor = visual.menu_anchor.unwrap();
        let bounds = controller
            .index()
            .range_bounds(SelectionRange::new(0, 4))
            .unwrap();
        assert!((anchor[0] - (bounds.x + bounds.width * 0.5)).abs() < 0.01);
        assert!((anchor[1] - bounds.y).abs() < 0.01);
    }

    fn sample_blocks(text: &str) -> Vec<SemanticBlock> {
        let char_len = text.chars().count() as u64;
        vec![SemanticBlock::Paragraph {
            spans: vec![TextSpan {
                text: text.to_string(),
                style: TextStyle::default(),
                char_offset: 0,
            }],
            char_offset: 0,
            char_len,
        }]
    }

    #[test]
    fn repagination_keeps_highlight_and_wavy_underline_on_same_characters() {
        let text = "长按划词可以荧光划线也可以绘制波浪线并写想法，调整字号重新分页之后仍然精准覆盖对应文字。";
        let blocks = sample_blocks(text);
        let measurer = TextMeasurer::shared();
        let theme = ReaderTheme::parchment();
        let page_size = [360.0, 640.0];
        let range = SelectionRange::new(4, 14);

        for font_size in [18.0_f32, 24.0_f32] {
            let config = LayoutConfig::new(360.0, 640.0, font_size)
                .with_padding(24.0, 32.0)
                .with_line_height(1.6);
            let pages = paginate_chapter(0, &blocks, &config, &measurer, None);
            assert!(!pages.is_empty());

            let mut covered_in_highlights = 0usize;
            let mut covered_in_underlines = 0usize;
            let mut expected_in_range = 0usize;
            let mut highlight_rect_count = 0usize;

            for page in &pages {
                let index = GlyphHitBoxIndex::from_page_layout(page, page_size);
                let in_range: Vec<_> = index.glyphs_in_range(range);
                if in_range.is_empty() {
                    continue;
                }
                expected_in_range += in_range.len();

                // Spatial index selection rects cover every selected glyph center.
                let selection_rects = index.selection_rects(range);
                assert!(!selection_rects.is_empty());
                for glyph in &in_range {
                    let cx = glyph.rect.x + glyph.rect.width * 0.5;
                    let cy = glyph.rect.y + glyph.rect.height * 0.5;
                    assert!(
                        selection_rects.iter().any(|rect| rect.contains(cx, cy)),
                        "selection rect must cover glyph {} at font size {}",
                        glyph.ch,
                        font_size
                    );
                }

                let content = PageContent::new(page.clone())
                    .with_highlights(vec![HighlightRange::new(
                        range.start_offset,
                        range.end_offset,
                    )])
                    .with_underlines(vec![WavyUnderlineRange::new(
                        range.start_offset,
                        range.end_offset,
                    )]);
                let plan = build_page_plan(&content, &theme, page_size);
                highlight_rect_count += plan.highlight_rects.len();
                for glyph in &in_range {
                    let cx = glyph.rect.x + glyph.rect.width * 0.5;
                    let cy = glyph.rect.y + glyph.rect.height * 0.5;
                    if plan
                        .highlight_rects
                        .iter()
                        .any(|colored| colored.rect.contains(cx, cy))
                    {
                        covered_in_highlights += 1;
                    }
                    if plan
                        .underline_strokes
                        .iter()
                        .any(|stroke| cx >= stroke.x0 && cx <= stroke.x1)
                    {
                        covered_in_underlines += 1;
                    }
                }

                // No glyph outside the anchor range is covered by the highlight.
                for line in index.lines() {
                    for glyph in &line.glyphs {
                        if range.contains(glyph.char_offset) {
                            continue;
                        }
                        let cx = glyph.rect.x + glyph.rect.width * 0.5;
                        let cy = glyph.rect.y + glyph.rect.height * 0.5;
                        assert!(
                            !plan
                                .highlight_rects
                                .iter()
                                .any(|colored| colored.rect.contains(cx, cy)),
                            "highlight must not cover out-of-range glyph {}",
                            glyph.ch
                        );
                    }
                }
            }

            assert!(expected_in_range >= range.len() as usize);
            assert_eq!(covered_in_highlights, expected_in_range);
            assert_eq!(covered_in_underlines, expected_in_range);
            assert!(highlight_rect_count > 0);
        }
    }

    #[test]
    fn state_labels_are_stable() {
        assert_eq!(SelectionState::Idle.label(), "Idle");
        assert_eq!(
            SelectionState::LongPressWordSelected.label(),
            "LongPressWordSelected"
        );
        assert_eq!(SelectionState::DraggingHandle.label(), "DraggingHandle");
        assert_eq!(SelectionState::MenuActive.label(), "MenuActive");
    }

    #[test]
    fn code_line_number_metadata_is_excluded_from_selection_mapping() {
        let mut layout = sample_layout();
        layout.lines[0].x = 20.0;
        layout.lines[0].code_line_number = Some(crate::layout::CodeLineNumber {
            number: 1,
            right_x: 14.0,
        });
        layout.lines[0].code_overflow = true;
        let index = GlyphHitBoxIndex::from_page_layout(&layout, [360.0, 640.0]);

        // Only raw code glyphs enter the hit-box index: no line-number digit.
        assert_eq!(index.lines()[0].glyphs.len(), 4);
        assert_eq!(index.text_in_range(SelectionRange::new(0, 4)), "你好世界");

        // A point inside the line-number gutter (left of the indented code
        // body) never resolves to a selectable glyph.
        let gutter_x = 24.0 + 10.0;
        let line_y = 32.0 + 10.0;
        assert!(index.hit_test(gutter_x, line_y).is_none());
        assert!(index.glyph_at_offset(99).is_none());

        // Code body moved right by the gutter; offsets stay raw-code only.
        let hit = index.hit_test(24.0 + 20.0 + 5.0, line_y).unwrap();
        assert_eq!(hit.char_offset, 0);
        assert_eq!(hit.ch, '你');
        assert_eq!(index.glyph_at_offset(0).unwrap().ch, '你');
        assert_eq!(index.glyph_at_offset(1).unwrap().ch, '好');
        assert_eq!(index.glyph_at_offset(4).unwrap().ch, '阅');
    }
}
