package com.vplib.data.parser

import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets

/**
 * Lightweight PDF metadata parser.
 *
 * Extracts the document information dictionary entries (/Title, /Author,
 * /Subject, /Lang) and counts page objects (/Type /Page) without any native
 * dependency. Malformed or encrypted PDFs degrade gracefully with filename
 * fallbacks rather than failing the whole import batch.
 */
class PdfMetaParser {
    fun parse(input: InputStream, fallbackTitle: String): BookMetadata {
        val text = String(input.readBytes(), StandardCharsets.ISO_8859_1)
        val title = extractInfoString(text, "Title").ifBlank { fallbackTitle }.trim()
        val author = extractInfoString(text, "Author").trim()
        val subject = extractInfoString(text, "Subject").trim()
        val language = extractInfoString(text, "Lang").trim()
        val pages = countPages(text)
        return BookMetadata(
            title = title,
            author = author,
            language = language,
            description = subject,
            pageCount = pages,
            format = FORMAT,
            subject = subject,
        )
    }

    private fun countPages(text: String): Int {
        val directPages = PAGE_OBJECT_REGEX.findAll(text).count()
        if (directPages > 0) return directPages
        val treeCount = PAGE_COUNT_REGEX.findAll(text)
            .mapNotNull { it.groupValues[1].toIntOrNull() }
            .filter { it > 0 && it < 100_000 }
            .maxOrNull()
        return treeCount ?: 1
    }

    private fun extractInfoString(text: String, key: String): String {
        val keyRegex = Regex("/" + Regex.escape(key) + "\\b")
        var match = keyRegex.find(text)
        while (match != null) {
            var cursor = match.range.last + 1
            while (cursor < text.length && text[cursor].isWhitespace()) cursor++
            if (cursor < text.length) {
                val parsed = when (text[cursor]) {
                    '(' -> parseLiteralString(text, cursor)
                    '<' -> parseHexString(text, cursor)
                    else -> null
                }
                if (parsed != null) {
                    val value = decodePdfBytes(parsed.first).trim()
                    if (value.isNotEmpty()) return value
                }
            }
            match = keyRegex.find(text, match.range.last + 1)
        }
        return ""
    }

    private fun parseLiteralString(text: String, start: Int): Pair<ByteArray, Int>? {
        if (start >= text.length || text[start] != '(') return null
        val out = ByteArrayOutputStream()
        var depth = 1
        var index = start + 1
        while (index < text.length && depth > 0) {
            val char = text[index]
            when (char) {
                '\\' -> {
                    index++
                    if (index >= text.length) break
                    val escaped = text[index]
                    when (escaped) {
                        'n' -> out.write('\n'.code)
                        'r' -> out.write('\r'.code)
                        't' -> out.write('\t'.code)
                        'b' -> out.write('\b'.code)
                        'f' -> out.write(12)
                        '(', ')', '\\' -> out.write(escaped.code and 0xFF)
                        '\r' -> if (index + 1 < text.length && text[index + 1] == '\n') index++
                        '\n' -> Unit
                        in '0'..'7' -> {
                            var octal = escaped - '0'
                            var digits = 1
                            while (digits < 3 && index + 1 < text.length &&
                                text[index + 1] in '0'..'7'
                            ) {
                                index++
                                octal = octal * 8 + (text[index] - '0')
                                digits++
                            }
                            out.write(octal and 0xFF)
                        }
                        else -> out.write(escaped.code and 0xFF)
                    }
                }
                '(' -> {
                    depth++
                    out.write('('.code)
                }
                ')' -> {
                    depth--
                    if (depth > 0) out.write(')'.code)
                }
                else -> out.write(char.code and 0xFF)
            }
            index++
        }
        if (depth != 0) return null
        return out.toByteArray() to index
    }

    private fun parseHexString(text: String, start: Int): Pair<ByteArray, Int>? {
        if (start >= text.length || text[start] != '<') return null
        val end = text.indexOf('>', start + 1)
        if (end < 0) return null
        val hex = text.substring(start + 1, end).filter { !it.isWhitespace() }
        if (hex.any { it.digitToIntOrNull(16) == null }) return null
        val normalized = if (hex.length % 2 == 1) hex + "0" else hex
        val bytes = ByteArray(normalized.length / 2) { index ->
            normalized.substring(index * 2, index * 2 + 2).toInt(16).toByte()
        }
        return bytes to (end + 1)
    }

    private fun decodePdfBytes(bytes: ByteArray): String {
        if (bytes.size >= 2) {
            val b0 = bytes[0].toInt() and 0xFF
            val b1 = bytes[1].toInt() and 0xFF
            if (b0 == 0xFE && b1 == 0xFF) {
                return String(bytes, 2, bytes.size - 2, StandardCharsets.UTF_16BE)
            }
            if (b0 == 0xFF && b1 == 0xFE) {
                return String(bytes, 2, bytes.size - 2, StandardCharsets.UTF_16LE)
            }
        }
        return try {
            val decoder = StandardCharsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT)
            decoder.decode(ByteBuffer.wrap(bytes)).toString()
        } catch (_: CharacterCodingException) {
            String(bytes, StandardCharsets.ISO_8859_1)
        }
    }

    companion object {
        const val FORMAT = "PDF"
        private val PAGE_OBJECT_REGEX = Regex("/Type\\s*/Page(?![sA-Za-z])")
        private val PAGE_COUNT_REGEX = Regex("/Count\\s+(\\d+)")
    }
}
