package com.vplib.ui.reader

import com.vplib.data.parser.ReaderPage

/**
 * One visual row of a code block on Android.
 *
 * [startOffset]/[endOffset] are UTF-16 indices relative to the owning code
 * block's cleaned [ReaderCodeBlockHit.text], never including line-number
 * glyphs. Continuation rows produced by character-level wrapping carry
 * `lineNumber = null` so only the first visual row of each physical source
 * line shows its number.
 */
data class ReaderCodeVisualLine(
    val text: String,
    val startOffset: Int,
    val endOffset: Int,
    val lineNumber: Int?,
    val overflow: Boolean,
    val continuation: Boolean,
)

/**
 * Pure layout result for one code block body: visual rows, non-selectable
 * gutter geometry and horizontal overflow extent.
 */
data class ReaderCodeBlockLayout(
    val lines: List<ReaderCodeVisualLine>,
    val physicalLineCount: Int,
    val gutterWidthPx: Float,
    val overflowExtentPx: Float,
)

/**
 * Android-side mirror of the Rust `vplib-reader` code block layout rules:
 * - wrapping ON uses character-level wrapping and never marks overflow;
 * - wrapping OFF lays each source line out as one single-line row and marks
 *   rows wider than the available body as horizontally overflowing;
 * - line number gutter width is reserved left of the code body, right-aligned
 *   numbers are metadata only and never change source `char_offset`s.
 */
object ReaderCodeLayout {
    const val CODE_LINE_NUMBER_ADVANCE_RATIO = 0.6f
    const val CODE_LINE_NUMBER_GAP_RATIO = 0.6f
    const val CODE_LINE_NUMBER_PADDING_RATIO = 0.3f

    private data class PhysicalLine(
        val text: String,
        val startOffset: Int,
        val contentEnd: Int,
    )

    fun countPhysicalLines(text: String): Int {
        if (text.isEmpty()) return 0
        var newlines = 0
        var index = 0
        while (index < text.length) {
            val ch = text[index]
            if (ch == '\r') {
                newlines += 1
                if (index + 1 < text.length && text[index + 1] == '\n') index += 1
            } else if (ch == '\n') {
                newlines += 1
            }
            index += 1
        }
        val last = text.last()
        val trailingNewline = last == '\n' || last == '\r'
        return maxOf(1, newlines + if (trailingNewline) 0 else 1)
    }

    fun gutterWidthPx(totalLines: Int, fontSizePx: Float): Float {
        val digits = maxOf(1, totalLines).toString().length.toFloat()
        val font = fontSizePx.coerceAtLeast(1f)
        return (digits * CODE_LINE_NUMBER_ADVANCE_RATIO +
            CODE_LINE_NUMBER_GAP_RATIO +
            CODE_LINE_NUMBER_PADDING_RATIO) * font
    }

    fun lineNumberTextWidthPx(number: Int, fontSizePx: Float): Float {
        val digits = maxOf(1, number).toString().length.toFloat()
        return digits * CODE_LINE_NUMBER_ADVANCE_RATIO * fontSizePx.coerceAtLeast(1f)
    }

    fun charWidthPx(ch: Char, fontSizePx: Float): Float {
        val font = fontSizePx.coerceAtLeast(1f)
        return when {
            ch == '\t' -> 4f * CODE_LINE_NUMBER_ADVANCE_RATIO * font
            isWideChar(ch) -> font
            else -> CODE_LINE_NUMBER_ADVANCE_RATIO * font
        }
    }

    fun textWidthPx(text: String, fontSizePx: Float): Float {
        var width = 0f
        for (ch in text) {
            width += charWidthPx(ch, fontSizePx)
        }
        return width
    }

    /**
     * Lays out [text] (the cleaned code block body without fences) into visual
     * rows. [availableWidthPx] is the full code-block body width before any
     * line-number gutter is subtracted.
     */
    fun layout(
        text: String,
        wrap: Boolean,
        showLineNumbers: Boolean,
        fontSizePx: Float,
        availableWidthPx: Float,
    ): ReaderCodeBlockLayout {
        val font = fontSizePx.coerceAtLeast(1f)
        val width = availableWidthPx.coerceAtLeast(1f)
        val physical = splitPhysicalLines(text)
        val gutter = if (showLineNumbers) gutterWidthPx(physical.size, font) else 0f
        val bodyWidth = (width - gutter).coerceAtLeast(1f)
        val visual = ArrayList<ReaderCodeVisualLine>()
        var overflowExtent = 0f

        physical.forEachIndexed { index, line ->
            val number = index + 1
            val displayNumber = if (showLineNumbers) number else null
            if (wrap) {
                wrapPhysicalLine(line, displayNumber, font, bodyWidth, visual)
            } else {
                val lineWidth = textWidthPx(line.text, font)
                val overflow = lineWidth > bodyWidth + 0.001f
                overflowExtent = maxOf(overflowExtent, (lineWidth - bodyWidth).coerceAtLeast(0f))
                visual.add(
                    ReaderCodeVisualLine(
                        text = line.text,
                        startOffset = line.startOffset,
                        endOffset = line.contentEnd,
                        lineNumber = displayNumber,
                        overflow = overflow,
                        continuation = false,
                    ),
                )
            }
        }

        return ReaderCodeBlockLayout(
            lines = visual,
            physicalLineCount = physical.size,
            gutterWidthPx = gutter,
            overflowExtentPx = if (wrap) 0f else overflowExtent,
        )
    }

    private fun wrapPhysicalLine(
        line: PhysicalLine,
        number: Int?,
        fontPx: Float,
        bodyWidth: Float,
        out: MutableList<ReaderCodeVisualLine>,
    ) {
        if (line.text.isEmpty()) {
            out.add(
                ReaderCodeVisualLine(
                    text = "",
                    startOffset = line.startOffset,
                    endOffset = line.contentEnd,
                    lineNumber = number,
                    overflow = false,
                    continuation = false,
                ),
            )
            return
        }
        var segmentStart = 0
        var currentWidth = 0f
        var first = true
        var index = 0
        while (index < line.text.length) {
            val ch = line.text[index]
            val width = charWidthPx(ch, fontPx)
            if (currentWidth > 0f && currentWidth + width > bodyWidth + 0.001f) {
                val segment = line.text.substring(segmentStart, index)
                out.add(
                    ReaderCodeVisualLine(
                        text = segment,
                        startOffset = line.startOffset + segmentStart,
                        endOffset = line.startOffset + index,
                        lineNumber = if (first) number else null,
                        overflow = false,
                        continuation = !first,
                    ),
                )
                first = false
                segmentStart = index
                currentWidth = 0f
            }
            currentWidth += width
            index += 1
        }
        out.add(
            ReaderCodeVisualLine(
                text = line.text.substring(segmentStart),
                startOffset = line.startOffset + segmentStart,
                endOffset = line.startOffset + line.text.length,
                lineNumber = if (first) number else null,
                overflow = false,
                continuation = !first,
            ),
        )
    }

    private fun splitPhysicalLines(text: String): List<PhysicalLine> {
        if (text.isEmpty()) return emptyList()
        val lines = ArrayList<PhysicalLine>()
        var start = 0
        var index = 0
        while (index <= text.length) {
            val atEnd = index == text.length
            if (atEnd || text[index] == '\n') {
                val contentEnd = if (index > start && text[index - 1] == '\r') index - 1 else index
                val trailingEmpty = atEnd && start == text.length && lines.isNotEmpty()
                if (!trailingEmpty) {
                    lines.add(PhysicalLine(text.substring(start, contentEnd), start, contentEnd))
                }
                start = index + 1
            }
            index += 1
        }
        return lines.ifEmpty { listOf(PhysicalLine("", 0, 0)) }
    }

    private fun isWideChar(ch: Char): Boolean {
        val code = ch.code
        return code in 0x1100..0x115F ||
            code in 0x2E80..0xA4CF ||
            code in 0xAC00..0xD7A3 ||
            code in 0xF900..0xFAFF ||
            code in 0xFE30..0xFE4F ||
            code in 0xFF00..0xFF60 ||
            code in 0xFFE0..0xFFE6
    }
}

/** One display segment of an Android reader page. */
sealed interface ReaderPageSegment {
    val startIndex: Int
    val endIndex: Int

    data class Prose(override val startIndex: Int, override val endIndex: Int) : ReaderPageSegment

    data class Code(
        override val startIndex: Int,
        override val endIndex: Int,
        val block: ReaderCodeBlockHit,
    ) : ReaderPageSegment
}

/**
 * Splits [text] into prose and code-body ranges without dropping or rewriting
 * any character: each returned code segment's `[startIndex, endIndex)` still
 * maps to the exact original page text offsets returned by
 * [ReaderCodeBlockApi].
 */
fun segmentReaderPage(text: String, blocks: List<ReaderCodeBlockHit>): List<ReaderPageSegment> {
    if (text.isEmpty()) return emptyList()
    val segments = ArrayList<ReaderPageSegment>()
    var cursor = 0
    for (block in blocks.sortedBy { it.startIndex }) {
        val start = block.startIndex.coerceIn(0, text.length)
        val end = block.endIndex.coerceIn(start, text.length)
        if (start < cursor) continue
        if (start > cursor) {
            segments.add(ReaderPageSegment.Prose(cursor, start))
        }
        if (end > start && text.substring(start, end) == block.text) {
            segments.add(ReaderPageSegment.Code(start, end, block))
            cursor = end
        }
    }
    if (cursor < text.length) {
        segments.add(ReaderPageSegment.Prose(cursor, text.length))
    }
    return segments
}
