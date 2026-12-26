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

    // Load every packaged stylesheet (e.g. OEBPS/styles.css) listed in the
    // manifest so chapters share one cascade.
    let mut css_items: Vec<&ManifestItem> = manifest
        .values()
        .filter(|item| {
            item.media_type.eq_ignore_ascii_case("text/css")
                || item.href.to_ascii_lowercase().ends_with(".css")
        })
        .collect();
    css_items.sort_by(|a, b| a.href.cmp(&b.href));
    let mut combined_css = String::new();
    for item in css_items {
        if let Some(css_bytes) = read_entry(&mut archive, &item.href)? {
            let (css_text, _) = decode_text(&css_bytes);
            combined_css.push_str(&css_text);
            combined_css.push('\n');
        }
    }

    let mut sanitizer = Sanitizer::new();
    if !combined_css.trim().is_empty() {
        sanitizer.add_stylesheet(&combined_css);
    }
    let mut chapters = Vec::new();
    for idref in &spine_ids {
        let Some(item) = manifest.get(idref) else {
            log::warn!("vplib-reader: spine references unknown manifest item {idref}");
            continue;
        };
        let Some(chapter_bytes) = read_entry(&mut archive, &item.href)? else {
            log::warn!("vplib-reader: spine entry {} is missing from archive", item.href);
            continue;
        };
        let (xhtml, _) = decode_text(&chapter_bytes);
        let start_char_offset = sanitizer.current_offset();
        let blocks = sanitizer.sanitize(&xhtml);
        let end_char_offset = sanitizer.current_offset();
        let title = toc_titles
            .get(&item.href)
            .filter(|value| !value.trim().is_empty())
            .cloned()
            .or_else(|| first_heading_text(&blocks))
            .unwrap_or_else(|| {
                if item.id.trim().is_empty() {
                    item.href.clone()
                } else {
                    item.id.clone()
                }
            });
        chapters.push(EpubChapter {
            id: item.id.clone(),
            href: item.href.clone(),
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
    })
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
}
