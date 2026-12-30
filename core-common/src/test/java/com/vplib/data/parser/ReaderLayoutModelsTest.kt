package com.vplib.data.parser

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.vplib.ReaderBlockDto
import uniffi.vplib.ReaderBookDto
import uniffi.vplib.ReaderInlineSpanDto
import uniffi.vplib.ReaderPageDto

class ReaderLayoutModelsTest {
    @Test
    fun mapsRustStyledBlocksIntoReaderPages() {
        val dto = ReaderBookDto(
            title = "测试书",
            author = "作者",
            format = "EPUB",
            error = "",
            pages = listOf(
                ReaderPageDto(
                    chapterIndex = 0u,
                    pageIndex = 0u,
                    chapterTitle = "第一章",
                    startCharOffset = 0u,
                    endCharOffset = 10u,
                    text = "标题\n正文",
                    blocks = listOf(
                        ReaderBlockDto(
                            kind = "heading",
                            headingLevel = 1u,
                            language = "",
                            text = "标题",
                            spans = listOf(
                                ReaderInlineSpanDto(
                                    text = "标题",
                                    bold = true,
                                    italic = false,
                                    monospace = false,
                                    superscript = false,
                                    subscript = false,
                                    colorHex = "#112233",
                                    fontSizePercent = 100.0,
                                ),
                            ),
                            align = "center",
                            fontSizePercent = 155.0,
                            firstLineIndentEm = 0.0,
                            leftIndentEm = 0.0,
                            marginTopEm = 0.9,
                            marginBottomEm = 0.0,
                            bold = true,
                            italic = false,
                            monospace = false,
                            charOffset = 0uL,
                            paddingTopPx = 0.0,
                            paddingRightPx = 0.0,
                            paddingBottomPx = 0.0,
                            paddingLeftPx = 0.0,
                            borderLeftPx = 0.0,
                            imageSrc = "",
                            imageData = byteArrayOf(),
                            imageWidthPx = 0.0,
                            imageHeightPx = 0.0,
                        ),
                        ReaderBlockDto(
                            kind = "paragraph",
                            headingLevel = 0u,
                            language = "",
                            text = "正文",
                            spans = listOf(
                                ReaderInlineSpanDto(
                                    text = "正文",
                                    bold = false,
                                    italic = true,
                                    monospace = false,
                                    superscript = false,
                                    subscript = false,
                                    colorHex = "",
                                    fontSizePercent = 100.0,
                                ),
                            ),
                            align = "justify",
                            fontSizePercent = 100.0,
                            firstLineIndentEm = 2.0,
                            leftIndentEm = 0.0,
                            marginTopEm = 0.65,
                            marginBottomEm = 0.0,
                            bold = false,
                            italic = false,
                            monospace = false,
                            charOffset = 3uL,
                            paddingTopPx = 0.0,
                            paddingRightPx = 0.0,
                            paddingBottomPx = 0.0,
                            paddingLeftPx = 0.0,
                            borderLeftPx = 0.0,
                            imageSrc = "",
                            imageData = byteArrayOf(),
                            imageWidthPx = 0.0,
                            imageHeightPx = 0.0,
                        ),
                    ),
                ),
            ),
        )

        val layout = dto.toReaderLayout(fallbackTitle = "回退书名", fallbackAuthor = "回退作者")

        assertEquals("测试书", layout.document.title)
        assertEquals("作者", layout.document.author)
        assertEquals(1, layout.document.chapters.size)
        assertEquals("第一章", layout.document.chapters.single().title)
        val page = layout.pages.single()
        assertEquals(2, page.blocks.size)
        val heading = page.blocks[0]
        assertEquals("heading", heading.kind)
        assertEquals(1, heading.headingLevel)
        assertEquals(ReaderTextAlign.CENTER, heading.align)
        assertEquals(155f, heading.fontSizePercent, 0.01f)
        assertTrue(heading.bold)
        assertEquals("#112233", heading.spans.single().colorHex)
        val paragraph = page.blocks[1]
        assertEquals(ReaderTextAlign.JUSTIFY, paragraph.align)
        assertEquals(2f, paragraph.firstLineIndentEm, 0.01f)
        assertTrue(paragraph.spans.single().italic)
        assertFalse(paragraph.bold)
    }

    @Test
    fun rejectsRustLoadErrorsAndEmptyBooks() {
        assertThrows(IllegalStateException::class.java) {
            ReaderBookDto("", "", "", "EPUB 解析失败", emptyList()).toReaderLayout("书", "")
        }
        assertThrows(IllegalStateException::class.java) {
            ReaderBookDto("书", "", "EPUB", "", emptyList()).toReaderLayout("书", "")
        }
    }
}
