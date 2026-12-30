package com.vplib.data.parser

import org.w3c.dom.Element
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.net.URLDecoder
import java.nio.charset.Charset
import java.nio.charset.StandardCharsets
import java.util.Locale
import java.util.zip.ZipInputStream
import javax.xml.parsers.DocumentBuilderFactory

/** One logical chapter extracted from an ebook file. */
data class ReaderChapter(
    val title: String,
    val text: String,
)

/** Plain-text reading document independent of the original file format. */
data class BookDocument(
    val title: String,
    val author: String,
    val format: String,
    val chapters: List<ReaderChapter>,
)

/** One rendered page produced by deterministic character-count pagination. */
data class ReaderPage(
    val chapterIndex: Int,
    val startCharOffset: Int,
    val chapterTitle: String,
    val text: String,
    /** Rust `vplib-reader` styled blocks; empty for legacy plain-text pages. */
    val blocks: List<ReaderBlock> = emptyList(),
)

/**
 * Extracts readable plain text from the app-private copy of an imported book.
 *
 * TXT supports UTF-8 / UTF-16 BOM / GB18030. EPUB walks the OPF spine in
 * reading order and strips XHTML into paragraphs. PDF support is handled by the
 * dedicated renderer later; for now a page-count hint is returned gracefully.
 */
class BookTextLoader(private val pageCharLimit: Int = DEFAULT_PAGE_CHAR_LIMIT) {

    fun load(file: File, title: String, author: String): BookDocument {
        val extension = file.extension.lowercase(Locale.ROOT)
        val document = when (extension) {
            "txt" -> loadTxt(file, title, author)
            "epub" -> loadEpub(file, title, author)
            else -> throw IOException("Unsupported reader format: $extension")
        }
        return document.copy(chapters = document.chapters.ifEmpty {
            listOf(ReaderChapter(chapterTitle(title, 0), "（本书暂无可显示的正文内容）"))
        })
    }

    fun paginate(document: BookDocument): List<ReaderPage> {
        val pages = ArrayList<ReaderPage>()
        document.chapters.forEachIndexed { chapterIndex, chapter ->
            val text = chapter.text.trim()
            if (text.isEmpty()) return@forEachIndexed
            var offset = 0
            while (offset < text.length) {
                var end = minOf(text.length, offset + pageCharLimit)
                if (end < text.length) {
                    val boundary = findBreakBoundary(text, offset, end)
                    if (boundary > offset + pageCharLimit / 3) end = boundary
                }
                // Never split a UTF-16 surrogate pair across pages.
                if (end < text.length && end > offset && Character.isHighSurrogate(text[end - 1])) {
                    end -= 1
                }
                if (end <= offset) end = minOf(text.length, offset + 1)
                val slice = text.substring(offset, end).trim()
                if (slice.isNotEmpty()) {
                    pages.add(
                        ReaderPage(
                            chapterIndex = chapterIndex,
                            startCharOffset = offset,
                            chapterTitle = chapter.title,
                            text = slice,
                        ),
                    )
                }
                offset = end
            }
        }
        if (pages.isEmpty()) {
            pages.add(ReaderPage(0, 0, chapterTitle(document.title, 0), "（本书暂无可显示的正文内容）"))
        }
        return pages
    }

    private fun findBreakBoundary(text: String, start: Int, end: Int): Int {
        val minBoundary = start + (end - start) / 2
        for (index in end - 1 downTo minBoundary) {
            val ch = text[index]
            if (ch == '\n' || ch == '。' || ch == '！' || ch == '？' || ch == '.' || ch == '!' || ch == '?') {
                return index + 1
            }
        }
        return end
    }

    private fun loadTxt(file: File, title: String, author: String): BookDocument {
        val bytes = file.readBytes()
        val text = decodeText(bytes).removePrefix("\uFEFF").replace("\r\n", "\n").replace('\r', '\n')
        val chapters = splitTxtChapters(text)
        return BookDocument(
            title = title,
            author = author,
            format = TxtMetaParser.FORMAT,
            chapters = chapters.ifEmpty { listOf(ReaderChapter(chapterTitle(title, 0), text.trim())) },
        )
    }

    private fun splitTxtChapters(text: String): List<ReaderChapter> {
        val lines = text.split('\n')
        val headingRegex = Regex(
            "^(第[\\s]*[0-9一二三四五六七八九十百千零两]+[\\s]*[章回节卷部篇][^\\n]{0,40}|Chapter\\s+\\d+[^\\n]{0,40}|CHAPTER\\s+\\d+[^\\n]{0,40})$",
        )
        val matches = ArrayList<Int>()
        lines.forEachIndexed { index, line ->
            val trimmed = line.trim()
            if (trimmed.length in 2..60 && headingRegex.matches(trimmed)) matches.add(index)
        }
        if (matches.size < 2 && (matches.isEmpty() || matches.first() > 0)) {
            return emptyList()
        }
        val chapters = ArrayList<ReaderChapter>()
        for (matchIndex in matches.indices) {
            val startLine = matches[matchIndex]
            val endLine = if (matchIndex + 1 < matches.size) matches[matchIndex + 1] else lines.size
            val heading = lines[startLine].trim()
            val body = lines.subList(startLine + 1, endLine).joinToString("\n").trim()
            if (body.isNotEmpty()) chapters.add(ReaderChapter(heading, body))
        }
        return chapters
    }

    private fun loadEpub(file: File, title: String, author: String): BookDocument {
        val entries = LinkedHashMap<String, ByteArray>()
        ZipInputStream(ByteArrayInputStream(file.readBytes())).use { zip ->
            while (true) {
                val entry = zip.nextEntry ?: break
                if (entry.isDirectory) continue
                val normalized = normalizeEntryName(entry.name)
                val bytes = readLimited(zip, MAX_ENTRY_BYTES)
                entries[normalized] = bytes
                if (entries.size > MAX_ENTRIES) break
            }
        }
        val container = entries["META-INF/container.xml"]
            ?: throw IOException("EPUB container.xml missing")
        val opfPath = parseRootfilePath(container)
            ?: throw IOException("EPUB rootfile path missing")
        val opfBytes = entries[opfPath] ?: throw IOException("EPUB package document missing: $opfPath")
        val opfDocument = parseXml(opfBytes)
        val manifest = LinkedHashMap<String, Pair<String, String>>()
        val items = opfDocument.getElementsByTagNameNS("*", "item")
        for (index in 0 until items.length) {
            val element = items.item(index) as? Element ?: continue
            val id = element.getAttribute("id").trim()
            val href = element.getAttribute("href").trim()
            if (id.isEmpty() || href.isEmpty()) continue
            val mediaType = element.getAttribute("media-type").trim()
            manifest[id] = href to mediaType
        }
        val baseDir = opfPath.substringBeforeLast('/', "")
        val spine = opfDocument.getElementsByTagNameNS("*", "itemref")
        val chapters = ArrayList<ReaderChapter>()
        for (index in 0 until spine.length) {
            val element = spine.item(index) as? Element ?: continue
            val idRef = element.getAttribute("idref").trim()
            val (href, mediaType) = manifest[idRef] ?: continue
            val isHtml = mediaType.contains("html", ignoreCase = true) ||
                href.endsWith(".xhtml", ignoreCase = true) ||
                href.endsWith(".html", ignoreCase = true) ||
                href.endsWith(".htm", ignoreCase = true)
            if (!isHtml) continue
            val path = resolveZipPath(baseDir, href)
            val bytes = entries[path] ?: continue
            val html = String(bytes, StandardCharsets.UTF_8)
            val text = htmlToText(html)
            if (text.isBlank()) continue
            val heading = extractHeading(html)?.takeIf { it.isNotBlank() && it.length <= 60 }
            chapters.add(
                ReaderChapter(
                    title = heading ?: chapterTitle(title, chapters.size),
                    text = text,
                ),
            )
        }
        if (chapters.isEmpty()) {
            // Fallback: scan any XHTML documents in archive order.
            entries.forEach { (name, bytes) ->
                if (name.endsWith(".xhtml") || name.endsWith(".html") || name.endsWith(".htm")) {
                    val text = htmlToText(String(bytes, StandardCharsets.UTF_8))
                    if (text.isNotBlank()) {
                        chapters.add(ReaderChapter(chapterTitle(title, chapters.size), text))
                    }
                }
            }
        }
        return BookDocument(
            title = title,
            author = author,
            format = EbookFormat.EPUB.name,
            chapters = chapters,
        )
    }

    private fun parseRootfilePath(containerXml: ByteArray): String? {
        val document = parseXml(containerXml)
        val rootfiles = document.getElementsByTagNameNS("*", "rootfile")
        val element = (0 until rootfiles.length)
            .mapNotNull { rootfiles.item(it) as? Element }
            .firstOrNull() ?: return null
        return normalizeEntryName(element.getAttribute("full-path").trim()).takeIf { it.isNotEmpty() }
    }

    private fun parseXml(bytes: ByteArray) = DocumentBuilderFactory.newInstance().apply {
        isNamespaceAware = true
        isExpandEntityReferences = false
        setFeatureQuietly("http://apache.org/xml/features/disallow-doctype-decl", true)
        setFeatureQuietly("http://xml.org/sax/features/external-general-entities", false)
        setFeatureQuietly("http://xml.org/sax/features/external-parameter-entities", false)
    }.newDocumentBuilder().apply { setEntityResolver { _, _ -> org.xml.sax.InputSource(ByteArrayInputStream(ByteArray(0))) } }
        .parse(ByteArrayInputStream(bytes))

    private fun DocumentBuilderFactory.setFeatureQuietly(name: String, value: Boolean) {
        try {
            setFeature(name, value)
        } catch (_: Throwable) {
        }
    }

    private fun normalizeEntryName(name: String): String =
        name.replace('\\', '/').trimStart('/').substringBefore('#')

    private fun resolveZipPath(baseDir: String, href: String): String {
        val raw = URLDecoder.decode(href.substringBefore('#').replace("+", "%2B"), "UTF-8")
        val combined = if (raw.startsWith("/")) raw.trimStart('/') else if (baseDir.isEmpty()) raw else "$baseDir/$raw"
        val parts = ArrayList<String>()
        for (part in combined.split('/')) {
            when (part) {
                "", "." -> Unit
                ".." -> if (parts.isNotEmpty()) parts.removeAt(parts.size - 1)
                else -> parts.add(part)
            }
        }
        return parts.joinToString("/")
    }

    private fun readLimited(zip: ZipInputStream, maxBytes: Int): ByteArray {
        val out = ByteArrayOutputStream()
        val buffer = ByteArray(16 * 1024)
        var total = 0
        while (true) {
            val read = zip.read(buffer)
            if (read < 0) break
            if (read == 0) continue
            val allowed = minOf(read, maxBytes - total)
            if (allowed > 0) {
                out.write(buffer, 0, allowed)
                total += allowed
            }
            if (total >= maxBytes) break
        }
        return out.toByteArray()
    }

    private fun extractHeading(html: String): String? {
        val match = HEADING_REGEX.find(html) ?: return null
        return decodeEntities(match.groupValues[1].replace(HTML_TAG_REGEX, "")).trim()
    }

    private fun htmlToText(html: String): String {
        var text = html.replace(BLOCK_TAGS_REGEX, "\n")
        text = text.replace(SCRIPT_STYLE_REGEX, " ")
        text = text.replace(BR_REGEX, "\n")
        text = text.replace(TAG_REGEX, "")
        text = decodeEntities(text)
        val lines = text.replace("\r\n", "\n").replace('\r', '\n')
            .split('\n')
            .map { it.replace('\u00A0', ' ').trim() }
        val out = StringBuilder()
        var blankRun = 0
        for (line in lines) {
            if (line.isEmpty()) {
                blankRun += 1
                if (blankRun <= 1 && out.isNotEmpty() && out.last() != '\n') out.append('\n')
            } else {
                blankRun = 0
                if (out.isNotEmpty() && out.last() != '\n') out.append('\n')
                out.append(line).append('\n')
            }
        }
        return out.toString().trim()
    }

    private fun decodeEntities(text: String): String {
        if (!text.contains('&')) return text
        val out = StringBuilder(text.length)
        var index = 0
        while (index < text.length) {
            val ch = text[index]
            if (ch != '&') {
                out.append(ch)
                index += 1
                continue
            }
            val semicolon = text.indexOf(';', index + 1)
            if (semicolon < 0 || semicolon - index > 12) {
                out.append(ch)
                index += 1
                continue
            }
            val entity = text.substring(index + 1, semicolon)
            val decoded = when {
                entity.equals("amp", true) -> "&"
                entity.equals("lt", true) -> "<"
                entity.equals("gt", true) -> ">"
                entity.equals("quot", true) -> "\""
                entity.equals("apos", true) -> "'"
                entity.equals("nbsp", true) -> " "
                entity.equals("mdash", true) -> "—"
                entity.equals("ndash", true) -> "–"
                entity.equals("hellip", true) -> "…"
                entity.equals("ldquo", true) -> "“"
                entity.equals("rdquo", true) -> "”"
                entity.equals("lsquo", true) -> "‘"
                entity.equals("rsquo", true) -> "’"
                entity.startsWith("#x", true) -> entity.substring(2).toIntOrNull(16)
                    ?.let { code -> runCatching { String(Character.toChars(code)) }.getOrNull() }
                entity.startsWith("#") -> entity.substring(1).toIntOrNull()
                    ?.let { code -> runCatching { String(Character.toChars(code)) }.getOrNull() }
                else -> null
            }
            if (decoded != null) {
                out.append(decoded)
                index = semicolon + 1
            } else {
                out.append(ch)
                index += 1
            }
        }
        return out.toString()
    }

    private fun decodeText(bytes: ByteArray): String {
        if (bytes.size >= 3 && (bytes[0].toInt() and 0xFF) == 0xEF &&
            (bytes[1].toInt() and 0xFF) == 0xBB && (bytes[2].toInt() and 0xFF) == 0xBF
        ) {
            return String(bytes, StandardCharsets.UTF_8)
        }
        if (bytes.size >= 2 && (bytes[0].toInt() and 0xFF) == 0xFF && (bytes[1].toInt() and 0xFF) == 0xFE) {
            return String(bytes, StandardCharsets.UTF_16LE)
        }
        if (bytes.size >= 2 && (bytes[0].toInt() and 0xFF) == 0xFE && (bytes[1].toInt() and 0xFF) == 0xFF) {
            return String(bytes, StandardCharsets.UTF_16BE)
        }
        val utf8 = String(bytes, StandardCharsets.UTF_8)
        return if (utf8.contains('\uFFFD')) String(bytes, Charset.forName("GB18030")) else utf8
    }

    private fun chapterTitle(bookTitle: String, index: Int): String =
        if (index == 0) bookTitle else "第 ${index + 1} 章"

    companion object {
        const val DEFAULT_PAGE_CHAR_LIMIT = 420
        private const val MAX_ENTRY_BYTES = 8 * 1024 * 1024
        private const val MAX_ENTRIES = 4096
        private val HEADING_REGEX = Regex(
            "<h[1-3][^>]*>(.*?)</h[1-3]>",
            setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL),
        )
        private val HTML_TAG_REGEX = Regex("<[^>]+>")
        private val TAG_REGEX = Regex("<[^>]*>")
        private val SCRIPT_STYLE_REGEX = Regex(
            "<(script|style)[^>]*>.*?</\\1>",
            setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL),
        )
        private val BLOCK_TAGS_REGEX = Regex(
            "</?(p|div|section|article|h[1-6]|li|ul|ol|tr|blockquote|pre)[^>]*>",
            RegexOption.IGNORE_CASE,
        )
        private val BR_REGEX = Regex("<br\\s*/?>", RegexOption.IGNORE_CASE)
    }
}
