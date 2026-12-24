//! Chinese typography rules: kinsoku (line-start/line-end prohibition),
//! full-width punctuation compression and CJK/Latin quarter-em spacing.

/// Quarter-em breathing space between CJK ideographs and Latin letters/digits.
pub const QUARTER_SPACE_EM: f32 = 0.25;

/// Consecutive full-width punctuation is squeezed to half an em.
pub const PUNCTUATION_COMPRESSION_RATIO: f32 = 0.5;

/// Punctuation that must never appear at the start of a line (行首禁则).
pub fn is_line_start_prohibited(ch: char) -> bool {
    matches!(
        ch,
        '，' | '。'
            | '、'
            | '；'
            | '：'
            | '？'
            | '！'
            | '）'
            | '］'
            | '｝'
            | '】'
            | '》'
            | '〉'
            | '」'
            | '』'
            | '〕'
            | '〗'
            | '〙'
            | '〛'
            | '”'
            | '’'
            | '…'
            | '—'
            | '～'
            | '·'
            | '．'
            | '％'
            | '‰'
            | '℃'
            | '°'
            | '′'
            | '″'
            | ','
            | '.'
            | ';'
            | ':'
            | '?'
            | '!'
            | ')'
            | ']'
            | '}'
            | '%'
            | '｡'
            | '｣'
            | '､'
            | '･'
    )
}

/// Punctuation that must never appear at the end of a line (行尾禁则).
pub fn is_line_end_prohibited(ch: char) -> bool {
    matches!(
        ch,
        '（' | '［'
            | '｛'
            | '【'
            | '《'
            | '〈'
            | '「'
            | '『'
            | '〔'
            | '〖'
            | '〘'
            | '〚'
            | '“'
            | '‘'
            | '('
            | '['
            | '{'
            | '｢'
            | '￥'
            | '$'
    )
}

/// CJK ideographs (including extensions and compatibility ideographs).
pub fn is_cjk_ideograph(ch: char) -> bool {
    matches!(
        ch,
        '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{2FA1F}'
    )
}

/// Broad CJK classifier used for fallback width estimation.
pub fn is_cjk(ch: char) -> bool {
    is_cjk_ideograph(ch)
        || matches!(
            ch,
            '\u{3040}'..='\u{30FF}'
                | '\u{AC00}'..='\u{D7AF}'
                | '，'
                | '。'
                | '、'
                | '；'
                | '：'
                | '？'
                | '！'
                | '（'
                | '）'
                | '【'
                | '】'
                | '《'
                | '》'
                | '〈'
                | '〉'
                | '「'
                | '」'
                | '『'
                | '』'
                | '〔'
                | '〕'
                | '〖'
                | '〗'
                | '〘'
                | '〙'
                | '〚'
                | '〛'
                | '“'
                | '”'
                | '‘'
                | '’'
                | '…'
                | '—'
                | '～'
                | '·'
                | '．'
        )
}

/// Latin letters and Arabic digits that breathe against CJK ideographs.
pub fn is_latin_alnum(ch: char) -> bool {
    ch.is_ascii_alphanumeric()
}

/// Full-width punctuation eligible for consecutive-run compression.
pub fn is_fullwidth_punctuation(ch: char) -> bool {
    matches!(
        ch,
        '，' | '。'
            | '、'
            | '；'
            | '：'
            | '？'
            | '！'
            | '（'
            | '）'
            | '［'
            | '］'
            | '｛'
            | '｝'
            | '【'
            | '】'
            | '《'
            | '》'
            | '〈'
            | '〉'
            | '「'
            | '」'
            | '『'
            | '』'
            | '〔'
            | '〕'
            | '〖'
            | '〗'
            | '〘'
            | '〙'
            | '〚'
            | '〛'
            | '“'
            | '”'
            | '‘'
            | '’'
            | '…'
            | '—'
            | '～'
            | '·'
            | '．'
    )
}

/// Whether two adjacent full-width punctuation marks should be squeezed.
pub fn should_compress_punctuation(prev: char, current: char) -> bool {
    is_fullwidth_punctuation(prev) && is_fullwidth_punctuation(current)
}

/// Whether a 1/4 em breathing space is needed between two adjacent glyphs.
pub fn needs_quarter_space(prev: char, current: char) -> bool {
    (is_cjk_ideograph(prev) && is_latin_alnum(current))
        || (is_latin_alnum(prev) && is_cjk_ideograph(current))
}

/// Whether a line may break between two adjacent characters.
pub fn is_break_opportunity_between(prev: char, current: char) -> bool {
    if prev.is_whitespace() || current.is_whitespace() {
        return true;
    }
    // Keep an ASCII word (letters/digits) unbroken unless it is longer than
    // an entire line, which the caller handles separately.
    if is_latin_alnum(prev) && is_latin_alnum(current) {
        return false;
    }
    true
}

/// Adjust a tentative line break so that kinsoku rules are respected:
/// * opening brackets/quotes never remain at the end of a line;
/// * closing punctuation/quotes are pulled into the current line instead of
///   starting the next line.
pub fn adjust_break_index(chars: &[char], line_start: usize, candidate: usize) -> usize {
    let len = chars.len();
    if line_start >= len {
        return len;
    }
    let mut index = candidate.clamp(line_start + 1, len);

    // Push line-end-prohibited opening punctuation to the next line.
    while index > line_start + 1 && is_line_end_prohibited(chars[index - 1]) {
        index -= 1;
    }

    // Pull line-start-prohibited punctuation back onto the current line,
    // even if that slightly overflows the measure (better than a forbidden
    // line head).
    while index < len && is_line_start_prohibited(chars[index]) {
        index += 1;
    }

    index.clamp(line_start + 1, len)
}

/// Whether a line starting at `start` and ending at `end` (exclusive) has
/// valid kinsoku boundaries.
pub fn line_boundaries_valid(chars: &[char], start: usize, end: usize) -> bool {
    if start >= end || end > chars.len() {
        return false;
    }
    if is_line_start_prohibited(chars[start]) {
        return false;
    }
    if is_line_end_prohibited(chars[end - 1]) {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinsoku_sets_cover_common_chinese_punctuation() {
        for ch in ['，', '。', '、', '；', '：', '？', '！', '）', '》', '」', '”', '…', '—'] {
            assert!(is_line_start_prohibited(ch), "{ch} must not start a line");
        }
        for ch in ['（', '《', '「', '“', '【', '[', '{'] {
            assert!(is_line_end_prohibited(ch), "{ch} must not end a line");
        }
        assert!(!is_line_start_prohibited('中'));
        assert!(!is_line_end_prohibited('。'));
        assert!(!is_line_start_prohibited('（'));
    }

    #[test]
    fn continuous_fullwidth_punctuation_is_compressed() {
        assert!(should_compress_punctuation('！', '！'));
        assert!(should_compress_punctuation('。', '”'));
        assert!(should_compress_punctuation('》', '》'));
        assert!(!should_compress_punctuation('中', '，'));
        assert!(!should_compress_punctuation('，', '中'));
        assert_eq!(PUNCTUATION_COMPRESSION_RATIO, 0.5);
    }

    #[test]
    fn mixed_cjk_latin_gets_quarter_space_only_at_boundaries() {
        assert!(needs_quarter_space('中', 'A'));
        assert!(needs_quarter_space('文', '2'));
        assert!(needs_quarter_space('z', '字'));
        assert!(!needs_quarter_space('中', '文'));
        assert!(!needs_quarter_space('A', 'B'));
        assert!(!needs_quarter_space('中', '，'));
        assert!(!needs_quarter_space('，', 'A'));
        assert_eq!(QUARTER_SPACE_EM, 0.25);
    }

    #[test]
    fn break_adjustment_prevents_forbidden_line_heads_and_tails() {
        // "ABCDE。" with width 5 characters: a naive break would put "。" at
        // the start of the next line, so it is pulled into the first line.
        let chars: Vec<char> = "ABCDE。".chars().collect();
        let adjusted = adjust_break_index(&chars, 0, 6);
        assert_eq!(adjusted, 6);
        let adjusted = adjust_break_index(&chars, 0, 5);
        assert_eq!(adjusted, 6);
        assert!(line_boundaries_valid(&chars, 0, adjusted));

        // "A（BCDE" with width 5: "（" may not end the first line.
        let chars: Vec<char> = "A（BCDE".chars().collect();
        let adjusted = adjust_break_index(&chars, 0, 2);
        assert_eq!(adjusted, 1);
        assert!(line_boundaries_valid(&chars, 0, adjusted));
        assert!(line_boundaries_valid(&chars, adjusted, chars.len()));

        // "AB！！！CD" with width 3: all exclamation marks stay on line one.
        let chars: Vec<char> = "AB！！！CD".chars().collect();
        let adjusted = adjust_break_index(&chars, 0, 3);
        assert_eq!(adjusted, 5);
        assert!(line_boundaries_valid(&chars, 0, adjusted));
        assert!(line_boundaries_valid(&chars, adjusted, chars.len()));
    }
}
