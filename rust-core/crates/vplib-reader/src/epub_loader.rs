//! EPUB 2/3 loader: parses `container.xml`, `content.opf`, spine order and
//! `toc.ncx` (with `nav.xhtml` fallback), then sanitizes each chapter.

use std::collections::HashMap;
use std::io::{Cursor, Read, Seek};

use zip::result::ZipError;
use zip::ZipArchive;

use crate::sanitizer::{Sanitizer, SemanticBlock};
use crate::txt_loader::decode_text;

#[derive(Debug, thiserror::Error)]
pub enum ReaderError {
    #[error("invalid EPUB archive: {0}")]
    InvalidArchive(String),
    #[error("missing required EPUB entry: {0}")]
    MissingEntry(String),
    #[error("invalid EPUB XML in {context}: {message}")]
    Xml {
        context: &'static str,
        message: String,
    },
    #[error("invalid EPUB package: {0}")]
    InvalidPackage(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpubChapter {
    pub id: String,
    pub href: String,
    pub title: String,
    pub blocks: Vec<SemanticBlock>,
    pub start_char_offset: u64,
    pub end_char_offset: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpubBook {
    pub title: Option<String>,
    pub author: Option<String>,
    pub language: Option<String>,
    pub chapters: Vec<EpubChapter>,
    pub next_char_offset: u64,
    /// Intrinsic pixel dimensions of packaged images keyed by archive path
    /// (e.g. `OEBPS/images/cover.png`).
    pub image_sizes: HashMap<String, [u32; 2]>,
}

struct ManifestItem {
    id: String,
    href: String,
    media_type: String,
    properties: String,
}

/// Load an EPUB from an in-memory byte buffer.
pub fn load_epub(bytes: &[u8]) -> Result<EpubBook, ReaderError> {
    load_epub_reader(Cursor::new(bytes))
}

/// Load an EPUB from any seekable reader (file, SAF stream, etc.).
pub fn load_epub_reader<R: Read + Seek>(reader: R) -> Result<EpubBook, ReaderError> {
    let mut archive =
        ZipArchive::new(reader).map_err(|error| ReaderError::InvalidArchive(error.to_string()))?;

    let container_bytes = read_entry(&mut archive, "META-INF/container.xml")?
        .ok_or_else(|| ReaderError::MissingEntry("META-INF/container.xml".to_string()))?;
    let container_text = String::from_utf8_lossy(&container_bytes);
    let container_doc = roxmltree::Document::parse(&container_text).map_err(|error| {
        ReaderError::Xml {
            context: "META-INF/container.xml",
            message: error.to_string(),
        }
    })?;
    let opf_path = container_doc
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "rootfile")
        .and_then(|node| node.attribute("full-path"))
        .map(clean_path)
        .ok_or_else(|| {
            ReaderError::InvalidPackage("container.xml does not declare a rootfile".to_string())
        })?;

    let opf_bytes = read_entry(&mut archive, &opf_path)?
        .ok_or_else(|| ReaderError::MissingEntry(opf_path.clone()))?;
    let opf_text = String::from_utf8_lossy(&opf_bytes);
    let opf_doc =
        roxmltree::Document::parse(&opf_text).map_err(|error| ReaderError::Xml {
            context: "content.opf",
            message: error.to_string(),
        })?;
    let opf_dir = parent_dir(&opf_path);

    let title = find_metadata_text(&opf_doc, "title");
    let author = find_metadata_text(&opf_doc, "creator");
    let language = find_metadata_text(&opf_doc, "language");

    let mut manifest: HashMap<String, ManifestItem> = HashMap::new();
    for item in opf_doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "item")
    {
        let Some(id) = item.attribute("id") else {
            continue;
        };
        let Some(href) = item.attribute("href") else {
            continue;
        };
        manifest.insert(
            id.to_string(),
            ManifestItem {
                id: id.to_string(),
                href: resolve_href(&opf_dir, href),
                media_type: item.attribute("media-type").unwrap_or("").to_string(),
                properties: item.attribute("properties").unwrap_or("").to_string(),
            },
        );
    }

    let spine_node = opf_doc
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "spine");
    let spine_toc = spine_node
        .and_then(|node| node.attribute("toc"))
        .map(str::to_string);
    let spine_ids: Vec<String> = opf_doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "itemref")
        .filter_map(|node| node.attribute("idref").map(str::to_string))
        .collect();

    let mut toc_titles: HashMap<String, String> = HashMap::new();

    let ncx_path = spine_toc
        .as_ref()
        .and_then(|id| manifest.get(id))
        .map(|item| item.href.clone())
        .or_else(|| {
            manifest
                .values()
                .find(|item| {
                    item.media_type.contains("dtbncx") || item.href.ends_with(".ncx")
                })
                .map(|item| item.href.clone())
        })
        .unwrap_or_else(|| resolve_href(&opf_dir, "toc.ncx"));
    if let Some(ncx_bytes) = read_entry(&mut archive, &ncx_path)? {
        parse_ncx_titles(&ncx_bytes, &parent_dir(&ncx_path), &mut toc_titles);
    }

    if toc_titles.is_empty() {
        for item in manifest.values() {
            let is_nav = item
                .properties
                .split_whitespace()
                .any(|property| property == "nav")
                || item.href.ends_with("/nav.xhtml")
                || item.href == "nav.xhtml";
            if !is_nav {
                continue;
            }
            if let Some(nav_bytes) = read_entry(&mut archive, &item.href)? {
                parse_nav_titles(&nav_bytes, &parent_dir(&item.href), &mut toc_titles);
            }
        }
    }

    // Read the spine chapters first so stylesheets linked from chapter XHTML
    // can be collected before sanitizing.
    let mut chapter_sources: Vec<(String, String, Vec<u8>)> = Vec::new();
    for idref in &spine_ids {
        let Some(item) = manifest.get(idref) else {
            log::warn!("vplib-reader: spine references unknown manifest item {idref}");
            continue;
        };
        let Some(chapter_bytes) = read_entry(&mut archive, &item.href)? else {
            log::warn!("vplib-reader: spine entry {} is missing from archive", item.href);
            continue;
        };
        chapter_sources.push((item.id.clone(), item.href.clone(), chapter_bytes));
    }

    // Load every packaged stylesheet listed in the manifest (e.g.
    // OEBPS/styles.css) plus every `<link rel="stylesheet">` inside chapter
    // XHTML, expanding `@import` relative to each stylesheet's own path.
    let mut stylesheet_paths: Vec<String> = manifest
        .values()
        .filter(|item| {
            item.media_type.eq_ignore_ascii_case("text/css")
                || item.href.to_ascii_lowercase().ends_with(".css")
        })
        .map(|item| item.href.clone())
        .collect();
    stylesheet_paths.sort();
    // Parse intrinsic image dimensions at load time so pagination is stable
    // on the first layout pass (no async size callback from the renderer).
    let mut image_sizes = collect_manifest_image_sizes(&mut archive, &manifest)?;
    for (_, href, chapter_bytes) in &chapter_sources {
        let (xhtml, _) = decode_text(chapter_bytes);
        let base_dir = parent_dir(href);
        for linked in collect_linked_stylesheets(&xhtml) {
            let resolved = resolve_href(&base_dir, &linked);
            if !stylesheet_paths.contains(&resolved) {
                stylesheet_paths.push(resolved);
            }
        }
        for source in collect_image_sources(&xhtml) {
            let resolved = resolve_href(&base_dir, &source);
            if image_sizes.contains_key(&resolved) {
                continue;
            }
            if let Some(bytes) = read_entry(&mut archive, &resolved)? {
                if let Some(dimensions) = image_dimensions(&bytes) {
                    image_sizes.insert(resolved, dimensions);
                }
            }
        }
    }
    let mut combined_css = String::new();
    let mut visited_stylesheets = std::collections::HashSet::new();
    for path in &stylesheet_paths {
        load_stylesheet_with_imports(
            &mut archive,
            path,
            0,
            &mut visited_stylesheets,
            &mut combined_css,
        )?;
    }

    let mut sanitizer = Sanitizer::new();
    if !combined_css.trim().is_empty() {
        sanitizer.add_stylesheet(&combined_css);
    }
    let mut chapters = Vec::new();
    for (id, href, chapter_bytes) in chapter_sources {
        let (xhtml, _) = decode_text(&chapter_bytes);
        let start_char_offset = sanitizer.current_offset();
        let blocks = sanitizer.sanitize(&xhtml);
        let end_char_offset = sanitizer.current_offset();
        let title = toc_titles
            .get(&href)
            .filter(|value| !value.trim().is_empty())
            .cloned()
            .or_else(|| first_heading_text(&blocks))
            .unwrap_or_else(|| {
                if id.trim().is_empty() {
                    href.clone()
                } else {
                    id.clone()
                }
            });
        chapters.push(EpubChapter {
            id,
            href,
            title,
            blocks,
            start_char_offset,
            end_char_offset,
        });
    }

    if chapters.is_empty() && !spine_ids.is_empty() {
        return Err(ReaderError::InvalidPackage(
            "none of the spine documents could be loaded".to_string(),
        ));
    }

    Ok(EpubBook {
        title,
        author,
        language,
        chapters,
        next_char_offset: sanitizer.current_offset(),
        image_sizes,
    })
}

/// Lightweight EPUB metadata used by importers/classifiers without running the
/// full chapter sanitizer or loading images/stylesheets.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EpubMetadata {
    pub title: Option<String>,
    pub author: Option<String>,
    pub language: Option<String>,
    pub publisher: String,
    pub description: String,
    pub subject: String,
    pub isbn: String,
    /// Up to the first 10 chapter/TOC titles in spine order.
    pub toc: Vec<String>,
    /// Leading ~1000 characters of plain body text.
    pub text_sample: String,
    /// Approximate non-whitespace character count of the spine documents.
    pub estimated_char_count: u64,
    /// Number of spine documents referenced by the package.
    pub chapter_count: usize,
}

/// Reads only package metadata, TOC and a leading body-text sample from an
/// EPUB stream. The reading/rendering parse result is untouched; this entry
/// exists so batch import does not have to sanitize every chapter.
pub fn load_epub_metadata_reader<R: Read + Seek>(
    reader: R,
) -> Result<EpubMetadata, ReaderError> {
    let mut archive =
        ZipArchive::new(reader).map_err(|error| ReaderError::InvalidArchive(error.to_string()))?;
    let container_bytes = read_entry(&mut archive, "META-INF/container.xml")?
        .ok_or_else(|| ReaderError::MissingEntry("META-INF/container.xml".to_string()))?;
    let container_text = String::from_utf8_lossy(&container_bytes);
    let container_doc = roxmltree::Document::parse(&container_text).map_err(|error| {
        ReaderError::Xml {
            context: "META-INF/container.xml",
            message: error.to_string(),
        }
    })?;
    let opf_path = container_doc
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "rootfile")
        .and_then(|node| node.attribute("full-path"))
        .map(clean_path)
        .ok_or_else(|| {
            ReaderError::InvalidPackage("container.xml does not declare a rootfile".to_string())
        })?;
    let opf_bytes = read_entry(&mut archive, &opf_path)?
        .ok_or_else(|| ReaderError::MissingEntry(opf_path.clone()))?;
    let opf_text = String::from_utf8_lossy(&opf_bytes);
    let opf_doc =
        roxmltree::Document::parse(&opf_text).map_err(|error| ReaderError::Xml {
            context: "content.opf",
            message: error.to_string(),
        })?;
    let opf_dir = parent_dir(&opf_path);

    let title = find_metadata_text(&opf_doc, "title");
    let author = find_metadata_text(&opf_doc, "creator");
    let language = find_metadata_text(&opf_doc, "language");
    let publisher = find_metadata_text(&opf_doc, "publisher").unwrap_or_default();
    let description = clean_description_markup(
        &find_metadata_text(&opf_doc, "description").unwrap_or_default(),
    );
    let subject = opf_doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "subject")
        .map(xml_text_content)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(";");
    let mut isbn = String::new();
    for node in opf_doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "identifier")
    {
        let text = xml_text_content(node);
        if looks_like_isbn(&text) {
            isbn = text;
            break;
        }
    }

    let mut manifest: HashMap<String, ManifestItem> = HashMap::new();
    for item in opf_doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "item")
    {
        let Some(id) = item.attribute("id") else {
            continue;
        };
        let Some(href) = item.attribute("href") else {
            continue;
        };
        manifest.insert(
            id.to_string(),
            ManifestItem {
                id: id.to_string(),
                href: resolve_href(&opf_dir, href),
                media_type: item.attribute("media-type").unwrap_or("").to_string(),
                properties: item.attribute("properties").unwrap_or("").to_string(),
            },
        );
    }
    let spine_toc = opf_doc
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "spine")
        .and_then(|node| node.attribute("toc"))
        .map(str::to_string);
    let spine_ids: Vec<String> = opf_doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "itemref")
        .filter_map(|node| node.attribute("idref").map(str::to_string))
        .collect();

    let mut toc_titles: HashMap<String, String> = HashMap::new();
    let ncx_path = spine_toc
        .as_ref()
        .and_then(|id| manifest.get(id))
        .map(|item| item.href.clone())
        .or_else(|| {
            manifest
                .values()
                .find(|item| item.media_type.contains("dtbncx") || item.href.ends_with(".ncx"))
                .map(|item| item.href.clone())
        })
        .unwrap_or_else(|| resolve_href(&opf_dir, "toc.ncx"));
    if let Some(ncx_bytes) = read_entry(&mut archive, &ncx_path)? {
        parse_ncx_titles(&ncx_bytes, &parent_dir(&ncx_path), &mut toc_titles);
    }
    if toc_titles.is_empty() {
        for item in manifest.values() {
            let is_nav = item
                .properties
                .split_whitespace()
                .any(|property| property == "nav")
                || item.href.ends_with("/nav.xhtml")
                || item.href == "nav.xhtml";
            if !is_nav {
                continue;
            }
            if let Some(nav_bytes) = read_entry(&mut archive, &item.href)? {
                parse_nav_titles(&nav_bytes, &parent_dir(&item.href), &mut toc_titles);
            }
        }
    }

    let mut toc = Vec::new();
    let mut sample = String::new();
    let mut estimated_bytes = 0_u64;
    let mut chapter_count = 0_usize;
    for idref in &spine_ids {
        let Some(item) = manifest.get(idref) else {
            continue;
        };
        chapter_count += 1;
        let title = toc_titles
            .get(&item.href)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        if toc.len() < 10 {
            if let Some(title) = title {
                toc.push(title);
            }
        }
        // Zip central-directory size avoids decompressing bodies that are not
        // needed for the leading text sample; all entries still contribute to
        // the approximate page count.
        if let Ok(entry) = archive.by_name(&clean_path(&item.href)) {
            estimated_bytes = estimated_bytes.saturating_add(entry.size());
        }
        if sample.chars().count() < 1000 {
            if let Some(chapter_bytes) = read_entry(&mut archive, &item.href)? {
                let (xhtml, _) = decode_text(&chapter_bytes);
                let plain = xhtml_plain_text(&xhtml);
                let trimmed = plain.trim();
                if !trimmed.is_empty() {
                    if !sample.is_empty() {
                        sample.push(' ');
                    }
                    sample.push_str(trimmed);
                }
            }
        }
    }
    let text_sample: String = sample.chars().take(1000).collect();
    // Requested sample chapters were already decompressed above; keep the
    // estimate in character units (CJK ~3 UTF-8 bytes per character).
    let estimated_char_count = estimated_bytes / 3;

    Ok(EpubMetadata {
        title,
        author,
        language,
        publisher,
        description,
        subject,
        isbn,
        toc,
        text_sample,
        estimated_char_count,
        chapter_count,
    })
}

fn clean_description_markup(input: &str) -> String {
    let mut without_tags = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                without_tags.push(' ');
            }
            _ if !in_tag => without_tags.push(ch),
            _ => {}
        }
    }
    without_tags.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn looks_like_isbn(value: &str) -> bool {
    let compact: String = value
        .chars()
        .filter(|ch| !matches!(ch, '-' | ' ' | '\t'))
        .collect();
    if compact.to_lowercase().starts_with("isbn") {
        return true;
    }
    let digits = compact
        .chars()
        .filter(|ch| ch.is_ascii_digit() || *ch == 'x' || *ch == 'X')
        .count();
    (10..=13).contains(&compact.len()) && digits >= 10
}

/// Best-effort plain text extraction for the lightweight metadata sample.
/// Script/style contents and tags are dropped without full XHTML parsing.
fn xhtml_plain_text(xhtml: &str) -> String {
    let lower = xhtml.to_ascii_lowercase();
    let bytes = xhtml.as_bytes();
    let lower_bytes = lower.as_bytes();
    let mut out = String::with_capacity(xhtml.len().min(4096));
    let mut index = 0_usize;
    while index < bytes.len() {
        if lower_bytes[index..].starts_with(b"<script")
            || lower_bytes[index..].starts_with(b"<style")
        {
            let closing = if lower_bytes[index..].starts_with(b"<script") {
                "</script"
            } else {
                "</style"
            };
            match lower[index..].find(closing) {
                Some(offset) => {
                    let after = index + offset + closing.len();
                    index = lower[after..]
                        .find('>')
                        .map(|end| after + end + 1)
                        .unwrap_or(bytes.len());
                }
                None => break,
            }
            continue;
        }
        if bytes[index] == b'<' {
            match bytes[index..].iter().position(|byte| *byte == b'>') {
                Some(offset) => index += offset + 1,
                None => break,
            }
            out.push(' ');
            continue;
        }
        let ch = xhtml[index..].chars().next().unwrap_or(' ');
        if ch == '&' {
            let rest = &xhtml[index..];
            let entity_end = rest[1..].find(';').map(|offset| offset + 1);
            if let Some(end) = entity_end {
                let entity = &rest[1..end];
                let decoded = match entity {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    _ => entity
                        .strip_prefix("#x")
                        .or_else(|| entity.strip_prefix("#X"))
                        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                        .or_else(|| {
                            entity
                                .strip_prefix('#')
                                .and_then(|dec| dec.parse::<u32>().ok())
                        })
                        .and_then(char::from_u32),
                };
                if let Some(decoded) = decoded {
                    out.push(decoded);
                    index += end + 1;
                    continue;
                }
            }
        }
        out.push(ch);
        index += ch.len_utf8();
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Returns the `href` values of `<link rel="stylesheet">` tags in an XHTML
/// document, ignoring external URLs.
fn collect_linked_stylesheets(xhtml: &str) -> Vec<String> {
    let lower = xhtml.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut search = 0usize;
    while let Some(found) = lower[search..].find("<link") {
        let start = search + found;
        let Some(close_offset) = lower[start..].find('>') else {
            break;
        };
        let tag = &xhtml[start..start + close_offset];
        search = start + close_offset + 1;
        let rel = html_attr(tag, "rel").unwrap_or_default();
        let is_stylesheet = rel
            .split_whitespace()
            .any(|part| part.eq_ignore_ascii_case("stylesheet"));
        if !is_stylesheet {
            continue;
        }
        let Some(href) = html_attr(tag, "href") else {
            continue;
        };
        let href = href.trim();
        if href.is_empty() || is_external_url(href) {
            continue;
        }
        out.push(href.to_string());
    }
    out
}

fn is_external_url(href: &str) -> bool {
    let lower = href.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("data:")
        || lower.starts_with("//")
}

/// Reads the first occurrence of a quoted/unquoted HTML attribute from a tag
/// text such as `<link rel="stylesheet" href="../Styles/code.css" />`.
fn html_attr(tag: &str, name: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        // Skip the tag name and any `<` / `/` markers.
        if !(bytes[index].is_ascii_alphabetic() || bytes[index] == b'_' || bytes[index] == b'-') {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len()
            && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_' || bytes[index] == b'-' || bytes[index] == b':')
        {
            index += 1;
        }
        let attr_name = &tag[start..index];
        let mut cursor = index;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor < bytes.len() && bytes[cursor] == b'=' {
            cursor += 1;
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if cursor < bytes.len() && (bytes[cursor] == b'"' || bytes[cursor] == b'\'') {
                let quote = bytes[cursor];
                cursor += 1;
                let value_start = cursor;
                while cursor < bytes.len() && bytes[cursor] != quote {
                    cursor += 1;
                }
                let value = tag[value_start..cursor.min(tag.len())].to_string();
                if attr_name.eq_ignore_ascii_case(name) {
                    return Some(value);
                }
                index = (cursor + 1).min(bytes.len());
            } else {
                let value_start = cursor;
                while cursor < bytes.len()
                    && !bytes[cursor].is_ascii_whitespace()
                    && bytes[cursor] != b'>'
                    && bytes[cursor] != b'/'
                {
                    cursor += 1;
                }
                if attr_name.eq_ignore_ascii_case(name) {
                    return Some(tag[value_start..cursor].to_string());
                }
                index = cursor;
            }
        } else {
            if attr_name.eq_ignore_ascii_case(name) {
                return Some(String::new());
            }
            index = cursor.max(start + 1);
        }
    }
    None
}

struct CssImport {
    start: usize,
    end: usize,
    href: String,
}

const MAX_STYLESHEET_IMPORT_DEPTH: usize = 8;

/// Loads one stylesheet and recursively inlines its `@import` rules.
fn load_stylesheet_with_imports<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    path: &str,
    depth: usize,
    visited: &mut std::collections::HashSet<String>,
    out: &mut String,
) -> Result<(), ReaderError> {
    let clean = clean_path(path);
    if depth > MAX_STYLESHEET_IMPORT_DEPTH || !visited.insert(clean.clone()) {
        return Ok(());
    }
    let Some(css_bytes) = read_entry(archive, &clean)? else {
        log::warn!("vplib-reader: stylesheet {clean} is missing from archive");
        return Ok(());
    };
    let (css_text, _) = decode_text(&css_bytes);
    let base_dir = parent_dir(&clean);
    let mut cursor = 0usize;
    for import in find_css_imports(&css_text) {
        if import.start < cursor {
            continue;
        }
        out.push_str(&css_text[cursor..import.start]);
        let imported_path = resolve_href(&base_dir, &import.href);
        load_stylesheet_with_imports(archive, &imported_path, depth + 1, visited, out)?;
        out.push('\n');
        cursor = import.end;
    }
    out.push_str(&css_text[cursor..]);
    out.push('\n');
    Ok(())
}

fn find_css_imports(css: &str) -> Vec<CssImport> {
    let bytes = css.as_bytes();
    let mut imports = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'/' && bytes.get(index + 1) == Some(&b'*') {
            match css[index + 2..].find("*/") {
                Some(offset) => index = index + 2 + offset + 2,
                None => break,
            }
            continue;
        }
        if bytes[index] == b'@'
            && css[index..].len() >= 7
            && css[index..index + 7].eq_ignore_ascii_case("@import")
        {
            let after_keyword = index + 7;
            let boundary_ok = bytes.get(after_keyword).map_or(true, |byte| {
                byte.is_ascii_whitespace() || *byte == b'"' || *byte == b'\'' || *byte == b'u' || *byte == b'U'
            });
            if boundary_ok {
                let rest = &css[after_keyword..];
                let (href, consumed) = parse_css_import_target(rest);
                let semi = css[after_keyword..]
                    .find(';')
                    .map(|offset| after_keyword + offset);
                let end = match semi {
                    Some(position) if position >= after_keyword + consumed => position + 1,
                    _ => after_keyword + consumed,
                };
                if let Some(href) = href {
                    if !href.is_empty() && !is_external_url(&href) {
                        imports.push(CssImport {
                            start: index,
                            end,
                            href,
                        });
                    }
                }
                index = end.max(after_keyword);
                continue;
            }
        }
        index += 1;
    }
    imports
}

/// Parses the URL after `@import`, returning it and how many bytes it spans.
fn parse_css_import_target(rest: &str) -> (Option<String>, usize) {
    let trimmed = rest.trim_start();
    let mut consumed = rest.len() - trimmed.len();
    if trimmed
        .as_bytes()
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"url("))
    {
        consumed += 4;
        let after = &trimmed[4..];
        let inner = after.trim_start();
        consumed += after.len() - inner.len();
        let href = if let Some(stripped) = inner
            .strip_prefix('"')
            .or_else(|| inner.strip_prefix('\''))
        {
            stripped
                .find(|ch| ch == '"' || ch == '\'')
                .map(|end| stripped[..end].to_string())
        } else {
            inner
                .find(|ch: char| ch.is_whitespace() || ch == ')' || ch == ';')
                .map(|end| inner[..end].to_string())
        };
        let closing = inner.find(')').map(|offset| offset + 1).unwrap_or(inner.len());
        return (href, consumed + closing);
    }
    if let Some(stripped) = trimmed
        .strip_prefix('"')
        .or_else(|| trimmed.strip_prefix('\''))
    {
        if let Some(end) = stripped.find(|ch| ch == '"' || ch == '\'') {
            let href = stripped[..end].to_string();
            return (Some(href), consumed + 1 + end + 1);
        }
    }
    let end = trimmed
        .find(|ch: char| ch.is_whitespace() || ch == ';')
        .unwrap_or(trimmed.len());
    (Some(trimmed[..end].to_string()), consumed + end)
}

/// Returns the `src` values of `<img>` tags in an XHTML document, ignoring
/// external URLs.
fn collect_image_sources(xhtml: &str) -> Vec<String> {
    let lower = xhtml.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut search = 0usize;
    while let Some(found) = lower[search..].find("<img") {
        let start = search + found;
        let Some(close_offset) = lower[start..].find('>') else {
            break;
        };
        let tag = &xhtml[start..start + close_offset];
        search = start + close_offset + 1;
        let Some(src) = html_attr(tag, "src") else {
            continue;
        };
        let src = src.trim();
        if src.is_empty() || is_external_url(src) {
            continue;
        }
        out.push(src.to_string());
    }
    out
}

fn collect_manifest_image_sizes<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    manifest: &HashMap<String, ManifestItem>,
) -> Result<HashMap<String, [u32; 2]>, ReaderError> {
    let mut sizes = HashMap::new();
    for item in manifest.values() {
        let href = item.href.to_ascii_lowercase();
        let is_image = item.media_type.to_ascii_lowercase().starts_with("image/")
            || href.ends_with(".png")
            || href.ends_with(".jpg")
            || href.ends_with(".jpeg")
            || href.ends_with(".gif")
            || href.ends_with(".webp");
        if !is_image {
            continue;
        }
        if let Some(bytes) = read_entry(archive, &item.href)? {
            if let Some(dimensions) = image_dimensions(&bytes) {
                sizes.insert(item.href.clone(), dimensions);
            }
        }
    }
    Ok(sizes)
}

/// Resolves a chapter-local resource `src` (e.g. an image) to an archive path.
pub fn resolve_chapter_resource(chapter_href: &str, src: &str) -> String {
    resolve_href(&parent_dir(chapter_href), src)
}

/// Reads one packaged resource (e.g. a style or image) from raw EPUB bytes.
///
/// Returns `None` when the archive is invalid, the entry is missing, or the
/// resource is larger than `MAX_EMBEDDED_RESOURCE_BYTES` so host renderers can
/// safely embed images without unbounded memory growth.
pub fn read_epub_resource(bytes: &[u8], archive_path: &str) -> Option<Vec<u8>> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).ok()?;
    let resource = read_entry(&mut archive, archive_path).ok().flatten()?;
    if resource.len() > MAX_EMBEDDED_RESOURCE_BYTES {
        return None;
    }
    Some(resource)
}

/// Upper bound for a single image/resource embedded into a reader DTO.
pub const MAX_EMBEDDED_RESOURCE_BYTES: usize = 16 * 1024 * 1024;

/// Parses intrinsic pixel dimensions from PNG / JPEG / GIF / WebP headers.
pub fn image_dimensions(bytes: &[u8]) -> Option<[u32; 2]> {
    png_dimensions(bytes)
        .or_else(|| jpeg_dimensions(bytes))
        .or_else(|| gif_dimensions(bytes))
        .or_else(|| webp_dimensions(bytes))
}

fn valid_image_size(width: u32, height: u32) -> Option<[u32; 2]> {
    if width == 0 || height == 0 || width > 100_000 || height > 100_000 {
        None
    } else {
        Some([width, height])
    }
}

fn read_u16_be(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_be(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u24_le(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 3)?;
    Some(u32::from(slice[0]) | (u32::from(slice[1]) << 8) | (u32::from(slice[2]) << 16))
}

fn png_dimensions(bytes: &[u8]) -> Option<[u32; 2]> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if !bytes.starts_with(&SIGNATURE) {
        return None;
    }
    if bytes.get(12..16) != Some(&b"IHDR"[..]) {
        return None;
    }
    valid_image_size(read_u32_be(bytes, 16)?, read_u32_be(bytes, 20)?)
}

fn gif_dimensions(bytes: &[u8]) -> Option<[u32; 2]> {
    if !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return None;
    }
    valid_image_size(read_u16_le(bytes, 6)? as u32, read_u16_le(bytes, 8)? as u32)
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<[u32; 2]> {
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut offset = 2usize;
    while offset + 1 < bytes.len() {
        if bytes[offset] != 0xFF {
            offset += 1;
            continue;
        }
        let mut marker = *bytes.get(offset + 1)?;
        while marker == 0xFF {
            offset += 1;
            marker = *bytes.get(offset + 1)?;
        }
        offset += 2;
        match marker {
            // Standalone markers carry no length field.
            0xD8 | 0xD9 | 0x01 | 0xD0..=0xD7 => continue,
            _ => {}
        }
        let length = read_u16_be(bytes, offset)? as usize;
        if length < 2 {
            return None;
        }
        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof {
            let height = read_u16_be(bytes, offset + 3)? as u32;
            let width = read_u16_be(bytes, offset + 5)? as u32;
            return valid_image_size(width, height);
        }
        offset += length;
    }
    None
}

fn webp_dimensions(bytes: &[u8]) -> Option<[u32; 2]> {
    if bytes.get(..4)? != &b"RIFF"[..] || bytes.get(8..12)? != &b"WEBP"[..] {
        return None;
    }
    let chunk = bytes.get(12..16)?;
    if chunk.starts_with(b"VP8 ") {
        if bytes.get(23..26)? != &[0x9D, 0x01, 0x2A][..] {
            return None;
        }
        let width = (read_u16_le(bytes, 26)? & 0x3FFF) as u32;
        let height = (read_u16_le(bytes, 28)? & 0x3FFF) as u32;
        return valid_image_size(width, height);
    }
    if chunk.starts_with(b"VP8L") {
        if *bytes.get(20)? != 0x2F {
            return None;
        }
        let bits = read_u32_le(bytes, 21)?;
        let width = (bits & 0x3FFF) + 1;
        let height = ((bits >> 14) & 0x3FFF) + 1;
        return valid_image_size(width, height);
    }
    if chunk.starts_with(b"VP8X") {
        let width = read_u24_le(bytes, 24)? + 1;
        let height = read_u24_le(bytes, 27)? + 1;
        return valid_image_size(width, height);
    }
    None
}

fn read_entry<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
) -> Result<Option<Vec<u8>>, ReaderError> {
    let clean = clean_path(name);
    let mut file = match archive.by_name(&clean) {
        Ok(file) => file,
        Err(ZipError::FileNotFound) => return Ok(None),
        Err(error) => return Err(ReaderError::InvalidArchive(error.to_string())),
    };
    let mut bytes = Vec::with_capacity(file.size() as usize);
    file.read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

fn parse_ncx_titles(bytes: &[u8], base_dir: &str, map: &mut HashMap<String, String>) {
    let text = String::from_utf8_lossy(bytes);
    let Ok(doc) = roxmltree::Document::parse(&text) else {
        return;
    };
    for nav_point in doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "navPoint")
    {
        let title = nav_point
            .descendants()
            .find(|node| node.is_element() && node.tag_name().name() == "navLabel")
            .map(xml_text_content)
            .unwrap_or_default();
        let Some(src) = nav_point
            .descendants()
            .find(|node| node.is_element() && node.tag_name().name() == "content")
            .and_then(|node| node.attribute("src"))
        else {
            continue;
        };
        let path = resolve_href(base_dir, src);
        if !title.trim().is_empty() {
            map.entry(path).or_insert_with(|| title.trim().to_string());
        }
    }
}

fn parse_nav_titles(bytes: &[u8], base_dir: &str, map: &mut HashMap<String, String>) {
    let text = String::from_utf8_lossy(bytes);
    let Ok(doc) = roxmltree::Document::parse(&text) else {
        return;
    };
    for nav in doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "nav")
    {
        for anchor in nav
            .descendants()
            .filter(|node| node.is_element() && node.tag_name().name() == "a")
        {
            let Some(href) = anchor.attribute("href") else {
                continue;
            };
            let title = xml_text_content(anchor);
            let path = resolve_href(base_dir, href);
            if !title.trim().is_empty() {
                map.entry(path).or_insert_with(|| title.trim().to_string());
            }
        }
    }
}

fn find_metadata_text(doc: &roxmltree::Document<'_>, local_name: &str) -> Option<String> {
    doc.descendants()
        .find(|node| node.is_element() && node.tag_name().name() == local_name)
        .map(xml_text_content)
        .filter(|text| !text.trim().is_empty())
}

fn xml_text_content(node: roxmltree::Node<'_, '_>) -> String {
    node.descendants()
        .filter(|child| child.is_text())
        .filter_map(|child| child.text())
        .collect::<String>()
        .trim()
        .to_string()
}

fn first_heading_text(blocks: &[SemanticBlock]) -> Option<String> {
    blocks.iter().find_map(|block| match block {
        SemanticBlock::Heading { spans, .. } => {
            let text: String = spans.iter().map(|span| span.text.as_str()).collect();
            let text = text.trim();
            if text.is_empty() {
                None
            } else {
                Some(text.to_string())
            }
        }
        _ => None,
    })
}

fn parent_dir(path: &str) -> String {
    let clean = clean_path(path);
    match clean.rsplit_once('/') {
        Some((dir, _)) => dir.to_string(),
        None => String::new(),
    }
}

fn resolve_href(base_dir: &str, href: &str) -> String {
    let without_fragment = href
        .split('#')
        .next()
        .unwrap_or("")
        .split('?')
        .next()
        .unwrap_or("");
    let decoded = percent_decode(without_fragment);
    if decoded.starts_with('/') {
        clean_path(decoded.trim_start_matches('/'))
    } else if base_dir.is_empty() {
        clean_path(&decoded)
    } else {
        clean_path(&format!("{base_dir}/{decoded}"))
    }
}

fn clean_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let replacement = path.replace('\\', "/");
    for part in replacement.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
            {
                out.push((high << 4) | low);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Seek, Write};

    use super::*;

    fn write_zip_file<W: Write + Seek>(
        zip: &mut zip::ZipWriter<W>,
        name: &str,
        data: &[u8],
        stored: bool,
    ) {
        let mut options = zip::write::SimpleFileOptions::default();
        if stored {
            options = options.compression_method(zip::CompressionMethod::Stored);
        } else {
            options = options.compression_method(zip::CompressionMethod::Deflated);
        }
        zip.start_file(name, options).unwrap();
        zip.write_all(data).unwrap();
    }

    fn build_epub3_fixture() -> Vec<u8> {
        let container = r#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;

        let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="book-id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>测试图书</dc:title>
    <dc:creator>测试作者</dc:creator>
    <dc:language>zh-CN</dc:language>
  </metadata>
  <manifest>
    <item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
    <item id="css" href="styles.css" media-type="text/css"/>
    <item id="nav" href="text/nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="chap1" href="text/chapter1.xhtml" media-type="application/xhtml+xml"/>
    <item id="chap2" href="text/chapter2.xhtml" media-type="application/xhtml+xml"/>
    <item id="cover" href="images/cover.png" media-type="image/png"/>
  </manifest>
  <spine toc="ncx">
    <itemref idref="chap1"/>
    <itemref idref="chap2"/>
  </spine>
</package>"#;

        let ncx = r#"<?xml version="1.0" encoding="UTF-8"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
  <head><meta name="dtb:uid" content="book-id"/></head>
  <docTitle><text>测试图书</text></docTitle>
  <navMap>
    <navPoint id="p1" playOrder="1">
      <navLabel><text>第一章 启程</text></navLabel>
      <content src="text/chapter1.xhtml"/>
    </navPoint>
    <navPoint id="p2" playOrder="2">
      <navLabel><text>第二章 夜读</text></navLabel>
      <content src="text/chapter2.xhtml#start"/>
    </navPoint>
  </navMap>
</ncx>"#;

        let chapter1 = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xml:lang="zh-CN">
<head>
  <title>第一章</title>
  <style type="text/css">
    .indent { text-indent: 2em; color: #ff0000; background: yellow; }
    .bold { font-weight: 700; color: rgb(1, 2, 3); }
    .mono { font-family: monospace; background-color: black; }
  </style>
</head>
<body style="background-color:#ffffff; color:#000000; margin: 4px">
  <h1 style="color:#ff0000; background:#000000; text-align:center">第一章 启程</h1>
  <p class="indent" style="color: rgb(255, 0, 0); background-color: #00ff00; font-style: italic">故事从这里开始，<strong style="color:blue; background:white">重点</strong>出现。</p>
  <blockquote style="background-color: #eeeeee; color: #333333">引用一句话。</blockquote>
  <pre style="background:#111111; color:#eeeeee"><code>let x = 1;
let y = 2;</code></pre>
  <figure>
    <img src="../images/cover.png" style="width:100%; background:red" alt="cover"/>
    <figcaption>封面图</figcaption>
  </figure>
  <hr style="border-color: red; background: blue"/>
  <p><span class="bold">加粗</span>与<span class="mono">等宽</span>。</p>
  <script>alert('should never appear')</script>
</body>
</html>"#;

        let chapter2 = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head><title>第二章</title></head>
<body>
  <h2>第二章 夜读</h2>
  <p style="background:black; color:white">灯火通明。</p>
</body>
</html>"#;

        let stylesheet = r#"
figure figcaption { color: #445566; font-style: italic; }
pre { background-color: #222222; color: #dddddd; padding: 10px 14px; border-radius: 8px; }
"#;

        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            write_zip_file(&mut zip, "mimetype", b"application/epub+zip", true);
            write_zip_file(
                &mut zip,
                "META-INF/container.xml",
                container.as_bytes(),
                false,
            );
            write_zip_file(&mut zip, "OEBPS/content.opf", opf.as_bytes(), false);
            write_zip_file(&mut zip, "OEBPS/toc.ncx", ncx.as_bytes(), false);
            write_zip_file(
                &mut zip,
                "OEBPS/styles.css",
                stylesheet.as_bytes(),
                false,
            );
            write_zip_file(
                &mut zip,
                "OEBPS/text/chapter1.xhtml",
                chapter1.as_bytes(),
                false,
            );
            write_zip_file(
                &mut zip,
                "OEBPS/text/chapter2.xhtml",
                chapter2.as_bytes(),
                false,
            );
            write_zip_file(&mut zip, "OEBPS/images/cover.png", b"fakepng", true);
            zip.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn parses_epub3_sample_and_sanitizes_semantic_tree() {
        let bytes = build_epub3_fixture();
        let book = load_epub(&bytes).expect("epub3 fixture must load");

        assert_eq!(book.title.as_deref(), Some("测试图书"));
        assert_eq!(book.author.as_deref(), Some("测试作者"));
        assert_eq!(book.language.as_deref(), Some("zh-CN"));
        assert_eq!(book.chapters.len(), 2);
        assert_eq!(book.chapters[0].title, "第一章 启程");
        assert_eq!(book.chapters[1].title, "第二章 夜读");
        assert_eq!(book.chapters[0].href, "OEBPS/text/chapter1.xhtml");
        assert_eq!(book.chapters[1].href, "OEBPS/text/chapter2.xhtml");

        let blocks = &book.chapters[0].blocks;
        assert!(matches!(
            blocks.first(),
            Some(SemanticBlock::Heading { level: 1, .. })
        ));
        assert!(blocks
            .iter()
            .any(|block| matches!(block, SemanticBlock::Blockquote { .. })));
        assert!(blocks.iter().any(|block| match block {
            SemanticBlock::CodeBlock { text, .. } => text == "let x = 1;\nlet y = 2;",
            _ => false,
        }));
        assert!(blocks.iter().any(|block| match block {
            SemanticBlock::Image { src, .. } => src == "../images/cover.png",
            _ => false,
        }));
        assert!(blocks
            .iter()
            .any(|block| matches!(block, SemanticBlock::Divider { .. })));

        let debug = format!("{blocks:?}");
        assert!(!debug.contains("should never appear"));
        assert!(!debug.contains("alert("));

        let paragraph = blocks
            .iter()
            .find_map(|block| match block {
                SemanticBlock::Paragraph { spans, .. }
                    if spans.iter().any(|span| span.text.contains("故事从这里开始")) =>
                {
                    Some(spans)
                }
                _ => None,
            })
            .expect("styled paragraph must exist");
        assert!(paragraph
            .iter()
            .all(|span| span.style.first_line_indent && span.style.italic));
        assert!(paragraph
            .iter()
            .any(|span| span.style.bold && span.text.contains("重点")));

        let styled_second = blocks
            .iter()
            .find_map(|block| match block {
                SemanticBlock::Paragraph { spans, .. }
                    if spans.iter().any(|span| span.text.contains("加粗")) =>
                {
                    Some(spans)
                }
                _ => None,
            })
            .expect("second styled paragraph must exist");
        assert!(styled_second
            .iter()
            .any(|span| span.style.bold && span.text == "加粗"));
        assert!(styled_second
            .iter()
            .any(|span| span.style.code && span.text == "等宽"));

        // CSS colours/backgrounds are now preserved for code blocks, quotes
        // and syntax-highlighted spans instead of being discarded.
        assert!(paragraph.iter().any(|span| {
            span.text.contains("故事从这里开始")
                && span.style.text_color.is_some()
                && span.style.background_color.is_some()
        }));
        assert!(paragraph.iter().any(|span| {
            span.text.contains("重点") && span.style.text_color.is_some()
        }));
        let bold_span = styled_second
            .iter()
            .find(|span| span.text == "加粗")
            .unwrap();
        assert_eq!(
            bold_span.style.text_color,
            Some(crate::sanitizer::StyleColor::rgba(1, 2, 3, 255))
        );
        let mono_span = styled_second
            .iter()
            .find(|span| span.text == "等宽")
            .unwrap();
        assert!(mono_span.style.code);
        assert_eq!(
            mono_span.style.background_color,
            Some(crate::sanitizer::StyleColor::rgba(0, 0, 0, 255))
        );

        let quote = blocks
            .iter()
            .find_map(|block| match block {
                SemanticBlock::Blockquote { spans, style, .. } => Some((spans, *style)),
                _ => None,
            })
            .expect("blockquote must exist");
        assert!(quote.1.background_color.is_some());
        assert!(quote.0.iter().any(|span| span.style.text_color.is_some()));

        let code = blocks
            .iter()
            .find_map(|block| match block {
                SemanticBlock::CodeBlock { spans, style, language, .. } => {
                    Some((spans, *style, language.clone()))
                }
                _ => None,
            })
            .expect("code block must exist");
        assert_eq!(code.2, None);
        assert!(code.1.preserve_whitespace);
        assert_eq!(
            code.1.background_color,
            Some(crate::sanitizer::StyleColor::rgba(0x11, 0x11, 0x11, 255))
        );
        assert!(!code.0.is_empty());
        assert!(code.0.iter().all(|span| span.style.text_color.is_some()));
        assert!(code.0.iter().all(|span| span.style.text_color.unwrap().luminance() > 0.7));

        let figcaption = blocks
            .iter()
            .find_map(|block| match block {
                SemanticBlock::Paragraph { spans, .. }
                    if spans.iter().any(|span| span.text.contains("封面图")) =>
                {
                    Some(spans)
                }
                _ => None,
            })
            .expect("figcaption paragraph must exist");
        assert!(figcaption.iter().all(|span| span.style.italic));
        assert_eq!(
            figcaption[0].style.text_color,
            Some(crate::sanitizer::StyleColor::rgba(0x44, 0x55, 0x66, 255))
        );

        let mut last_block_offset = None;
        let mut last_span_offset = None;
        let mut last_span_end = None;
        for chapter in &book.chapters {
            for block in &chapter.blocks {
                let offset = block.char_offset();
                if let Some(previous) = last_block_offset {
                    assert!(offset > previous, "block offsets must strictly increase");
                }
                last_block_offset = Some(offset);
                for span in block.spans() {
                    assert!(!span.text.is_empty());
                    if let Some(previous) = last_span_offset {
                        assert!(span.char_offset > previous, "span offsets must strictly increase");
                    }
                    if let Some(end) = last_span_end {
                        assert!(span.char_offset >= end);
                    }
                    last_span_offset = Some(span.char_offset);
                    last_span_end = Some(span.char_offset + span.text.chars().count() as u64);
                }
                assert!(block.char_offset() >= chapter.start_char_offset);
                assert!(block.char_offset() < chapter.end_char_offset.max(block.char_offset() + 1));
            }
        }
        let final_block = book
            .chapters
            .iter()
            .flat_map(|chapter| chapter.blocks.iter())
            .last()
            .expect("book must contain blocks");
        assert!(book.next_char_offset > final_block.char_offset());
    }

    #[test]
    fn lightweight_metadata_reader_matches_full_parse_core_fields() {
        let bytes = build_epub3_fixture();
        let full = load_epub(&bytes).unwrap();
        let meta = load_epub_metadata_reader(Cursor::new(bytes)).unwrap();
        assert_eq!(meta.title, full.title);
        assert_eq!(meta.author, full.author);
        assert_eq!(meta.language, full.language);
        assert_eq!(meta.toc, vec!["第一章 启程", "第二章 夜读"]);
        assert_eq!(meta.chapter_count, full.chapters.len());
        assert!(meta.text_sample.contains("故事从这里开始"));
        assert!(!meta.text_sample.contains("should never appear"));
        assert!(meta.estimated_char_count > 0);
    }

    #[test]
    fn parses_nav_xhtml_fallback_when_ncx_absent() {
        let container = r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="content.opf"/></rootfiles></container>"#;
        let opf = r#"<package xmlns="http://www.idpf.org/2007/opf">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Nav Only</dc:title></metadata>
  <manifest>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="c1" href="text/c1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="c1"/></spine>
</package>"#;
        let nav = r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
  <body><nav epub:type="toc"><ol><li><a href="text/c1.xhtml">导航标题</a></li></ol></nav></body>
</html>"#;
        let chapter = r#"<html xmlns="http://www.w3.org/1999/xhtml"><body><p>正文</p></body></html>"#;

        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            write_zip_file(&mut zip, "META-INF/container.xml", container.as_bytes(), false);
            write_zip_file(&mut zip, "content.opf", opf.as_bytes(), false);
            write_zip_file(&mut zip, "nav.xhtml", nav.as_bytes(), false);
            write_zip_file(&mut zip, "text/c1.xhtml", chapter.as_bytes(), false);
            zip.finish().unwrap();
        }
        let book = load_epub(&cursor.into_inner()).unwrap();
        assert_eq!(book.chapters.len(), 1);
        assert_eq!(book.chapters[0].title, "导航标题");
    }

    #[test]
    fn loads_chapter_linked_and_imported_stylesheets() {
        let container = r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf"/></rootfiles></container>"#;
        let opf = r#"<package xmlns="http://www.idpf.org/2007/opf">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Styles</dc:title></metadata>
  <manifest>
    <item id="c1" href="Text/ch01.xhtml" media-type="application/xhtml+xml"/>
    <item id="base" href="Styles/base.css" media-type="text/css"/>
  </manifest>
  <spine><itemref idref="c1"/></spine>
</package>"#;
        let chapter = r#"<html xmlns="http://www.w3.org/1999/xhtml"><head>
  <link rel="stylesheet" href="../Styles/code.css"/>
</head><body>
  <pre><code>let x = 1;</code></pre>
  <p>one</p>
  <p>two</p>
</body></html>"#;
        let base_css = "pre { background-color: #abcdef; }";
        let code_css = "@import \"tokens.css\";\np + p { font-style: italic; }\npre { border-radius: 9px; }";
        let tokens_css = "@import \"code.css\";\npre { color: #010203; }\np { text-indent: 2em; }";

        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            write_zip_file(&mut zip, "META-INF/container.xml", container.as_bytes(), false);
            write_zip_file(&mut zip, "OEBPS/content.opf", opf.as_bytes(), false);
            write_zip_file(&mut zip, "OEBPS/Text/ch01.xhtml", chapter.as_bytes(), false);
            write_zip_file(&mut zip, "OEBPS/Styles/base.css", base_css.as_bytes(), false);
            write_zip_file(&mut zip, "OEBPS/Styles/code.css", code_css.as_bytes(), false);
            write_zip_file(&mut zip, "OEBPS/Styles/tokens.css", tokens_css.as_bytes(), false);
            zip.finish().unwrap();
        }
        let book = load_epub(&cursor.into_inner()).unwrap();
        assert_eq!(book.chapters.len(), 1);
        let blocks = &book.chapters[0].blocks;

        let (spans, style) = blocks
            .iter()
            .find_map(|block| match block {
                SemanticBlock::CodeBlock { spans, style, .. } => Some((spans, *style)),
                _ => None,
            })
            .expect("code block must exist");
        // Manifest stylesheet still applies.
        assert_eq!(
            style.background_color,
            Some(crate::sanitizer::StyleColor::rgba(0xab, 0xcd, 0xef, 255))
        );
        // Chapter `<link href="../Styles/code.css">` relative to the chapter.
        assert_eq!(style.border_radius, 9);
        // `@import "tokens.css"` resolved relative to code.css (cycles ignored).
        assert!(!spans.is_empty());
        assert!(spans.iter().all(|span| span.style.text_color
            == Some(crate::sanitizer::StyleColor::rgba(0x01, 0x02, 0x03, 255))));

        let paragraph = |needle: &str| {
            blocks
                .iter()
                .find_map(|block| match block {
                    SemanticBlock::Paragraph { spans, .. }
                        if spans.iter().any(|span| span.text.contains(needle)) =>
                    {
                        Some(spans)
                    }
                    _ => None,
                })
                .expect("paragraph must exist")
        };
        let one = paragraph("one");
        let two = paragraph("two");
        assert!(one.iter().all(|span| !span.style.italic));
        assert!(two.iter().all(|span| span.style.italic));
        assert!(one.iter().all(|span| span.style.first_line_indent));
        assert!(two.iter().all(|span| span.style.first_line_indent));
    }

    fn sample_png_header(width: u32, height: u32) -> Vec<u8> {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&width.to_be_bytes());
        png.extend_from_slice(&height.to_be_bytes());
        png
    }

    #[test]
    fn image_dimensions_reads_png_jpeg_gif_and_webp_headers() {
        assert_eq!(image_dimensions(&sample_png_header(320, 200)), Some([320, 200]));

        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&10u16.to_le_bytes());
        gif.extend_from_slice(&20u16.to_le_bytes());
        assert_eq!(image_dimensions(&gif), Some([10, 20]));

        let jpeg = vec![
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00,
            0x64, 0x00, 0xC8, 0x03,
        ];
        assert_eq!(image_dimensions(&jpeg), Some([200, 100]));

        let mut webp = b"RIFF".to_vec();
        webp.extend_from_slice(&[0; 4]);
        webp.extend_from_slice(b"WEBP");
        webp.extend_from_slice(b"VP8X");
        webp.extend_from_slice(&[0; 4]);
        webp.extend_from_slice(&[0, 0, 0, 0]);
        webp.extend_from_slice(&[0x3F, 0x01, 0x00]);
        webp.extend_from_slice(&[0x2F, 0x00, 0x00]);
        assert_eq!(image_dimensions(&webp), Some([320, 48]));

        let mut vp8l = b"RIFF".to_vec();
        vp8l.extend_from_slice(&[0; 4]);
        vp8l.extend_from_slice(b"WEBP");
        vp8l.extend_from_slice(b"VP8L");
        vp8l.extend_from_slice(&[0; 4]);
        vp8l.push(0x2F);
        let bits: u32 = (63) | ((31) << 14);
        vp8l.extend_from_slice(&bits.to_le_bytes());
        assert_eq!(image_dimensions(&vp8l), Some([64, 32]));

        assert_eq!(image_dimensions(b"not an image"), None);
        assert_eq!(image_dimensions(&[]), None);
    }

    #[test]
    fn collects_image_sizes_and_maps_them_for_pagination() {
        let container = r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf"/></rootfiles></container>"#;
        let opf = r#"<package xmlns="http://www.idpf.org/2007/opf">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Images</dc:title></metadata>
  <manifest>
    <item id="c1" href="Text/ch01.xhtml" media-type="application/xhtml+xml"/>
    <item id="cover" href="images/cover.png" media-type="image/png"/>
  </manifest>
  <spine><itemref idref="c1"/></spine>
</package>"#;
        let chapter = r#"<html xmlns="http://www.w3.org/1999/xhtml"><body>
  <img src="../images/cover.png" width="40" height="40"/>
</body></html>"#;
        let png = sample_png_header(320, 200);

        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            write_zip_file(&mut zip, "META-INF/container.xml", container.as_bytes(), false);
            write_zip_file(&mut zip, "OEBPS/content.opf", opf.as_bytes(), false);
            write_zip_file(&mut zip, "OEBPS/Text/ch01.xhtml", chapter.as_bytes(), false);
            write_zip_file(&mut zip, "OEBPS/images/cover.png", &png, true);
            zip.finish().unwrap();
        }
        let book = load_epub(&cursor.into_inner()).unwrap();
        let size = [320u32, 200u32];
        assert_eq!(book.image_sizes.get("OEBPS/images/cover.png"), Some(&size));

        let paginator_book = crate::paginator::PaginatorBook::from_epub(&book);
        assert_eq!(
            paginator_book.chapters[0].image_sizes.get("../images/cover.png"),
            Some(&size)
        );
    }
}
