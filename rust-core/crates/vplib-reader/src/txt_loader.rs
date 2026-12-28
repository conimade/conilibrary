//! Plain-text loader with UTF-8/GBK auto detection and regex chapter splitting.

use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::sanitizer::{Sanitizer, SemanticBlock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextEncoding {
    Utf8,
    Gbk,
    Utf16Le,
    Utf16Be,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxtChapter {
    pub title: String,
    pub blocks: Vec<SemanticBlock>,
    pub start_char_offset: u64,
    pub end_char_offset: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxtBook {
    pub encoding: TextEncoding,
    pub chapters: Vec<TxtChapter>,
    pub next_char_offset: u64,
}

/// Decode raw text bytes, trying UTF-8 first and falling back to GBK.
pub fn decode_text(bytes: &[u8]) -> (String, TextEncoding) {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return (
            String::from_utf8_lossy(&bytes[3..]).into_owned(),
            TextEncoding::Utf8,
        );
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (text, _, _) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        return (text.into_owned(), TextEncoding::Utf16Le);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (text, _, _) = encoding_rs::UTF_16BE.decode(&bytes[2..]);
        return (text.into_owned(), TextEncoding::Utf16Be);
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return (text.to_string(), TextEncoding::Utf8);
    }
    let (text, _, _) = encoding_rs::GBK.decode(bytes);
    (text.into_owned(), TextEncoding::Gbk)
}

/// Load a TXT book, detect its encoding and split it into chapters.
pub fn load_txt(bytes: &[u8]) -> TxtBook {
    let (text, encoding) = decode_text(bytes);
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");

    let mut sanitizer = Sanitizer::new();
    let mut chapters: Vec<TxtChapter> = Vec::new();
    let regex = chapter_regex();
    let matches: Vec<regex::Match<'_>> = regex.find_iter(&normalized).collect();

    if matches.is_empty() {
        if !normalized.trim().is_empty() {
            let start = sanitizer.current_offset();
            let blocks = build_body_blocks(&mut sanitizer, &normalized);
            if !blocks.is_empty() {
                chapters.push(TxtChapter {
                    title: "正文".to_string(),
                    blocks,
                    start_char_offset: start,
                    end_char_offset: sanitizer.current_offset(),
                });
            }
        }
    } else {
        let first_start = matches[0].start();
        let preface = &normalized[..first_start];
        if !preface.trim().is_empty() {
            let start = sanitizer.current_offset();
            let mut blocks = Vec::new();
            if let Some(heading) = sanitizer.push_heading(1, "前言") {
                blocks.push(heading);
            }
            blocks.extend(build_body_blocks(&mut sanitizer, preface));
            if !blocks.is_empty() {
                chapters.push(TxtChapter {
                    title: "前言".to_string(),
                    blocks,
                    start_char_offset: start,
                    end_char_offset: sanitizer.current_offset(),
                });
            }
        }

        for (index, heading_match) in matches.iter().enumerate() {
            let title = heading_match.as_str().trim().to_string();
            if title.is_empty() {
                continue;
            }
            let body_end = matches
                .get(index + 1)
                .map(|next| next.start())
                .unwrap_or(normalized.len());
            let body = &normalized[heading_match.end()..body_end];
            let start = sanitizer.current_offset();
            let mut blocks = Vec::new();
            if let Some(heading) = sanitizer.push_heading(1, &title) {
                blocks.push(heading);
            }
            blocks.extend(build_body_blocks(&mut sanitizer, body));
            if !blocks.is_empty() {
                chapters.push(TxtChapter {
                    title,
                    blocks,
                    start_char_offset: start,
                    end_char_offset: sanitizer.current_offset(),
                });
            }
        }
    }

    TxtBook {
        encoding,
        chapters,
        next_char_offset: sanitizer.current_offset(),
    }
}

fn build_body_blocks(sanitizer: &mut Sanitizer, body: &str) -> Vec<SemanticBlock> {
    let mut blocks = Vec::new();
    for line in body.lines() {
        let paragraph = line.trim();
        if paragraph.is_empty() {
            continue;
        }
        if let Some(block) = sanitizer.push_paragraph(paragraph) {
            blocks.push(block);
        }
    }
    blocks
}

fn chapter_regex() -> &'static Regex {
    static CHAPTER_RE: OnceLock<Regex> = OnceLock::new();
    CHAPTER_RE.get_or_init(|| {
        Regex::new(
            r"(?m)^[ \t\u{3000}]*(?:第[0-9零〇一二三四五六七八九十百千万两]+[章回节卷部篇集][^\n]{0,60}|(?:序章|序言|前言|楔子|尾声|后记|番外)[^\n]{0,40}|Chapter[ \t]+[0-9IVXLCivxlc]+[^\n]{0,60})[ \t\u{3000}]*$",
        )
        .expect("chapter regex must be valid")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_offsets(book: &TxtBook) -> Vec<u64> {
        book.chapters
            .iter()
            .flat_map(|chapter| chapter.blocks.iter())
            .map(|block| block.char_offset())
            .collect()
    }

    #[test]
    fn splits_utf8_txt_into_chapters_with_continuous_offsets() {
        let text = "序章 起点\n第一行\n\n第一章 初见\n她走进图书馆。\n第二章 重逢\n故事继续。\n";
        let book = load_txt(text.as_bytes());
        assert_eq!(book.encoding, TextEncoding::Utf8);
        assert_eq!(book.chapters.len(), 3);
        assert_eq!(book.chapters[0].title, "序章 起点");
        assert_eq!(book.chapters[1].title, "第一章 初见");
        assert_eq!(book.chapters[2].title, "第二章 重逢");

        let offsets = all_offsets(&book);
        assert!(offsets.len() >= 6);
        for pair in offsets.windows(2) {
            assert!(pair[1] > pair[0], "offsets must strictly increase: {pair:?}");
        }
        let last_block = book.chapters.last().unwrap().blocks.last().unwrap();
        assert_eq!(
            book.next_char_offset,
            last_block.char_offset() + last_block.char_len() + 1
        );
    }

    #[test]
    fn detects_gbk_and_decodes_chinese_chapters() {
        let text = "第一章 开始\n这是中文正文。\n第二章 继续\n更多内容。";
        let (encoded, _, had_errors) = encoding_rs::GBK.encode(text);
        assert!(!had_errors);
        let book = load_txt(&encoded);
        assert_eq!(book.encoding, TextEncoding::Gbk);
        assert_eq!(book.chapters.len(), 2);
        assert_eq!(book.chapters[0].title, "第一章 开始");
        let first_paragraph = book.chapters[0]
            .blocks
            .iter()
            .find_map(|block| match block {
                SemanticBlock::Paragraph { spans, .. } => Some(spans[0].text.as_str()),
                _ => None,
            })
            .unwrap();
        assert_eq!(first_paragraph, "这是中文正文。");
    }

    #[test]
    fn plain_txt_without_chapter_headings_becomes_single_chapter() {
        let book = load_txt("Just a short book.\nSecond paragraph.".as_bytes());
        assert_eq!(book.chapters.len(), 1);
        assert_eq!(book.chapters[0].title, "正文");
        assert_eq!(book.chapters[0].blocks.len(), 2);
    }
}
