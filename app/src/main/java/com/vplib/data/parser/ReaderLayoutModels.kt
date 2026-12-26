package com.vplib.data.parser

import uniffi.vplib.ReaderBlockDto
import uniffi.vplib.ReaderBookDto
import uniffi.vplib.ReaderInlineSpanDto
import uniffi.vplib.ReaderPageDto

/** Horizontal alignment resolved by the Rust CSS cascade. */
enum class ReaderTextAlign {
    LEFT,
    CENTER,
    RIGHT,
    JUSTIFY,
}

/** One styled inline run emitted by the Rust reader engine. */
data class ReaderInlineSpan(
    val text: String,
    val bold: Boolean = false,
    val italic: Boolean = false,
    val monospace: Boolean = false,
    val superscript: Boolean = false,
    val subscript: Boolean = false,
    val colorHex: String = "",
    val fontSizePercent: Float = 100f,
)

/**
 * One block-level paragraph/heading/list/code block laid out by Rust
 * `vplib-reader`. All styling values are already resolved from the EPUB CSS
 * cascade; the Android Compose reader must render them as-is instead of
 * stripping HTML to plain text.
 */
data class ReaderBlock(
    val kind: String,
    val headingLevel: Int = 0,
    val language: String = "",
    val spans: List<ReaderInlineSpan>,
    val align: ReaderTextAlign = ReaderTextAlign.LEFT,
    val fontSizePercent: Float = 100f,
    val firstLineIndentEm: Float = 0f,
    val leftIndentEm: Float = 0f,
    val marginTopEm: Float = 0f,
    val marginBottomEm: Float = 0f,
    val bold: Boolean = false,
    val italic: Boolean = false,
    val monospace: Boolean = false,
    val charOffset: Long = 0L,
    // CSS box metrics in layout pixels (1px = 1/density dp) matching Rust.
    val paddingTopPx: Float = 0f,
    val paddingRightPx: Float = 0f,
    val paddingBottomPx: Float = 0f,
    val paddingLeftPx: Float = 0f,
    val borderLeftPx: Float = 0f,
    // Image blocks (`kind == "image"`): encoded bytes carried from the EPUB
    // archive and the fitted display box computed by the Rust layout engine.
    val imageSrc: String = "",
    val imageData: ByteArray = ByteArray(0),
    val imageWidthPx: Float = 0f,
    val imageHeightPx: Float = 0f,
) {
    val text: String
        get() = spans.joinToString("") { it.text }
}

/** Initial layout used before Compose reports the real viewport metrics. */
val DefaultReaderLayoutSpec = ReaderLayoutSpec(
    widthPx = 360,
    heightPx = 640,
    fontSizePx = 18f,
    lineHeight = 1.5f,
    codeBlockWrap = true,
    showCodeLineNumbers = false,
)

/** Viewport/typography inputs handed to the Rust paginator. */
data class ReaderLayoutSpec(
    val widthPx: Int,
    val heightPx: Int,
    val fontSizePx: Float,
    val lineHeight: Float = 1.5f,
    val codeBlockWrap: Boolean = true,
    val showCodeLineNumbers: Boolean = false,
)

/** Result of loading + paginating a book through Rust `vplib-reader`. */
data class RustReaderLayout(
    val document: BookDocument,
    val pages: List<ReaderPage>,
)

/**
 * Converts the UniFFI DTO returned by `VplibRuntime.loadReaderBook` into the
 * Android reader models. Throws when Rust reported a load/layout error.
 */
fun ReaderBookDto.toReaderLayout(
    fallbackTitle: String,
    fallbackAuthor: String,
): RustReaderLayout {
    if (error.isNotBlank()) {
        throw IllegalStateException(error)
    }
    if (pages.isEmpty()) {
        throw IllegalStateException("Rust 排版引擎没有返回任何页面")
    }
    val readerPages = pages.map { page -> page.toReaderPage() }
    val chapters = readerPages
        .groupBy { it.chapterIndex }
        .values
        .map { chapterPages ->
            ReaderChapter(
                title = chapterPages.first().chapterTitle,
                text = chapterPages.joinToString("\n") { it.text },
            )
        }
        .let { if (it.isEmpty()) listOf(ReaderChapter(fallbackTitle, "")) else it }
    val document = BookDocument(
        title = title.ifBlank { fallbackTitle },
        author = author.ifBlank { fallbackAuthor },
        format = format,
        chapters = chapters,
    )
    return RustReaderLayout(document = document, pages = readerPages)
}

private fun ReaderPageDto.toReaderPage(): ReaderPage = ReaderPage(
    chapterIndex = chapterIndex.toInt(),
    startCharOffset = startCharOffset.toInt(),
    chapterTitle = chapterTitle,
    text = text,
    blocks = blocks.map { block -> block.toReaderBlock() },
)

private fun ReaderBlockDto.toReaderBlock(): ReaderBlock = ReaderBlock(
    kind = kind,
    headingLevel = headingLevel.toInt(),
    language = language,
    spans = spans.map { span -> span.toReaderSpan() },
    align = parseReaderTextAlign(align),
    fontSizePercent = fontSizePercent.toFloat(),
    firstLineIndentEm = firstLineIndentEm.toFloat(),
    leftIndentEm = leftIndentEm.toFloat(),
    marginTopEm = marginTopEm.toFloat(),
    marginBottomEm = marginBottomEm.toFloat(),
    bold = bold,
    italic = italic,
    monospace = monospace,
    charOffset = charOffset.toLong(),
    paddingTopPx = paddingTopPx.toFloat(),
    paddingRightPx = paddingRightPx.toFloat(),
    paddingBottomPx = paddingBottomPx.toFloat(),
    paddingLeftPx = paddingLeftPx.toFloat(),
    borderLeftPx = borderLeftPx.toFloat(),
    imageSrc = imageSrc,
    imageData = imageData,
    imageWidthPx = imageWidthPx.toFloat(),
    imageHeightPx = imageHeightPx.toFloat(),
)

private fun ReaderInlineSpanDto.toReaderSpan(): ReaderInlineSpan = ReaderInlineSpan(
    text = text,
    bold = bold,
    italic = italic,
    monospace = monospace,
    superscript = superscript,
    subscript = subscript,
    colorHex = colorHex,
    fontSizePercent = fontSizePercent.toFloat(),
)

private fun parseReaderTextAlign(value: String): ReaderTextAlign = when (value.trim().lowercase()) {
    "center" -> ReaderTextAlign.CENTER
    "right" -> ReaderTextAlign.RIGHT
    "justify" -> ReaderTextAlign.JUSTIFY
    else -> ReaderTextAlign.LEFT
}
