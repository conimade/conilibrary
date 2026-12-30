package com.vplib.data.parser

import org.w3c.dom.Element
import java.io.BufferedInputStream
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.InputStream
import java.net.URLDecoder
import java.util.Locale
import java.util.zip.ZipInputStream
import javax.xml.parsers.DocumentBuilderFactory

/** Re-openable read-only stream factory used to scan a source multiple times. */
fun interface StreamOpener {
    @Throws(IOException::class)
    fun open(): InputStream
}

/** Metadata extracted from an ebook file without modifying the source. */
data class BookMetadata(
    val title: String,
    val author: String = "",
    val publisher: String = "",
    val language: String = "",
    val description: String = "",
    val isbn: String = "",
    val pageCount: Int = 1,
    val coverBytes: ByteArray? = null,
    val coverExtension: String? = null,
    val format: String = "",
    val subject: String = "",
    val toc: List<String> = emptyList(),
    val textSample: String = "",
)

/**
 * EPUB metadata parser (EPUB 2 and EPUB 3).
 *
 * Reads META-INF/container.xml to locate the OPF package, extracts Dublin Core
 * metadata, locates the cover image, and estimates a page count from the
 * sanitized XHTML text length (with the spine item count as a lower bound).
 */
class EpubMetaParser {
    fun parse(open: StreamOpener, fallbackTitle: String): BookMetadata {
        val containerPath = findContainerXml(open)
            ?: throw IOException("EPUB container.xml not found")
        val opfPath = parseRootfilePath(containerPath)
            ?: throw IOException("EPUB package rootfile not found")

        val opfBytes = readZipEntry(open, opfPath, MAX_XML_BYTES)
            ?: throw IOException("EPUB package document not found: $opfPath")
        val packageInfo = parsePackage(opfBytes, opfPath)

        var coverBytes: ByteArray? = null
        var coverExtension: String? = null
        var textChars = 0L
        val textSampleBuilder = StringBuilder()

        ZipInputStream(BufferedInputStream(open.open(), BUFFER_SIZE)).use { zip ->
            while (true) {
                val entry = zip.nextEntry ?: break
                if (entry.isDirectory) continue
                val name = normalizeEntryName(entry.name)
                if (packageInfo.coverPath != null && coverBytes == null &&
                    name.equals(packageInfo.coverPath, ignoreCase = false)
                ) {
                    coverBytes = readCurrentEntry(zip, MAX_COVER_BYTES)
                    coverExtension = coverExtensionFor(name)
                } else if (isXhtml(name)) {
                    val bytes = readCurrentEntry(zip, MAX_XHTML_ENTRY_BYTES)
                    textChars += countReadableChars(bytes)
                    if (textSampleBuilder.length < TEXT_SAMPLE_CHARS) {
                        val readable = readableText(bytes)
                        if (readable.isNotEmpty()) {
                            if (textSampleBuilder.isNotEmpty()) textSampleBuilder.append(' ')
                            textSampleBuilder.append(readable)
                        }
                    }
                }
                zip.closeEntry()
            }
        }
        val textSample = textSampleBuilder.toString().take(TEXT_SAMPLE_CHARS)

        val estimatedPages = if (textChars > 0) {
            ((textChars + CHARS_PER_PAGE - 1) / CHARS_PER_PAGE).toInt()
        } else {
            packageInfo.spineCount.coerceAtLeast(1)
        }
        val pageCount = maxOf(1, estimatedPages, packageInfo.spineCount)
        val title = packageInfo.title.ifBlank { fallbackTitle }.trim()

        return BookMetadata(
            title = title,
            author = packageInfo.author,
            publisher = packageInfo.publisher,
            language = packageInfo.language,
            description = packageInfo.description,
            isbn = packageInfo.isbn,
            pageCount = pageCount,
            coverBytes = coverBytes,
            coverExtension = coverExtension,
            format = FORMAT,
            subject = packageInfo.subject,
            toc = packageInfo.toc,
            textSample = textSample,
        )
    }

    private data class PackageInfo(
        val title: String,
        val author: String,
        val publisher: String,
        val language: String,
        val description: String,
        val isbn: String,
        val coverPath: String?,
        val spineCount: Int,
        val subject: String,
        val toc: List<String>,
    )

    private fun findContainerXml(open: StreamOpener): ByteArray? =
        readZipEntry(open, CONTAINER_PATH, MAX_XML_BYTES)

    private fun parseRootfilePath(containerXml: ByteArray): String? {
        return try {
            val doc = parseXml(containerXml)
            val rootfiles = doc.getElementsByTagNameNS("*", "rootfile")
            if (rootfiles.length > 0) {
                (rootfiles.item(0) as? Element)
                    ?.getAttribute("full-path")
                    ?.trim()
                    ?.takeIf { it.isNotEmpty() }
                    ?.let(::normalizeEntryName)
            } else {
                null
            }
        } catch (_: Exception) {
            null
        }
    }

    private fun parsePackage(opfBytes: ByteArray, opfPath: String): PackageInfo {
        val doc = parseXml(opfBytes)
        val baseDir = opfPath.substringBeforeLast('/', "")

        val title = firstTextByLocalName(doc, "title")
        val creators = allTextByLocalName(doc, "creator")
            .map { it.trim() }
            .filter { it.isNotEmpty() }
            .distinct()
        val publisher = firstTextByLocalName(doc, "publisher").trim()
        val language = firstTextByLocalName(doc, "language").trim()
        val description = cleanText(firstTextByLocalName(doc, "description"))
        val subject = allTextByLocalName(doc, "subject")
            .map { cleanText(it) }
            .filter { it.isNotEmpty() }
            .distinct()
            .joinToString(";")
        val toc = allTextByLocalName(doc, "navLabel")
            .map { cleanText(it) }
            .filter { it.isNotEmpty() }
            .take(10)
        val identifiers = allTextByLocalName(doc, "identifier").map { it.trim() }
        val isbn = identifiers.firstOrNull {
            it.replace("-", "").lowercase(Locale.ROOT).startsWith("isbn") ||
                it.replace("-", "").length in 10..13 && it.count(Char::isDigit) >= 10
        }.orEmpty()

        val manifestItems = LinkedHashMap<String, ManifestItem>()
        val items = doc.getElementsByTagNameNS("*", "item")
        for (index in 0 until items.length) {
            val element = items.item(index) as? Element ?: continue
            val id = element.getAttribute("id").trim()
            val href = element.getAttribute("href").trim()
            if (id.isEmpty() || href.isEmpty()) continue
            manifestItems[id] = ManifestItem(
                id = id,
                href = href,
                mediaType = element.getAttribute("media-type").trim(),
                properties = element.getAttribute("properties").trim(),
            )
        }

        var coverHref: String? = manifestItems.values.firstOrNull {
            it.properties.split(' ').any { token -> token == "cover-image" }
        }?.href

        if (coverHref == null) {
            val metas = doc.getElementsByTagNameNS("*", "meta")
            for (index in 0 until metas.length) {
                val element = metas.item(index) as? Element ?: continue
                if (element.getAttribute("name").trim().equals("cover", ignoreCase = true)) {
                    val coverId = element.getAttribute("content").trim()
                    coverHref = manifestItems[coverId]?.href
                    if (coverHref != null) break
                }
            }
        }
        if (coverHref == null) {
            coverHref = manifestItems.values.firstOrNull {
                it.properties.split(' ').any { token -> token == "cover-image" } ||
                    it.mediaType.lowercase(Locale.ROOT).startsWith("image/") &&
                    (it.id.contains("cover", ignoreCase = true) || it.href.contains("cover", ignoreCase = true))
            }?.href
        }

        val spineItems = doc.getElementsByTagNameNS("*", "itemref")
        val spineCount = spineItems.length

        return PackageInfo(
            title = title,
            author = creators.joinToString(", "),
            publisher = publisher,
            language = language,
            description = description,
            isbn = isbn,
            coverPath = coverHref?.let { resolveZipPath(baseDir, it) },
            spineCount = spineCount,
            subject = subject,
            toc = toc,
        )
    }

    private data class ManifestItem(
        val id: String,
        val href: String,
        val mediaType: String,
        val properties: String,
    )

    private fun parseXml(bytes: ByteArray) = newDocumentBuilderFactory().newDocumentBuilder().apply {
        setEntityResolver { _, _ -> org.xml.sax.InputSource(java.io.StringReader("")) }
    }.parse(bytes.inputStream())

    private fun newDocumentBuilderFactory(): DocumentBuilderFactory =
        DocumentBuilderFactory.newInstance().apply {
            isNamespaceAware = true
            isExpandEntityReferences = false
            setFeatureQuietly("http://apache.org/xml/features/disallow-doctype-decl", true)
            setFeatureQuietly("http://xml.org/sax/features/external-general-entities", false)
            setFeatureQuietly("http://xml.org/sax/features/external-parameter-entities", false)
            setFeatureQuietly("http://apache.org/xml/features/nonvalidating/load-external-dtd", false)
            try {
                setXIncludeAware(false)
            } catch (_: UnsupportedOperationException) {
            }
        }

    private fun DocumentBuilderFactory.setFeatureQuietly(name: String, value: Boolean) {
        try {
            setFeature(name, value)
        } catch (_: Exception) {
        }
    }

    private fun firstTextByLocalName(doc: org.w3c.dom.Document, localName: String): String {
        val nodes = doc.getElementsByTagNameNS("*", localName)
        for (index in 0 until nodes.length) {
            val text = nodes.item(index).textContent?.trim().orEmpty()
            if (text.isNotEmpty()) return text
        }
        return ""
    }

    private fun allTextByLocalName(doc: org.w3c.dom.Document, localName: String): List<String> {
        val nodes = doc.getElementsByTagNameNS("*", localName)
        val values = ArrayList<String>(nodes.length)
        for (index in 0 until nodes.length) {
            val text = nodes.item(index).textContent?.trim().orEmpty()
            if (text.isNotEmpty()) values.add(text)
        }
        return values
    }

    private fun cleanText(value: String): String =
        value.replace(Regex("<[^>]+>"), " ")
            .replace(Regex("\\s+"), " ")
            .trim()

    private fun readZipEntry(open: StreamOpener, path: String, maxBytes: Int): ByteArray? {
        val target = normalizeEntryName(path)
        ZipInputStream(BufferedInputStream(open.open(), BUFFER_SIZE)).use { zip ->
            while (true) {
                val entry = zip.nextEntry ?: break
                if (!entry.isDirectory && normalizeEntryName(entry.name).equals(target, ignoreCase = true)) {
                    val bytes = readCurrentEntry(zip, maxBytes)
                    zip.closeEntry()
                    return bytes
                }
                zip.closeEntry()
            }
        }
        return null
    }

    private fun readCurrentEntry(zip: ZipInputStream, maxBytes: Int): ByteArray {
        val out = ByteArrayOutputStream()
        val buffer = ByteArray(16 * 1024)
        var total = 0
        while (true) {
            val read = zip.read(buffer)
            if (read < 0) break
            if (total >= maxBytes) continue
            val allowed = minOf(read, maxBytes - total)
            out.write(buffer, 0, allowed)
            total += allowed
        }
        return out.toByteArray()
    }

    private fun countReadableChars(bytes: ByteArray): Int {
        if (bytes.isEmpty()) return 0
        val stripped = stripMarkup(bytes)
        var count = 0
        for (char in stripped) {
            if (!char.isWhitespace()) count++
        }
        return count
    }

    private fun stripMarkup(bytes: ByteArray): String =
        String(bytes, Charsets.UTF_8)
            .replace(Regex("(?is)<(script|style)[^>]*>.*?</\\1>"), " ")
            .replace(Regex("(?i)<(br|/p|/div|/h[1-6]|/li)[^>]*>"), " ")
            .replace(Regex("<[^>]+>"), " ")
            .replace("&nbsp;", " ")
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")

    private fun readableText(bytes: ByteArray): String =
        stripMarkup(bytes).replace(Regex("\\s+"), " ").trim()

    private fun isXhtml(name: String): Boolean {
        val lower = name.lowercase(Locale.ROOT)
        return lower.endsWith(".xhtml") || lower.endsWith(".html") || lower.endsWith(".htm")
    }

    private fun coverExtensionFor(path: String): String? =
        path.substringAfterLast('.', "").lowercase(Locale.ROOT).takeIf {
            it in setOf("jpg", "jpeg", "png", "webp", "gif", "bmp")
        }

    private fun normalizeEntryName(name: String): String =
        name.replace('\\', '/').trimStart('/').replace(Regex("/+"), "/")

    private fun resolveZipPath(baseDir: String, href: String): String {
        val rawHref = href.substringBefore('#')
        val decoded = URLDecoder.decode(rawHref.replace("+", "%2B"), "UTF-8").replace('\\', '/')
        val combined = when {
            decoded.startsWith("/") -> decoded.trimStart('/')
            baseDir.isEmpty() -> decoded
            else -> "$baseDir/$decoded"
        }
        val segments = ArrayDeque<String>()
        for (segment in combined.split('/')) {
            when (segment) {
                "", "." -> Unit
                ".." -> if (segments.isNotEmpty()) segments.removeLast()
                else -> segments.addLast(segment)
            }
        }
        return segments.joinToString("/")
    }

    companion object {
        const val FORMAT = "EPUB"
        private const val CONTAINER_PATH = "META-INF/container.xml"
        private const val BUFFER_SIZE = 32 * 1024
        private const val MAX_XML_BYTES = 4 * 1024 * 1024
        private const val MAX_COVER_BYTES = 12 * 1024 * 1024
        private const val MAX_XHTML_ENTRY_BYTES = 4 * 1024 * 1024
        private const val CHARS_PER_PAGE = 500
        private const val TEXT_SAMPLE_CHARS = 1000
    }
}
