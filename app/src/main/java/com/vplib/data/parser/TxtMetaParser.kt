package com.vplib.data.parser

import java.io.BufferedReader
import java.io.ByteArrayOutputStream
import java.io.InputStreamReader
import java.nio.charset.Charset
import java.nio.charset.StandardCharsets

/**
 * Plain-text metadata parser with UTF-8 / UTF-16 BOM / GB18030 detection.
 *
 * Reads text as a stream (never loading the whole file into memory), extracts
 * explicit 书名/作者 header lines when present and otherwise falls back to the
 * filename, and estimates pages from the non-whitespace character count.
 */
class TxtMetaParser {
    fun parse(open: StreamOpener, fallbackTitle: String): BookMetadata {
        val sample = open.open().use { input ->
            val out = ByteArrayOutputStream()
            val buffer = ByteArray(SAMPLE_BYTES)
            var remaining = SAMPLE_BYTES
            while (remaining > 0) {
                val read = input.read(buffer, 0, minOf(buffer.size, remaining))
                if (read < 0) break
                out.write(buffer, 0, read)
                remaining -= read
            }
            out.toByteArray()
        }
        val detected = detectCharset(sample)

        var title = ""
        var author = ""
        var chars = 0L
        val headerLines = ArrayList<String>(HEADER_SCAN_LINES)
        val sampleText = String(sample, detected.charset).removePrefix("\uFEFF")
        val hasCjk = CJK_REGEX.containsMatchIn(sampleText)

        BufferedReader(InputStreamReader(open.open(), detected.charset)).use { reader ->
            var lineIndex = 0
            while (true) {
                val line = reader.readLine() ?: break
                val trimmed = line.trim().removePrefix("\uFEFF")
                if (lineIndex < HEADER_SCAN_LINES && trimmed.isNotEmpty()) {
                    headerLines.add(trimmed)
                }
                chars += line.count { !it.isWhitespace() }
                lineIndex++
            }
        }

        for (line in headerLines) {
            if (title.isEmpty()) {
                TITLE_LINE_REGEX.matchEntire(line)?.groupValues?.getOrNull(1)?.trim()?.let {
                    if (it.isNotEmpty()) title = it
                }
            }
            if (author.isEmpty()) {
                AUTHOR_LINE_REGEX.matchEntire(line)?.groupValues?.getOrNull(1)?.trim()?.let {
                    if (it.isNotEmpty()) author = it
                }
            }
        }
        if (title.isEmpty()) {
            val first = headerLines.firstOrNull()
            if (first != null) {
                val wrapped = BOOK_TITLE_REGEX.find(first)?.groupValues?.getOrNull(1)?.trim()
                if (!wrapped.isNullOrEmpty()) title = wrapped
            }
        }
        if (title.isEmpty()) title = fallbackTitle

        val language = when {
            detected.charset.name().startsWith("UTF-16") -> "zh"
            detected.charset == CHARSET_GB18030 -> "zh"
            hasCjk -> "zh"
            else -> "en"
        }
        val pageCount = maxOf(1, ((chars + CHARS_PER_PAGE - 1) / CHARS_PER_PAGE).toInt())

        return BookMetadata(
            title = title,
            author = author,
            language = language,
            pageCount = pageCount,
            format = FORMAT,
            textSample = sampleText.trim().take(TEXT_SAMPLE_CHARS),
        )
    }

    private data class DetectedCharset(val charset: Charset, val bomLength: Int)

    private fun detectCharset(bytes: ByteArray): DetectedCharset {
        if (bytes.size >= 3 && (bytes[0].toInt() and 0xFF) == 0xEF &&
            (bytes[1].toInt() and 0xFF) == 0xBB && (bytes[2].toInt() and 0xFF) == 0xBF
        ) {
            return DetectedCharset(StandardCharsets.UTF_8, 3)
        }
        if (bytes.size >= 2 && (bytes[0].toInt() and 0xFF) == 0xFF &&
            (bytes[1].toInt() and 0xFF) == 0xFE
        ) {
            return DetectedCharset(StandardCharsets.UTF_16LE, 2)
        }
        if (bytes.size >= 2 && (bytes[0].toInt() and 0xFF) == 0xFE &&
            (bytes[1].toInt() and 0xFF) == 0xFF
        ) {
            return DetectedCharset(StandardCharsets.UTF_16BE, 2)
        }
        val utf8Attempt = String(bytes, StandardCharsets.UTF_8)
        return if (utf8Attempt.contains('\uFFFD')) {
            DetectedCharset(CHARSET_GB18030, 0)
        } else {
            DetectedCharset(StandardCharsets.UTF_8, 0)
        }
    }

    companion object {
        const val FORMAT = "TXT"
        private const val SAMPLE_BYTES = 64 * 1024
        private const val HEADER_SCAN_LINES = 30
        private const val CHARS_PER_PAGE = 500
        private const val TEXT_SAMPLE_CHARS = 1000
        private val CHARSET_GB18030: Charset = Charset.forName("GB18030")
        private val CJK_REGEX = Regex("[\\u4e00-\\u9fff]")
        private val TITLE_LINE_REGEX = Regex("^(?:书名|标题)[:：]\\s*(.+)$")
        private val AUTHOR_LINE_REGEX = Regex("^(?:作者|作\\s*者)[:：]\\s*(.+)$")
        private val BOOK_TITLE_REGEX = Regex("《([^》]+)》")
    }
}
