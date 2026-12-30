package com.vplib.ui.reader

import com.vplib.data.parser.ReaderPage
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ReaderCodeBlockTest {
    @Test
    fun fencedBlockReturnsNormalizedLanguageAndExactWholeCleanedText() {
        val body = "fn main() {\n    println!(\"hi\");\n}"
        val text = "引言\n```RUST extra\n$body\n```\n后记"
        val page = ReaderPage(
            chapterIndex = 2,
            startCharOffset = 100,
            chapterTitle = "第二章",
            text = text,
        )
        val hit = ReaderCodeBlockApi.codeBlockAt(page, text.indexOf("println") + 2)
        requireNotNull(hit)
        assertEquals("rust", hit.language)
        assertEquals(body, hit.text)
        assertEquals(text.indexOf(body), hit.startIndex)
        assertEquals(text.indexOf(body) + body.length, hit.endIndex)
        assertEquals(body, text.substring(hit.startIndex, hit.endIndex))
        assertEquals(100 + text.indexOf(body), hit.charOffset)

        // Long-press on the fences also resolves the whole block.
        assertTrue(ReaderCodeBlockApi.codeBlockAt(page, text.indexOf("```RUST"))?.text == body)
        assertTrue(ReaderCodeBlockApi.codeBlockAt(page, text.lastIndexOf("```"))?.text == body)
        // Outside the block returns null.
        assertNull(ReaderCodeBlockApi.codeBlockAt(page, 1))
        assertNull(ReaderCodeBlockApi.codeBlockAt(page, text.length))
        assertNull(ReaderCodeBlockApi.codeBlockAt(page, -1))
    }

    @Test
    fun fencedBlockSupportsCrLfTildeAndUnknownLanguage() {
        val text = "before\r\n~~~\r\nGO := 1\r\n~~~\r\nafter"
        val hit = ReaderCodeBlockApi.codeBlockAt(text, text.indexOf("GO"))
        requireNotNull(hit)
        assertNull(hit.language)
        assertEquals("GO := 1", hit.text)
        assertEquals("GO := 1", text.substring(hit.startIndex, hit.endIndex))
        assertEquals(text.indexOf("GO := 1"), hit.charOffset)

        val emptyLanguageFence = "```\nplain();\n```"
        val second = ReaderCodeBlockApi.codeBlockAt(emptyLanguageFence, 8)
        requireNotNull(second)
        assertNull(second.language)
        assertEquals("plain();", second.text)
    }

    @Test
    fun strippedEpubCodeLinesAreGroupedAndLanguageInferred() {
        val text = "这是说明文字。\npackage main\nfunc main() {\n    fmt.Println(\"hi\")\n}\n这是后记段落。"
        val page = ReaderPage(
            chapterIndex = 0,
            startCharOffset = 20,
            chapterTitle = "第一章",
            text = text,
        )
        val hit = ReaderCodeBlockApi.codeBlockAt(page, text.indexOf("fmt.Println"))
        requireNotNull(hit)
        assertEquals("go", hit.language)
        assertEquals("package main\nfunc main() {\n    fmt.Println(\"hi\")\n}", hit.text)
        assertEquals(20 + text.indexOf("package main"), hit.charOffset)
        assertNull(ReaderCodeBlockApi.codeBlockAt(page, text.indexOf("说明文字")))
        assertNull(ReaderCodeBlockApi.codeBlockAt(page, text.indexOf("后记")))
    }

    @Test
    fun indentedCodeRunIsDetectedWithoutLanguage() {
        val text = "普通段落。\n    let x = 1;\n    let y = x + 2;\n普通段落结束。"
        val hit = ReaderCodeBlockApi.codeBlockAt(text, text.indexOf("let y"))
        requireNotNull(hit)
        assertEquals("    let x = 1;\n    let y = x + 2;", hit.text)
        assertEquals(text.indexOf("    let x"), hit.startIndex)
        assertEquals(text.indexOf("\n普通段落结束"), hit.endIndex)
    }
}
