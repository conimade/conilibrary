package com.vplib.ui.reader

import android.net.Uri
import android.util.Log
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.vplib.data.parser.ReaderFontOption
import com.vplib.data.parser.ReaderFontStore
import com.vplib.ui.library3d.LibrarySurfaceView
import com.vplib.data.parser.ReaderPage
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.vplib.TextSelectionDto

/** Parchment reading palette used by the L3 reader page renderer. */
val READER_PARCHMENT = Color(0xFFF3E7D3)
val READER_INK = Color(0xFF2B2118)

private const val READER_LOG_TAG = "VplibReader"

/**
 * L3 page renderer: parchment page with chapter title, paginated body text,
 * page indicator, tap zones and horizontal swipe page turns.
 *
 * Tapping the central 30% band of the page toggles the reading-settings menu
 * (font size, font selection, and importing fonts from any document directory).
 */
@Composable
fun ReaderContentScreen(
    bookTitle: String,
    pages: List<ReaderPage>,
    pageIndex: Int,
    loading: Boolean,
    error: String?,
    onPageChange: (Int) -> Unit,
    modifier: Modifier = Modifier,
    bookId: ULong = 0u,
    onTextSelected: ((TextSelectionDto) -> Unit)? = null,
) {
    val changePage by rememberUpdatedState(onPageChange)
    val notifyTextSelected by rememberUpdatedState(onTextSelected)
    val safeIndex = if (pages.isEmpty()) 0 else pageIndex.coerceIn(0, pages.size - 1)
    val page = pages.getOrNull(safeIndex)

    val context = LocalContext.current
    val fontStore = remember(context) { ReaderFontStore(context) }
    val scope = rememberCoroutineScope()
    var fontSizeSp by remember { mutableStateOf(fontStore.loadFontSizeSp()) }
    var selectedFontId by remember { mutableStateOf(fontStore.loadFontId()) }
    var fonts by remember { mutableStateOf(fontStore.listFonts()) }
    var showMenu by remember { mutableStateOf(false) }
    var importStatus by remember { mutableStateOf<String?>(null) }
    var boxOriginInRoot by remember { mutableStateOf(Offset.Zero) }
    var textOriginInRoot by remember { mutableStateOf(Offset.Zero) }
    var textLayoutResult by remember(safeIndex) { mutableStateOf<TextLayoutResult?>(null) }

    val fontPicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocument(),
    ) { uri: Uri? ->
        if (uri != null) {
            importStatus = "正在导入字体…"
            scope.launch {
                val result = withContext(Dispatchers.IO) { fontStore.importFont(uri) }
                result.fold(
                    onSuccess = { option ->
                        fonts = fontStore.listFonts()
                        selectedFontId = option.id
                        fontStore.saveFontId(option.id)
                        importStatus = "已导入字体：${option.label}"
                        Log.i(
                            READER_LOG_TAG,
                            "VplibReader: font selected id=${option.id} label=${option.label}",
                        )
                        Log.i(READER_LOG_TAG, "VplibReader: font imported id=${option.id} label=${option.label}")
                    },
                    onFailure = { failure ->
                        importStatus = "导入失败：${failure.message ?: "未知错误"}"
                        Log.w(READER_LOG_TAG, "VplibReader: font import failed: ${failure.message}")
                    },
                )
            }
        }
    }

    val fontFamily = remember(selectedFontId, fonts) {
        resolveReaderFontFamily(selectedFontId, fonts)
    }

    fun changeFontSize(delta: Int) {
        val next = (fontSizeSp + delta).coerceIn(
            ReaderFontStore.MIN_FONT_SIZE_SP,
            ReaderFontStore.MAX_FONT_SIZE_SP,
        )
        if (next != fontSizeSp) {
            fontSizeSp = next
            fontStore.saveFontSizeSp(next)
            Log.i(READER_LOG_TAG, "VplibReader: font size=$next")
        }
    }

    fun selectFont(option: ReaderFontOption) {
        selectedFontId = option.id
        fontStore.saveFontId(option.id)
        Log.i(READER_LOG_TAG, "VplibReader: font selected id=${option.id} label=${option.label}")
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(READER_PARCHMENT)
            .testTag("reader_content_page")
            .pointerInput(safeIndex, pages.size) {
                var totalDrag = 0f
                detectHorizontalDragGestures(
                    onDragStart = {
                        totalDrag = 0f
                        LibrarySurfaceView.notifyActiveUserActivity()
                    },
                    onDragEnd = {
                        LibrarySurfaceView.notifyActiveUserActivity()
                        if (totalDrag < -80f) changePage(1)
                        else if (totalDrag > 80f) changePage(-1)
                        totalDrag = 0f
                    },
                    onHorizontalDrag = { _, amount ->
                        totalDrag += amount
                        LibrarySurfaceView.notifyActiveUserActivity()
                    },
                )
            }
            .onGloballyPositioned { boxOriginInRoot = it.positionInRoot() }
            .pointerInput(safeIndex, pages.size, showMenu, page?.text) {
                detectTapGestures(
                    onTap = { offset ->
                        LibrarySurfaceView.notifyActiveUserActivity()
                        if (showMenu) return@detectTapGestures
                        val width = size.width.toFloat().coerceAtLeast(1f)
                        val height = size.height.toFloat().coerceAtLeast(1f)
                        val fx = offset.x / width
                        val fy = offset.y / height
                        when {
                            // Central 30% band opens the reading-settings menu.
                            fx in 0.35f..0.65f && fy in 0.15f..0.85f -> {
                                showMenu = true
                                importStatus = null
                                Log.i(
                                    READER_LOG_TAG,
                                    "VplibReader: settings menu opened via center tap x=%.3f y=%.3f".format(fx, fy),
                                )
                            }
                            fx < 0.28f -> changePage(-1)
                            fx > 0.72f -> changePage(1)
                        }
                    },
                    onLongPress = { offset ->
                        if (!showMenu) {
                            val layout = textLayoutResult
                            val text = page?.text
                            if (layout != null && text != null && text.isNotEmpty()) {
                                val textOriginInBox = textOriginInRoot - boxOriginInRoot
                                val local = offset - textOriginInBox
                                val raw = layout.getOffsetForPosition(local).coerceIn(0, text.length)
                                val anchor = raw.coerceAtMost(text.length - 1).coerceAtLeast(0)
                                fun isWordChar(c: Char): Boolean = c.isLetterOrDigit()
                                var start = anchor
                                var end = anchor + 1
                                if (isWordChar(text[anchor])) {
                                    while (start > 0 && isWordChar(text[start - 1])) start--
                                    while (end < text.length && isWordChar(text[end])) end++
                                }
                                val selection = TextSelectionDto(
                                    bookId = bookId,
                                    chapterIndex = page.chapterIndex.toUInt(),
                                    startCharOffset = (page.startCharOffset + start).toUInt(),
                                    endCharOffset = (page.startCharOffset + end).toUInt(),
                                    selectedText = text.substring(start, end),
                                    paragraphText = text,
                                )
                                notifyTextSelected?.invoke(selection)
                                Log.i(
                                    READER_LOG_TAG,
                                    "VplibReader: text selected start=${selection.startCharOffset} " +
                                        "end=${selection.endCharOffset}",
                                )
                            }
                        }
                    },
                )
            },
    ) {
        when {
            loading -> {
                Column(
                    modifier = Modifier.align(Alignment.Center),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    CircularProgressIndicator(color = Color(0xFF7A5230))
                    Spacer(Modifier.height(12.dp))
                    Text(
                        text = "正在排版正文…",
                        color = READER_INK,
                        fontSize = 15.sp,
                        modifier = Modifier.testTag("reader_loading_text"),
                    )
                }
            }
            error != null -> {
                Column(
                    modifier = Modifier.align(Alignment.Center).padding(28.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Text(
                        text = "无法打开正文",
                        color = READER_INK,
                        fontSize = 20.sp,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Spacer(Modifier.height(8.dp))
                    Text(
                        text = error,
                        color = Color(0xFF7A3B2E),
                        fontSize = 14.sp,
                        textAlign = TextAlign.Center,
                        modifier = Modifier.testTag("reader_error_text"),
                    )
                }
            }
            page != null -> {
                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(top = 78.dp, start = 24.dp, end = 24.dp, bottom = 14.dp),
                ) {
                    Text(
                        text = page.chapterTitle.ifBlank { bookTitle },
                        color = Color(0xFF7A5230),
                        fontFamily = fontFamily,
                        fontSize = 14.sp,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                        modifier = Modifier.testTag("reader_chapter_title"),
                    )
                    Spacer(Modifier.height(10.dp))
                    Text(
                        text = page.text,
                        color = READER_INK,
                        fontFamily = fontFamily,
                        fontSize = fontSizeSp.sp,
                        lineHeight = (fontSizeSp * 1.65f).sp,
                        onTextLayout = { textLayoutResult = it },
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxWidth()
                            .onGloballyPositioned { textOriginInRoot = it.positionInRoot() }
                            .testTag("reader_page_text"),
                    )
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        TextButton(
                            onClick = { changePage(-1) },
                            enabled = safeIndex > 0,
                            modifier = Modifier.testTag("reader_prev_page"),
                        ) {
                            Text("上一页", color = Color(0xFF7A5230), fontSize = 12.sp)
                        }
                        Text(
                            text = "第 ${safeIndex + 1} / ${pages.size} 页",
                            color = Color(0xFF7A5230),
                            fontSize = 12.sp,
                            modifier = Modifier.testTag("reader_page_indicator"),
                        )
                        TextButton(
                            onClick = { changePage(1) },
                            enabled = safeIndex < pages.size - 1,
                            modifier = Modifier.testTag("reader_next_page"),
                        ) {
                            Text("下一页", color = Color(0xFF7A5230), fontSize = 12.sp)
                        }
                    }
                }
            }
        }

        if (showMenu && page != null) {
            // Scrim: tapping outside the panel closes the menu without paging.
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(Color.Black.copy(alpha = 0.30f))
                    .pointerInput(Unit) {
                        detectTapGestures {
                            showMenu = false
                            Log.i(READER_LOG_TAG, "VplibReader: settings menu closed via scrim")
                        }
                    }
                    .testTag("reader_settings_scrim"),
            )
            Column(
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .fillMaxWidth()
                    .background(
                        color = Color(0xFFFBF3E4),
                        shape = RoundedCornerShape(topStart = 22.dp, topEnd = 22.dp),
                    )
                    .padding(start = 20.dp, end = 20.dp, top = 16.dp, bottom = 18.dp)
                    .testTag("reader_settings_menu"),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = "阅读设置",
                        color = READER_INK,
                        fontSize = 18.sp,
                        fontWeight = FontWeight.SemiBold,
                        modifier = Modifier.testTag("reader_settings_title"),
                    )
                    TextButton(onClick = { showMenu = false }) {
                        Text("完成", color = Color(0xFF7A5230), fontSize = 15.sp)
                    }
                }
                Spacer(Modifier.height(6.dp))

                // Font size controls.
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = "字号",
                        color = READER_INK,
                        fontSize = 15.sp,
                        modifier = Modifier.padding(end = 12.dp),
                    )
                    TextButton(
                        onClick = { changeFontSize(-ReaderFontStore.FONT_SIZE_STEP) },
                        enabled = fontSizeSp > ReaderFontStore.MIN_FONT_SIZE_SP,
                        modifier = Modifier.testTag("reader_font_size_down"),
                    ) {
                        Text(
                            text = "A-",
                            color = Color(0xFF7A5230),
                            fontSize = 17.sp,
                            fontWeight = FontWeight.Bold,
                        )
                    }
                    Text(
                        text = "${fontSizeSp}sp",
                        color = READER_INK,
                        fontSize = 16.sp,
                        modifier = Modifier
                            .padding(horizontal = 8.dp)
                            .testTag("reader_font_size_value"),
                    )
                    TextButton(
                        onClick = { changeFontSize(ReaderFontStore.FONT_SIZE_STEP) },
                        enabled = fontSizeSp < ReaderFontStore.MAX_FONT_SIZE_SP,
                        modifier = Modifier.testTag("reader_font_size_up"),
                    ) {
                        Text(
                            text = "A+",
                            color = Color(0xFF7A5230),
                            fontSize = 17.sp,
                            fontWeight = FontWeight.Bold,
                        )
                    }
                    Spacer(Modifier.weight(1f))
                    Text(
                        text = "13sp - ${ReaderFontStore.MAX_FONT_SIZE_SP}sp",
                        color = Color(0xFF9A8468),
                        fontSize = 11.sp,
                    )
                }

                Spacer(Modifier.height(6.dp))
                Text(
                    text = "字体",
                    color = READER_INK,
                    fontSize = 15.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                Spacer(Modifier.height(4.dp))

                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 230.dp)
                        .verticalScroll(rememberScrollState())
                        .testTag("reader_font_list"),
                ) {
                    fonts.forEach { option ->
                        key(option.id) {
                        val selected = option.id == selectedFontId
                        val previewFamily = remember(option.id) {
                            resolveReaderFontFamily(option.id, fonts)
                        }
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable { selectFont(option) }
                                .background(
                                    if (selected) Color(0xFFEAD9BC) else Color.Transparent,
                                    RoundedCornerShape(10.dp),
                                )
                                .padding(horizontal = 10.dp, vertical = 10.dp)
                                .testTag("reader_font_option_${option.id}"),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = option.label,
                                color = READER_INK,
                                fontFamily = previewFamily,
                                fontSize = 17.sp,
                            )
                            if (selected) {
                                Text(
                                    text = "当前",
                                    color = Color(0xFF7A5230),
                                    fontSize = 12.sp,
                                    fontWeight = FontWeight.SemiBold,
                                )
                            }
                        }
                        }
                    }
                }

                Spacer(Modifier.height(6.dp))
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    TextButton(
                        onClick = { fontPicker.launch(arrayOf("*/*")) },
                        modifier = Modifier.testTag("reader_import_font"),
                    ) {
                        Text("导入字体", color = Color(0xFF7A5230), fontSize = 15.sp)
                    }
                    Text(
                        text = "支持 .ttf / .otf / .ttc，从任意目录选择",
                        color = Color(0xFF9A8468),
                        fontSize = 11.sp,
                    )
                }
                importStatus?.let { status ->
                    Text(
                        text = status,
                        color = Color(0xFF7A5230),
                        fontSize = 13.sp,
                        modifier = Modifier.testTag("reader_font_import_status"),
                    )
                }
            }
        }
    }
}

/** Maps the persisted font id to a Compose font family. */
private fun resolveReaderFontFamily(fontId: String, fonts: List<ReaderFontOption>): FontFamily {
    val option = fonts.firstOrNull { it.id == fontId }
    val file = option?.file
    if (file != null && file.exists()) {
        return runCatching { FontFamily(Font(file)) }.getOrElse { FontFamily.Default }
    }
    return when (fontId) {
        "system:serif" -> FontFamily.Serif
        "system:sans" -> FontFamily.SansSerif
        "system:cursive" -> FontFamily.Cursive
        else -> FontFamily.Default
    }
}
