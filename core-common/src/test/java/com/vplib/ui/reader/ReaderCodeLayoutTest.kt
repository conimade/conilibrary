package com.vplib.ui.reader

import com.vplib.data.parser.ReaderPage
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ReaderCodeLayoutTest {
    private val longLine =
        "let very_long_line = compute_alpha_beta_gamma_delta_epsilon_zeta_eta_theta_iota_kappa_lambda_mu_nu_xi();"

    @Test
    fun wrapOnWrapsLongLineCharacterLevelAndNeverMarksOverflow() {
        val text = "$longLine\nlet y = 2;"
        val layout = ReaderCodeLayout.layout(
            text = text,
            wrap = true,
            showLineNumbers = false,
            fontSizePx = 10f,
            availableWidthPx = 120f,
        )
        assertEquals(2, layout.physicalLineCount)
        assertTrue(layout.lines.size > 2)
        assertTrue(layout.lines.all { !it.overflow })
        assertEquals(0f, layout.overflowExtentPx, 0.0001f)
        assertEquals(0f, layout.gutterWidthPx, 0.0001f)
        assertTrue(layout.lines.all { it.lineNumber == null })

        // Wrapping is character-level and preserves exact source slices:
        // each visual row maps back to `text.substring(start, end)`.
        val firstLineRows = layout.lines.takeWhile { it.startOffset < longLine.length }
        assertEquals(longLine, firstLineRows.joinToString("") { it.text })
        for (row in firstLineRows) {
            assertEquals(longLine.substring(row.startOffset, row.endOffset), row.text)
        }
        val secondRow = layout.lines.last()
        assertEquals("let y = 2;", secondRow.text)
        assertEquals(longLine.length + 1, secondRow.startOffset)
        assertEquals(text.length, secondRow.endOffset)
    }

    @Test
    fun wrapOffKeepsOneSingleLineRowPerPhysicalLineAndMarksOverflow() {
        val text = "$longLine\nlet y = 2;"
        val layout = ReaderCodeLayout.layout(
            text = text,
            wrap = false,
            showLineNumbers = false,
            fontSizePx = 10f,
            availableWidthPx = 120f,
        )
        assertEquals(2, layout.physicalLineCount)
        assertEquals(2, layout.lines.size)
        assertEquals(longLine, layout.lines[0].text)
        assertEquals("let y = 2;", layout.lines[1].text)
        assertTrue(layout.lines[0].overflow)
        assertFalse(layout.lines[1].overflow)
        assertFalse(layout.lines.any { it.continuation })
        assertTrue(layout.overflowExtentPx > 0f)

        // Source offsets remain raw UTF-16 indices into the cleaned code.
        val first = layout.lines[0]
        assertEquals(0, first.startOffset)
        assertEquals(longLine.length, first.endOffset)
        assertEquals(longLine, text.substring(first.startOffset, first.endOffset))
        val second = layout.lines[1]
        assertEquals(longLine.length + 1, second.startOffset)
        assertEquals(text.length, second.endOffset)
        assertEquals("let y = 2;", text.substring(second.startOffset, second.endOffset))
    }

    @Test
    fun lineNumberGutterIsMetadataOnlyAndDoesNotShiftRawOffsets() {
        val text = "fn main() {\n    let x = 1;\n    let y = 2;\n}"
        val font = 10f
        val plain = ReaderCodeLayout.layout(
            text = text,
            wrap = false,
            showLineNumbers = false,
            fontSizePx = font,
            availableWidthPx = 160f,
        )
        val numbered = ReaderCodeLayout.layout(
            text = text,
            wrap = false,
            showLineNumbers = true,
            fontSizePx = font,
            availableWidthPx = 160f,
        )

        assertEquals(4, ReaderCodeLayout.countPhysicalLines(text))
        assertEquals(4, numbered.physicalLineCount)
        assertEquals(4, numbered.lines.size)
        assertEquals(0f, plain.gutterWidthPx, 0.0001f)
        assertEquals(
            ReaderCodeLayout.gutterWidthPx(4, font),
            numbered.gutterWidthPx,
            0.0001f,
        )
        assertTrue(numbered.gutterWidthPx > 0f)
        val width = ReaderCodeLayout.lineNumberTextWidthPx(4, font)
        assertTrue(
            "right-aligned line number width must fit inside gutter",
            width < numbered.gutterWidthPx,
        )
        assertEquals(
            numbered.gutterWidthPx - ReaderCodeLayout.CODE_LINE_NUMBER_GAP_RATIO * font -
                ReaderCodeLayout.CODE_LINE_NUMBER_PADDING_RATIO * font,
            ReaderCodeLayout.CODE_LINE_NUMBER_ADVANCE_RATIO * font,
            0.0001f,
        )

        // Line-number metadata never changes row slices or start/end offsets.
        assertEquals(
            plain.lines.map { Triple(it.startOffset, it.endOffset, it.text) },
            numbered.lines.map { Triple(it.startOffset, it.endOffset, it.text) },
        )
        assertEquals(listOf(1, 2, 3, 4), numbered.lines.map { it.lineNumber })
        // Offsets are raw page offsets: page-local block start + line offset.
        val page = ReaderPage(
            chapterIndex = 0,
            startCharOffset = 100,
            chapterTitle = "第一章",
            text = "前言\n```rust\n$text\n```\n后记",
        )
        val block = ReaderCodeBlockApi.findCodeBlocks(page).single()
        assertEquals(text, block.text)
        assertEquals(100 + page.text.indexOf(text), block.charOffset.toInt())
        for (line in numbered.lines) {
            val absStart = block.startIndex + line.startOffset
            val absEnd = block.startIndex + line.endOffset
            assertEquals(line.text, page.text.substring(absStart, absEnd))
        }
        // Gutter space reduces the body width, so the same long line can only
        // overflow more (never less) when line numbers are shown.
        val wide = "let alpha = beta + gamma + delta + epsilon + zeta + eta + theta + iota;"
        val widePlain = ReaderCodeLayout.layout(wide, false, false, font, 120f)
        val wideNumbered = ReaderCodeLayout.layout(wide, false, true, font, 120f)
        assertTrue(wideNumbered.lines[0].overflow)
        assertTrue(wideNumbered.overflowExtentPx >= widePlain.overflowExtentPx)
        assertTrue(wideNumbered.lines[0].text == wide)
    }

    @Test
    fun wrapOnShowsLineNumberOnlyOnFirstVisualRowOfEachPhysicalLine() {
        val text = "$longLine\nlet y = 2;"
        val layout = ReaderCodeLayout.layout(
            text = text,
            wrap = true,
            showLineNumbers = true,
            fontSizePx = 10f,
            availableWidthPx = 100f,
        )
        val firstLineRows = layout.lines.takeWhile { it.startOffset < longLine.length }
        assertTrue(firstLineRows.size > 1)
        assertEquals(1, firstLineRows.first().lineNumber)
        assertTrue(firstLineRows.drop(1).all { it.lineNumber == null && it.continuation })
        assertEquals(2, layout.lines.last().lineNumber)
        assertEquals(2, layout.physicalLineCount)
        assertEquals(longLine, firstLineRows.joinToString("") { it.text })
    }
}
