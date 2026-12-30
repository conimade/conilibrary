package com.vplib.ui.reader

import com.vplib.data.parser.ReaderPage
import java.util.Locale

/**
 * Whole-block code query result used by the Android long-press reader menu.
 *
 * Mirrors the Rust `CodeBlockHit` contract: [language] is a normalized
 * lowercase tag (when known) and [text] is the complete cleaned code block,
 * character-for-character equal to `text.substring(startIndex, endIndex)`.
 */
data class ReaderCodeBlockHit(
    val language: String?,
    val text: String,
    val startIndex: Int,
    val endIndex: Int,
    val charOffset: Int,
)

/**
 * Android-side `code_block_at` query API for plain-text reader pages.
 *
 * The desktop and shared reader engine operate on the sanitized semantic
 * blocks from `vplib-reader`; Android pages arrive as plain text, so this
 * helper resolves whole blocks from the current page text at a character
 * offset (for example the offset returned by a Compose long-press hit test).
 */
object ReaderCodeBlockApi {
    private const val MAX_LANGUAGE_LABEL = 12

    /**
     * Returns the whole code block under [charOffsetInPage] (page-local UTF-16
     * character index), with `charOffset` translated to the absolute chapter
     * offset (`page.startCharOffset + startIndex`).
     */
    fun codeBlockAt(page: ReaderPage, charOffsetInPage: Int): ReaderCodeBlockHit? {
        val hit = codeBlockAt(page.text, charOffsetInPage) ?: return null
        return hit.copy(charOffset = page.startCharOffset + hit.startIndex)
    }

    /**
     * Enumerates the disjoint whole code blocks on [page] in reading order.
     * Returned `startIndex`/`endIndex` are page-local code-body ranges whose
     * substring equals each hit's cleaned `text`; surrounding fence lines stay
     * in the page's prose ranges.
     */
    fun findCodeBlocks(page: ReaderPage): List<ReaderCodeBlockHit> {
        val text = page.text
        if (text.isEmpty()) return emptyList()
        val found = ArrayList<ReaderCodeBlockHit>()
        val seen = HashSet<Pair<Int, Int>>()
        var cursor = 0
        while (cursor < text.length) {
            val hit = codeBlockAt(text, cursor)
            if (hit != null) {
                val key = hit.startIndex to hit.endIndex
                if (hit.startIndex >= 0 && hit.endIndex <= text.length && seen.add(key)) {
                    found.add(hit.copy(charOffset = page.startCharOffset + hit.startIndex))
                }
                cursor = maxOf(cursor + 1, hit.endIndex)
            } else {
                cursor += 1
            }
        }
        return found.sortedBy { it.startIndex }
    }

    /**
     * Returns the whole code block under [charOffset] in [text], or null when
     * the point is outside any recognized code block. Supports Markdown-style
     * fenced blocks (with optional language info string) and indented or
     * heuristic code-line runs left after EPUB plain-text extraction.
     */
    fun codeBlockAt(text: String, charOffset: Int): ReaderCodeBlockHit? {
        if (text.isEmpty() || charOffset !in 0..text.length) return null
        val lines = splitLines(text)
        if (lines.isEmpty()) return null

        // 1. Fenced blocks: ```lang ... ``` or ~~~lang ... ~~~.
        var index = 0
        while (index < lines.size) {
            val opening = lines[index]
            val fence = opening.fence()
            if (fence == null) {
                index += 1
                continue
            }
            var closingIndex = -1
            var cursor = index + 1
            while (cursor < lines.size) {
                if (lines[cursor].isClosingFence(fence)) {
                    closingIndex = cursor
                    break
                }
                cursor += 1
            }
            if (closingIndex < 0) {
                index += 1
                continue
            }
            val closing = lines[closingIndex]
            if (charOffset in opening.start..closing.endInclusive()) {
                var bodyStart = if (index + 1 < lines.size) lines[index + 1].start else closing.start
                var bodyEnd = closing.start
                if (bodyEnd > bodyStart && text[bodyEnd - 1] == '\n') bodyEnd -= 1
                if (bodyEnd > bodyStart && text[bodyEnd - 1] == '\r') bodyEnd -= 1
                if (bodyStart > bodyEnd) bodyStart = bodyEnd
                val language = normalizeLanguage(fence.info)
                return ReaderCodeBlockHit(
                    language = language,
                    text = text.substring(bodyStart, bodyEnd),
                    startIndex = bodyStart,
                    endIndex = bodyEnd,
                    charOffset = bodyStart,
                )
            }
            index = closingIndex + 1
        }

        // 2. Heuristic code run from EPUB plain-text extraction (line trims).
        // Checked before indented runs so a single indented code line inside a
        // contiguous stripped code block does not hijack the whole block.
        val heuristic = heuristicCodeRun(text, lines, charOffset)
        if (heuristic != null) return heuristic

        // 3. Indented code run (four spaces or a tab prefix).
        return indentedCodeRun(text, lines, charOffset)
    }

    private data class Line(
        val start: Int,
        val contentEnd: Int,
        val raw: String,
    ) {
        fun endInclusive(): Int = if (contentEnd > start) contentEnd - 1 else start
    }

    private data class FenceInfo(
        val marker: Char,
        val length: Int,
        val info: String,
    )

    private fun splitLines(text: String): List<Line> {
        val lines = ArrayList<Line>()
        var cursor = 0
        while (cursor <= text.length) {
            val newline = text.indexOf('\n', cursor)
            val contentEnd = if (newline < 0) text.length else newline
            val next = if (newline < 0) text.length + 1 else newline + 1
            val raw = text.substring(cursor, contentEnd).removeSuffix("\r")
            lines.add(Line(cursor, contentEnd, raw))
            if (newline < 0) break
            cursor = next
        }
        return lines
    }

    private fun Line.fence(): FenceInfo? {
        val lead = raw.takeWhile { it == ' ' }
        if (lead.length > 3) return null
        val trimmed = raw.substring(lead.length)
        val marker = trimmed.firstOrNull() ?: return null
        if (marker != '`' && marker != '~') return null
        val length = trimmed.takeWhile { it == marker }.length
        if (length < 3) return null
        val info = trimmed.substring(length).trim()
        if (marker == '`' && info.contains('`')) return null
        return FenceInfo(marker, length, info)
    }

    private fun Line.isClosingFence(fence: FenceInfo): Boolean {
        val lead = raw.takeWhile { it == ' ' }
        if (lead.length > 3) return false
        val trimmed = raw.substring(lead.length)
        if (trimmed.isEmpty() || trimmed[0] != fence.marker) return false
        return trimmed.all { it == fence.marker } && trimmed.length >= fence.length
    }

    private fun normalizeLanguage(info: String): String? {
        val token = info.trim().split(Regex("\\s+")).firstOrNull()?.trim() ?: return null
        if (token.isEmpty()) return null
        val normalized = token
            .lowercase(Locale.ROOT)
            .filter { it.isLetterOrDigit() || it == '+' || it == '#' || it == '-' || it == '_' }
        if (normalized.isEmpty()) return null
        return normalized.take(MAX_LANGUAGE_LABEL)
    }

    private fun indentedCodeRun(text: String, lines: List<Line>, charOffset: Int): ReaderCodeBlockHit? {
        fun isIndented(line: Line): Boolean =
            line.raw.startsWith("    ") || line.raw.startsWith("\t")

        var index = 0
        while (index < lines.size) {
            if (!isIndented(lines[index])) {
                index += 1
                continue
            }
            val start = index
            var end = index
            var cursor = index + 1
            var sawContent = lines[index].raw.isNotBlank()
            while (cursor < lines.size) {
                if (isIndented(lines[cursor])) {
                    if (lines[cursor].raw.isNotBlank()) sawContent = true
                    end = cursor
                    cursor += 1
                } else if (lines[cursor].raw.isBlank()) {
                    var lookahead = cursor + 1
                    while (lookahead < lines.size && lines[lookahead].raw.isBlank()) lookahead += 1
                    if (lookahead < lines.size && isIndented(lines[lookahead])) {
                        cursor = lookahead
                    } else {
                        break
                    }
                } else {
                    break
                }
            }
            if (sawContent) {
                while (end > start && lines[end].raw.isBlank()) end -= 1
                val blockStart = lines[start].start
                val blockEnd = lines[end].contentEnd
                if (charOffset in blockStart..lines[end].endInclusive()) {
                    val blockText = text.substring(blockStart, blockEnd)
                    return ReaderCodeBlockHit(
                        language = inferLanguage(blockText),
                        text = blockText,
                        startIndex = blockStart,
                        endIndex = blockEnd,
                        charOffset = blockStart,
                    )
                }
            }
            index = cursor
        }
        return null
    }

    private fun heuristicCodeRun(text: String, lines: List<Line>, charOffset: Int): ReaderCodeBlockHit? {
        var index = 0
        while (index < lines.size) {
            if (!isCodeLikeLine(lines[index].raw)) {
                index += 1
                continue
            }
            val start = index
            var end = index
            var cursor = index + 1
            while (cursor < lines.size && isCodeLikeLine(lines[cursor].raw)) {
                end = cursor
                cursor += 1
            }
            val blockStart = lines[start].start
            val blockEnd = lines[end].contentEnd
            val cleaned = text.substring(blockStart, blockEnd)
            val strongEnough = (end > start && cleaned.length >= 8) ||
                STRONG_CODE_PATTERN.containsMatchIn(cleaned)
            if (strongEnough && charOffset in blockStart..lines[end].endInclusive()) {
                return ReaderCodeBlockHit(
                    language = inferLanguage(cleaned),
                    text = cleaned,
                    startIndex = blockStart,
                    endIndex = blockEnd,
                    charOffset = blockStart,
                )
            }
            index = cursor
        }
        return null
    }

    private fun isCodeLikeLine(raw: String): Boolean {
        val line = raw.trim()
        if (line.isEmpty()) return false
        if (line.startsWith("//") || line.startsWith("/*") || line.startsWith("*") ||
            line.startsWith("#include") || line.startsWith("#define")
        ) {
            return true
        }
        if (STRONG_LINE_START.containsMatchIn(line)) return true
        if (line.endsWith(";") || line.endsWith("{") || line.endsWith("}")) return true
        if (line.contains("=>") || line.contains("->") || line.contains("::") ||
            line.contains("()") || line.contains("==") || line.contains("!=")
        ) {
            return true
        }
        // Assignment statements such as `let x = 1` / `x = compute()`.
        return ASSIGNMENT_PATTERN.containsMatchIn(line) && !line.any { it.code > 0x7F }
    }

    private fun inferLanguage(code: String): String? {
        val lower = code.lowercase(Locale.ROOT)
        return when {
            lower.contains("package main") || lower.contains("func ") && lower.contains("fmt.") -> "go"
            lower.contains("fn main") || lower.contains("println!") ||
                (lower.contains("fn ") && lower.contains("let ")) -> "rust"
            lower.contains("fun main") || lower.contains("val ") && lower.contains("println(") -> "kotlin"
            lower.contains("def ") && lower.contains(":") ||
                lower.contains("import ") && !lower.contains(";") && lower.contains("print(") -> "python"
            lower.contains("#include") || lower.contains("std::cout") -> "cpp"
            lower.contains("function ") || lower.contains("const ") ||
                lower.contains("console.log") || lower.contains("=>") -> "javascript"
            lower.contains("public class") || lower.contains("system.out") -> "java"
            else -> null
        }
    }

    private val STRONG_LINE_START = Regex(
        "^(package|import|func|fn|let|const|var|def|class|struct|enum|impl|trait|interface|" +
            "public|private|protected|static|return|if|else|for|while|switch|case|match|" +
            "fun|val|using|namespace|#include|#define|fmt\\.|console\\.|println\\!?|print\\()\\b"
    )
    private val ASSIGNMENT_PATTERN = Regex(
        "^[A-Za-z_][A-Za-z0-9_.\\[\\]]*\\s*(:=|=|\\+=|-=|\\*=)\\s*.+$"
    )
    private val STRONG_CODE_PATTERN = Regex(
        "(^|\\n)\\s*(func |package |fn |let mut |#include|def |fun |public class)|=>|println!|console\\.log|fmt\\."
    )
}
