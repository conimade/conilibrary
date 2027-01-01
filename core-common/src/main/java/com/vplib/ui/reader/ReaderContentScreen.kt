package com.vplib.ui.reader

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.graphics.BitmapFactory
import android.net.Uri
import android.util.Log
import android.view.View
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.IconButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.PointerEvent
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.BaselineShift
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextIndent
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import kotlin.math.abs
import com.vplib.data.parser.ReaderBlock
import com.vplib.data.parser.ReaderFontOption
import com.vplib.data.parser.ReaderFontStore
import com.vplib.ui.library3d.UserActivityNotifier
import com.vplib.data.parser.ReaderPage
import com.vplib.data.parser.ReaderTextAlign
import com.vplib.reader.ReaderAppearanceBridge
import com.vplib.ui.appearance.AppearanceBottomSheet
import com.vplib.ui.appearance.AppearanceStore
import com.vplib.ui.appearance.parseHex
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.vplib.ReaderAppearanceDto
import uniffi.vplib.TextSelectionDto
import uniffi.vplib.VplibRuntimeInterface

/** Parchment reading palette used by the L3 reader page renderer. */
val READER_PARCHMENT = Color(0xFFF3E7D3)
val READER_INK = Color(0xFF2B2118)

private const val READER_LOG_TAG = "VplibReader"

/** Shared line-height multiplier used by both Rust pagination and Compose. */
private const val READER_LINE_HEIGHT_MULTIPLIER = 1.55f

/** Reader page canvas zoom limits (1.0 = normal paginated page). */
internal const val MIN_READER_ZOOM = 1f
internal const val MAX_READER_ZOOM = 4f
private const val READER_DOUBLE_TAP_ZOOM = 2f
private const val READER_ZOOM_EPSILON = 0.01f

/**
 * Clamps a canvas pan offset so the zoomed page always covers the viewport:
 * at zoom 1 the offset is zero, at zoom z the content can pan by
 * `viewport * (z - 1)` in each axis.
 */
internal fun clampReaderPan(pan: Offset, zoom: Float, width: Float, height: Float): Offset {
    if (zoom <= MIN_READER_ZOOM) return Offset.Zero
    val maxX = (width.coerceAtLeast(0f) * (zoom - 1f)).coerceAtLeast(0f)
    val maxY = (height.coerceAtLeast(0f) * (zoom - 1f)).coerceAtLeast(0f)
    return Offset(
        pan.x.coerceIn(-maxX, 0f) + 0f,
        pan.y.coerceIn(-maxY, 0f) + 0f,
    )
}

/** One chapter entry in the reader's expandable index (table of contents). */
private data class ReaderIndexEntry(
    val chapterIndex: Int,
    val title: String,
    val pageIndex: Int,
)

/** Sub-pages of the reader settings panel. */
private enum class ReaderSettingsPage(val label: String, val tag: String) {
    TYPOGRAPHY("排版", "typography"),
    FONT("字体", "font"),
    IMPORT_FONT("导入字体", "import_font"),
    CODE("代码", "code"),
    APPEARANCE("外观", "appearance"),
}

/**
 * L3 page renderer: parchment page with chapter title, paginated body text,
 * page indicator, tap zones and horizontal swipe page turns.
 *
 * Tapping the central 30% band of the page opens the index popup (table of
 * contents); its top-right gear opens reading settings (font size, font
 * selection, and importing fonts from any document directory).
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
    onExitReader: (() -> Unit)? = null,
    onLayoutRequest: ((
        widthPx: Float,
        heightPx: Float,
        fontSizePx: Float,
        lineHeight: Float,
        codeBlockWrap: Boolean,
        showCodeLineNumbers: Boolean,
    ) -> Unit)? = null,
    runtime: VplibRuntimeInterface? = null,
) {
    val changePage by rememberUpdatedState(onPageChange)
    val notifyTextSelected by rememberUpdatedState(onTextSelected)
    val exitReader by rememberUpdatedState(onExitReader)
    val requestLayout by rememberUpdatedState(onLayoutRequest)
    val density = LocalDensity.current
    val configuration = LocalConfiguration.current
    // Tablets / landscape phones with a wide viewport automatically switch to
    // a dual-page spread (two columns side by side), mirroring the PRD's
    // aspect_ratio >= 1.25 contract. Portrait/narrow viewports stay single-page.
    val dualPage = configuration.screenWidthDp > 0 &&
        configuration.screenHeightDp > 0 &&
        configuration.screenWidthDp.toFloat() / configuration.screenHeightDp.toFloat() >= 1.25f
    val pageStep = if (dualPage) 2 else 1
    val edgeZonePx = with(density) { 28.dp.toPx() }
    val edgeExitThresholdPx = with(density) { 64.dp.toPx() }
    val safeIndex = if (pages.isEmpty()) 0 else pageIndex.coerceIn(0, pages.size - 1)
    val spreadStart = if (dualPage) safeIndex - (safeIndex % 2) else safeIndex
    val page = pages.getOrNull(safeIndex)
    val leftPage = pages.getOrNull(spreadStart)
    val rightPage = if (dualPage) pages.getOrNull(spreadStart + 1) else null

    val context = LocalContext.current
    PaperTextureAssets.attach(context)
    val fontStore = remember(context) { ReaderFontStore(context) }
    val appearanceBridge = remember(runtime) { runtime?.let { ReaderAppearanceBridge(it) } }
    val appearanceStore = remember(context, appearanceBridge) {
        AppearanceStore(context, appearanceBridge)
    }
    // Reader settings are global for every book: reload the persisted values
    // whenever a different book is mounted in the same composition instead of
    // carrying or resetting stale in-memory defaults.
    var appearance by remember(appearanceStore, bookId) {
        mutableStateOf(
            runCatching { appearanceStore.load() }
                .getOrElse { ReaderAppearanceBridge.default() },
        )
    }
    DisposableEffect(appearanceBridge) {
        val handle = appearanceBridge?.let { bridge ->
            runCatching { bridge.observe { updated -> appearance = updated } }.getOrNull()
        }
        onDispose {
            if (handle != null) {
                runCatching { appearanceBridge?.stopObserving(handle) }
            }
        }
    }
    val paperColor = parseHex(appearance.paperColorHex) ?: READER_PARCHMENT
    val inkColor = parseHex(appearance.textColorHex) ?: READER_INK
    val textureId = appearance.paperTextureId
    val textureIntensity = appearance.textureIntensity.toFloat()
    val textureScale = appearance.textureScale.toFloat()
    var showAppearanceSheet by remember { mutableStateOf(false) }
    fun updateAppearance(config: ReaderAppearanceDto) {
        val saved = runCatching { appearanceStore.save(config) }.getOrElse { config }
        appearance = saved
    }
    val scope = rememberCoroutineScope()
    var fontSizeSp by remember(bookId) { mutableStateOf(fontStore.loadFontSizeSp()) }
    var selectedFontId by remember(bookId) { mutableStateOf(fontStore.loadFontId()) }
    var codeBlockWrap by remember(bookId) { mutableStateOf(fontStore.loadCodeBlockWrap()) }
    var showCodeLineNumbers by remember(bookId) { mutableStateOf(fontStore.loadShowCodeLineNumbers()) }
    var topBlankLines by remember(bookId) { mutableIntStateOf(fontStore.loadTopBlankLines()) }
    var bottomBlankLines by remember(bookId) { mutableIntStateOf(fontStore.loadBottomBlankLines()) }
    var fonts by remember(bookId) { mutableStateOf(fontStore.listFonts()) }
    var showMenu by remember { mutableStateOf(false) }
    val view = LocalView.current
    val readerActivity = remember(view) { view.context.findActivity() }
    DisposableEffect(view, readerActivity) {
        val window = readerActivity?.window
        if (window != null) {
            WindowCompat.setDecorFitsSystemWindows(window, false)
            val controller = WindowCompat.getInsetsController(window, view)
            controller.systemBarsBehavior =
                WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            controller.hide(WindowInsetsCompat.Type.systemBars())
        }
        onDispose {
            if (window != null) {
                WindowCompat.getInsetsController(window, view)
                    .show(WindowInsetsCompat.Type.systemBars())
                WindowCompat.setDecorFitsSystemWindows(window, true)
            }
        }
    }
    var showSettingsPage by remember { mutableStateOf(false) }
    var settingsPage by remember { mutableStateOf(ReaderSettingsPage.TYPOGRAPHY) }
    LaunchedEffect(showMenu, showSettingsPage, readerActivity, view) {
        if (readerActivity != null) {
            // Keep system bars hidden for the full-screen settings page so the
            // header is never covered by the status bar; the index sheet keeps
            // them visible and pads for the navigation bar.
            setReaderStatusBarVisible(readerActivity, view, showMenu && !showSettingsPage)
        }
    }
    var importStatus by remember { mutableStateOf<String?>(null) }
    var boxOriginInRoot by remember { mutableStateOf(Offset.Zero) }
    val leftPlacements = remember(spreadStart, leftPage?.text, codeBlockWrap, showCodeLineNumbers) {
        ReaderTextPlacementRegistry()
    }
    val rightPlacements = remember(spreadStart + 1, rightPage?.text, codeBlockWrap, showCodeLineNumbers) {
        ReaderTextPlacementRegistry()
    }
    // Page-canvas zoom state: content point p maps to screen p * zoom + pan.
    // `zoom == 1` is the normal paginated page; pinch/double-tap zoom in and
    // double-tap returns to normal.
    var zoom by remember { mutableFloatStateOf(MIN_READER_ZOOM) }
    var pan by remember { mutableStateOf(Offset.Zero) }
    var pageAreaOriginInRoot by remember { mutableStateOf(Offset.Zero) }
    var pageAreaSize by remember { mutableStateOf(IntSize.Zero) }
    LaunchedEffect(
        safeIndex,
        fontSizeSp,
        selectedFontId,
        codeBlockWrap,
        showCodeLineNumbers,
        topBlankLines,
        bottomBlankLines,
    ) {
        zoom = MIN_READER_ZOOM
        pan = Offset.Zero
    }

    fun runFontImport(uris: List<Uri>, folder: Uri? = null) {
        if (uris.isEmpty() && folder == null) return
        importStatus = "正在导入字体…"
        scope.launch {
            val report = withContext(Dispatchers.IO) {
                if (folder != null) fontStore.importFontTree(folder) else fontStore.importFonts(uris)
            }
            fonts = fontStore.listFonts()
            val first = report.imported.firstOrNull()
            if (first != null) {
                selectedFontId = first.id
                fontStore.saveFontId(first.id)
                Log.i(
                    READER_LOG_TAG,
                    "VplibReader: font selected id=${first.id} label=${first.label}",
                )
                Log.i(
                    READER_LOG_TAG,
                    "VplibReader: font imported count=${report.importedCount} id=${first.id}",
                )
            }
            importStatus = when {
                report.importedCount > 0 && report.failedCount == 0 -> {
                    if (report.importedCount == 1) {
                        "已导入字体：${first?.label.orEmpty()}"
                    } else {
                        "已批量导入 ${report.importedCount} 个字体，当前：${first?.label.orEmpty()}"
                    }
                }
                report.importedCount > 0 -> {
                    val failure = report.failures.first()
                    "已导入 ${report.importedCount} 个字体，${report.failedCount} 个失败：${failure.sourceName}（${failure.message}）"
                }
                report.failedCount > 0 -> {
                    val failure = report.failures.first()
                    "导入失败：${failure.message}"
                }
                else -> "未找到支持的字体文件（.ttf / .otf / .ttc / .otc）"
            }
            report.failures.firstOrNull()?.let { failure ->
                Log.w(
                    READER_LOG_TAG,
                    "VplibReader: font import failed ${failure.sourceName}: ${failure.message}",
                )
            }
        }
    }

    val fontPicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenMultipleDocuments(),
    ) { uris: List<Uri> ->
        runFontImport(uris)
    }
    val fontFolderPicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocumentTree(),
    ) { uri: Uri? ->
        if (uri != null) runFontImport(emptyList(), uri)
    }

    val assetManager = context.assets
    val fontFamily = remember(selectedFontId, fonts, assetManager) {
        resolveReaderFontFamily(selectedFontId, fonts, assetManager)
    }
    val chapterEntries = remember(pages, bookTitle) {
        pages.mapIndexedNotNull { index, readerPage ->
            val previous = pages.getOrNull(index - 1)
            if (previous != null && previous.chapterIndex == readerPage.chapterIndex) {
                null
            } else {
                ReaderIndexEntry(
                    chapterIndex = readerPage.chapterIndex,
                    title = readerPage.chapterTitle.ifBlank { bookTitle },
                    pageIndex = index,
                )
            }
        }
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

    BoxWithConstraints(
        modifier = modifier
            .fillMaxSize()
            .clipToBounds()
            .drawBehind {
                drawRect(paperColor)
                drawPaperTexture(textureId, textureIntensity, textureScale)
            }
            .testTag("reader_content_page")
            .pointerInput(safeIndex, pages.size, showMenu, leftPlacements, rightPlacements) {
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    if (zoom > MIN_READER_ZOOM + READER_ZOOM_EPSILON) {
                        // Zoomed canvas: single-finger drags pan the page canvas.
                        return@awaitEachGesture
                    }
                    val rootDown = down.position + boxOriginInRoot
                    if (leftPlacements.isInCodePanArea(rootDown) ||
                        rightPlacements.isInCodePanArea(rootDown)
                    ) {
                        // Let the code block's horizontal scroll/pan handle this
                        // drag instead of turning the page.
                        return@awaitEachGesture
                    }
                    val startX = down.position.x
                    val startY = down.position.y
                    val widthPx = size.width.toFloat().coerceAtLeast(1f)
                    val edgeSide = when {
                        showMenu -> 0
                        startX <= edgeZonePx -> 1
                        startX >= widthPx - edgeZonePx -> 2
                        else -> 0
                    }
                    var totalDrag = 0f
                    var horizontalDrag = false
                    var aborted = false
                    val touchSlop = viewConfiguration.touchSlop
                    while (true) {
                        val event = awaitPointerEvent()
                        if (event.changes.count { it.pressed } > 1) {
                            // A second finger starts a pinch: never turn pages.
                            aborted = true
                            break
                        }
                        val change = event.changes.firstOrNull { it.id == down.id } ?: break
                        if (change.isConsumed) {
                            aborted = true
                            break
                        }
                        val dx = change.position.x - startX
                        val dy = change.position.y - startY
                        if (!horizontalDrag) {
                            if (abs(dy) > touchSlop && abs(dy) > abs(dx)) {
                                aborted = true
                                break
                            }
                            if (abs(dx) > touchSlop) {
                                horizontalDrag = true
                                totalDrag = dx
                                change.consume()
                            }
                        } else {
                            totalDrag = dx
                            change.consume()
                        }
                        if (horizontalDrag) {
                            UserActivityNotifier.notifyActiveUserActivity()
                        }
                        if (!change.pressed) break
                    }
                    if (horizontalDrag && !aborted) {
                        UserActivityNotifier.notifyActiveUserActivity()
                        val edgeExit = (edgeSide == 1 && totalDrag > edgeExitThresholdPx) ||
                            (edgeSide == 2 && totalDrag < -edgeExitThresholdPx)
                        if (!showMenu && edgeExit) {
                            Log.i(
                                READER_LOG_TAG,
                                "VplibReader: exit to shelf via swipe edge=$edgeSide drag=$totalDrag",
                            )
                            exitReader?.invoke()
                        } else if (!showMenu && totalDrag < -80f) {
                            changePage(pageStep)
                        } else if (!showMenu && totalDrag > 80f) {
                            changePage(-pageStep)
                        }
                    }
                }
            }
            .onGloballyPositioned { boxOriginInRoot = it.positionInRoot() }
            .pointerInput(safeIndex, pages.size, showMenu, page?.text, leftPlacements, rightPlacements) {
                detectTapGestures(
                    onDoubleTap = { offset ->
                        UserActivityNotifier.notifyActiveUserActivity()
                        if (showMenu) return@detectTapGestures
                        if (zoom > MIN_READER_ZOOM + READER_ZOOM_EPSILON) {
                            zoom = MIN_READER_ZOOM
                            pan = Offset.Zero
                            Log.i(READER_LOG_TAG, "VplibReader: zoom reset to 1.00 via double tap")
                        } else {
                            // Zoom into the tapped detail (like a canvas double-tap).
                            val local = offset - pageAreaOriginInRoot
                            val width = pageAreaSize.width.toFloat().coerceAtLeast(1f)
                            val height = pageAreaSize.height.toFloat().coerceAtLeast(1f)
                            val target = READER_DOUBLE_TAP_ZOOM.coerceIn(
                                MIN_READER_ZOOM,
                                MAX_READER_ZOOM,
                            )
                            zoom = target
                            pan = clampReaderPan(
                                Offset(
                                    local.x - local.x * target,
                                    local.y - local.y * target,
                                ),
                                target,
                                width,
                                height,
                            )
                            Log.i(
                                READER_LOG_TAG,
                                "VplibReader: zoom=%.2f via double tap at x=%.0f y=%.0f"
                                    .format(target, local.x, local.y),
                            )
                        }
                    },
                    onTap = { offset ->
                        UserActivityNotifier.notifyActiveUserActivity()
                        if (showMenu) return@detectTapGestures
                        if (zoom > MIN_READER_ZOOM + READER_ZOOM_EPSILON) {
                            // While zoomed, taps must not turn pages or open the menu.
                            return@detectTapGestures
                        }
                        val width = size.width.toFloat().coerceAtLeast(1f)
                        val height = size.height.toFloat().coerceAtLeast(1f)
                        val fx = offset.x / width
                        val fy = offset.y / height
                        when {
                            // Central 30% band opens the reading popup (index first).
                            fx in 0.35f..0.65f && fy in 0.15f..0.85f -> {
                                showSettingsPage = false
                                showMenu = true
                                importStatus = null
                                Log.i(
                                    READER_LOG_TAG,
                                    "VplibReader: settings menu opened via center tap x=%.3f y=%.3f".format(fx, fy),
                                )
                            }
                            fx < 0.28f -> changePage(-pageStep)
                            fx > 0.72f -> changePage(pageStep)
                        }
                    },
                    onLongPress = { offset ->
                        if (!showMenu && zoom <= MIN_READER_ZOOM + READER_ZOOM_EPSILON) {
                            val onRightPage = dualPage && offset.x > size.width / 2f
                            val targetPage = if (onRightPage) rightPage else leftPage
                            val registry = if (onRightPage) rightPlacements else leftPlacements
                            val text = targetPage?.text
                            if (targetPage != null && text != null && text.isNotEmpty()) {
                                val hit = registry.locate(offset + boxOriginInRoot)
                                if (hit != null && hit.selectable) {
                                    val anchor = hit.charOffset.coerceIn(0, text.length - 1)
                                    val codeBlock = ReaderCodeBlockApi.codeBlockAt(targetPage, anchor)
                                    val selection = if (codeBlock != null && codeBlock.text.isNotEmpty()) {
                                        // Long-pressing inside a code block selects the
                                        // whole cleaned block so the menu's Copy action
                                        // copies the entire code block to the clipboard.
                                        TextSelectionDto(
                                            bookId = bookId,
                                            chapterIndex = targetPage.chapterIndex.toUInt(),
                                            startCharOffset = (targetPage.startCharOffset + codeBlock.startIndex).toUInt(),
                                            endCharOffset = (targetPage.startCharOffset + codeBlock.endIndex).toUInt(),
                                            selectedText = codeBlock.text,
                                            paragraphText = text,
                                        )
                                    } else {
                                        fun isWordChar(c: Char): Boolean = c.isLetterOrDigit()
                                        var start = anchor
                                        var end = anchor + 1
                                        if (isWordChar(text[anchor])) {
                                            while (start > 0 && isWordChar(text[start - 1])) start--
                                            while (end < text.length && isWordChar(text[end])) end++
                                        }
                                        TextSelectionDto(
                                            bookId = bookId,
                                            chapterIndex = targetPage.chapterIndex.toUInt(),
                                            startCharOffset = (targetPage.startCharOffset + start).toUInt(),
                                            endCharOffset = (targetPage.startCharOffset + end).toUInt(),
                                            selectedText = text.substring(start, end),
                                            paragraphText = text,
                                        )
                                    }
                                    notifyTextSelected?.invoke(selection)
                                    Log.i(
                                        READER_LOG_TAG,
                                        "VplibReader: text selected start=${selection.startCharOffset} " +
                                            "end=${selection.endCharOffset} language=${codeBlock?.language}",
                                    )
                                }
                            }
                        }
                    },
                )
            },
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(start = 24.dp, end = 24.dp, bottom = 4.dp),
        ) {
            BoxWithConstraints(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .onGloballyPositioned { coordinates ->
                        pageAreaOriginInRoot = coordinates.positionInRoot()
                        pageAreaSize = coordinates.size
                    }
                    .pointerInput(Unit) {
                        // Two-finger pinch zooms the page canvas around the
                        // gesture centroid; while zoomed, a single finger pans.
                        awaitEachGesture {
                            awaitFirstDown(
                                requireUnconsumed = false,
                                pass = PointerEventPass.Initial,
                            )
                            var pinchActive = false
                            var event: PointerEvent
                            do {
                                event = awaitPointerEvent(PointerEventPass.Initial)
                                val pressed = event.changes.filter { it.pressed }
                                val viewportWidth = size.width.toFloat().coerceAtLeast(1f)
                                val viewportHeight = size.height.toFloat().coerceAtLeast(1f)
                                if (pressed.size >= 2) {
                                    pinchActive = true
                                    val zoomChange = event.calculateZoom()
                                    val panChange = event.calculatePan()
                                    val centroid = event.calculateCentroid(useCurrent = true)
                                    if (centroid != Offset.Unspecified && zoomChange > 0f) {
                                        val oldZoom = zoom
                                        val newZoom = (oldZoom * zoomChange)
                                            .coerceIn(MIN_READER_ZOOM, MAX_READER_ZOOM)
                                        val ratio = if (oldZoom > 0f) newZoom / oldZoom else 1f
                                        val previousCentroid = centroid - panChange
                                        val proposed = centroid -
                                            (previousCentroid - pan) * ratio
                                        zoom = newZoom
                                        pan = clampReaderPan(
                                            proposed,
                                            newZoom,
                                            viewportWidth,
                                            viewportHeight,
                                        )
                                    }
                                    event.changes.forEach { it.consume() }
                                } else if (
                                    pressed.size == 1 &&
                                    zoom > MIN_READER_ZOOM + READER_ZOOM_EPSILON
                                ) {
                                    val change = pressed.first()
                                    val delta = change.position - change.previousPosition
                                    if (delta != Offset.Zero) {
                                        pan = clampReaderPan(
                                            pan + delta,
                                            zoom,
                                            viewportWidth,
                                            viewportHeight,
                                        )
                                        change.consume()
                                    }
                                }
                            } while (event.changes.any { it.pressed })
                        }
                    }
                    .graphicsLayer {
                        scaleX = zoom
                        scaleY = zoom
                        transformOrigin = TransformOrigin(0f, 0f)
                        translationX = pan.x
                        translationY = pan.y
                    }
                    .testTag("reader_page_text"),
            ) {
                val spineWidthPx = if (dualPage) with(density) { 12.dp.toPx() } else 0f
                val availableWidthPx = if (dualPage) {
                    ((constraints.maxWidth.toFloat() - spineWidthPx) / 2f).coerceAtLeast(1f)
                } else {
                    constraints.maxWidth.toFloat().coerceAtLeast(1f)
                }
                // Each scrollable page column has 2dp vertical padding on both
                // sides; subtract it from the measured content viewport so Rust
                // paginates against the exact box Compose actually renders into.
                val lineHeightPx = with(density) {
                    fontSizeSp.sp.toPx() * READER_LINE_HEIGHT_MULTIPLIER
                }
                val contentVerticalPaddingPx = with(density) { 4.dp.toPx() } +
                    (topBlankLines + bottomBlankLines) * lineHeightPx
                val layoutHeightPx = (constraints.maxHeight.toFloat() - contentVerticalPaddingPx)
                    .coerceAtLeast(1f)
                LaunchedEffect(
                    availableWidthPx,
                    layoutHeightPx,
                    fontSizeSp,
                    codeBlockWrap,
                    showCodeLineNumbers,
                    topBlankLines,
                    bottomBlankLines,
                ) {
                    requestLayout?.invoke(
                        availableWidthPx,
                        layoutHeightPx,
                        with(density) { fontSizeSp.sp.toPx() },
                        READER_LINE_HEIGHT_MULTIPLIER,
                        codeBlockWrap,
                        showCodeLineNumbers,
                    )
                }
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
                                color = inkColor,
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
                                color = inkColor,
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
                    leftPage != null -> {
                        if (dualPage && rightPage != null) {
                            Row(modifier = Modifier.fillMaxSize()) {
                                Box(modifier = Modifier.weight(1f).fillMaxHeight()) {
                                    ReaderPageBlocks(
                                        page = leftPage,
                                        placements = leftPlacements,
                                        fontFamily = fontFamily,
                                        fontSizeSp = fontSizeSp,
                                        codeBlockWrap = codeBlockWrap,
                                        showCodeLineNumbers = showCodeLineNumbers,
                                        topBlankLines = topBlankLines,
                                        bottomBlankLines = bottomBlankLines,
                                        availableWidthPx = availableWidthPx,
                                        inkColor = inkColor,
                                        paperColor = paperColor,
                                    )
                                }
                                Canvas(
                                    modifier = Modifier
                                        .fillMaxHeight()
                                        .width(12.dp)
                                        .testTag("reader_spine_gutter"),
                                ) {
                                    drawRect(
                                        brush = Brush.horizontalGradient(
                                            colors = listOf(
                                                Color.Transparent,
                                                Color.Black.copy(alpha = 0.06f),
                                                Color.Black.copy(alpha = 0.16f),
                                                Color.Black.copy(alpha = 0.06f),
                                                Color.Transparent,
                                            ),
                                            startX = 0f,
                                            endX = size.width,
                                        ),
                                    )
                                }
                                Box(modifier = Modifier.weight(1f).fillMaxHeight()) {
                                    ReaderPageBlocks(
                                        page = rightPage,
                                        placements = rightPlacements,
                                        fontFamily = fontFamily,
                                        fontSizeSp = fontSizeSp,
                                        codeBlockWrap = codeBlockWrap,
                                        showCodeLineNumbers = showCodeLineNumbers,
                                        topBlankLines = topBlankLines,
                                        bottomBlankLines = bottomBlankLines,
                                        availableWidthPx = availableWidthPx,
                                        inkColor = inkColor,
                                        paperColor = paperColor,
                                    )
                                }
                            }
                        } else {
                            ReaderPageBlocks(
                                page = leftPage,
                                placements = leftPlacements,
                                fontFamily = fontFamily,
                                fontSizeSp = fontSizeSp,
                                codeBlockWrap = codeBlockWrap,
                                showCodeLineNumbers = showCodeLineNumbers,
                                topBlankLines = topBlankLines,
                                bottomBlankLines = bottomBlankLines,
                                availableWidthPx = availableWidthPx,
                                inkColor = inkColor,
                                paperColor = paperColor,
                            )
                        }
                    }
                }
            }
        }
        val chapterPageIndices = remember(pages, safeIndex) {
                val chapter = pages.getOrNull(safeIndex)?.chapterIndex
                pages.indices.filter { pages[it].chapterIndex == chapter }
            }
            val chapterPosition = chapterPageIndices.indexOf(safeIndex)
            val chapterPageNumber = if (chapterPosition >= 0) chapterPosition + 1 else 1
            val chapterPageTotal = chapterPageIndices.size.coerceAtLeast(1)
            val zoomed = zoom > MIN_READER_ZOOM + READER_ZOOM_EPSILON
            val spreadHasRight = dualPage && rightPage != null
            val pageIndicatorText = if (spreadHasRight) {
                "第 ${spreadStart + 1}-${spreadStart + 2} / ${pages.size} 页" +
                    " · 本章 $chapterPageNumber / $chapterPageTotal 页"
            } else {
                "第 ${safeIndex + 1} / ${pages.size} 页" +
                    " · 本章 $chapterPageNumber / $chapterPageTotal 页"
            }
            val canGoPrev = if (dualPage) spreadStart > 0 else safeIndex > 0
            val canGoNext = if (dualPage) spreadStart + 2 < pages.size else safeIndex < pages.size - 1
            // Footer row is an overlay outside the paginated Column so hiding
            // it keeps the full-screen page area identical to the Rust
            // pagination viewport (no reserved blank strip, no re-pagination).
            val footerVisible = leftPage != null && !zoomed && showMenu
            val navigationBarBottom = WindowInsets.navigationBars
                .asPaddingValues()
                .calculateBottomPadding()
            if (footerVisible) {
                Row(
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .fillMaxWidth()
                        .padding(start = 24.dp, end = 24.dp, bottom = 4.dp)
                        // Lift the footer above the transient navigation bar.
                        .offset(y = -navigationBarBottom),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    ReaderFooterAction(
                        label = "上一页",
                        enabled = canGoPrev,
                        onClick = { changePage(-pageStep) },
                        modifier = Modifier.testTag("reader_prev_page"),
                    )
                    Text(
                        text = pageIndicatorText,
                        color = Color(0xFF7A5230),
                        fontSize = 12.sp,
                        fontWeight = FontWeight.Light,
                        modifier = Modifier.testTag("reader_page_indicator"),
                    )
                    ReaderFooterAction(
                        label = "下一页",
                        enabled = canGoNext,
                        onClick = { changePage(pageStep) },
                        modifier = Modifier.testTag("reader_next_page"),
                    )
                }
            }

        if (zoom > MIN_READER_ZOOM + READER_ZOOM_EPSILON && page != null && !showMenu) {
            Box(
                modifier = Modifier
                    .align(Alignment.TopCenter)
                    .padding(top = 8.dp)
                    .background(Color(0xE6FBF3E4), RoundedCornerShape(12.dp))
                    .padding(horizontal = 12.dp, vertical = 4.dp)
                    .testTag("reader_zoom_hint"),
            ) {
                Text(
                    text = "已放大 %.1fx · 双击复位".format(zoom),
                    color = Color(0xFF7A5230),
                    fontSize = 12.sp,
                )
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
                            showSettingsPage = false
                            Log.i(READER_LOG_TAG, "VplibReader: settings menu closed via scrim")
                        }
                    }
                    .testTag("reader_settings_scrim"),
            )
            Column(
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .fillMaxWidth()
                    .then(
                        if (showSettingsPage) {
                            // Reading settings page spans the full visible
                            // viewport height (top to bottom); inset padding
                            // protects the header if transient bars appear.
                            Modifier
                                .fillMaxHeight()
                                .statusBarsPadding()
                                .navigationBarsPadding()
                        } else {
                            Modifier
                                .navigationBarsPadding()
                                .padding(bottom = 30.dp)
                        },
                    )
                    .background(
                        color = Color(0xFFFBF3E4),
                        shape = RoundedCornerShape(topStart = 22.dp, topEnd = 22.dp),
                    )
                    .padding(start = 20.dp, end = 20.dp, top = 16.dp, bottom = 18.dp)
                    .then(
                        if (showSettingsPage) {
                            Modifier
                        } else {
                            Modifier.verticalScroll(rememberScrollState())
                        },
                    )
                    .testTag("reader_settings_menu"),
            ) {
                if (!showSettingsPage) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = "目录索引",
                            color = inkColor,
                            fontSize = 18.sp,
                            fontWeight = FontWeight.SemiBold,
                            modifier = Modifier.testTag("reader_index_title"),
                        )
                        IconButton(
                            onClick = {
                                showSettingsPage = true
                                settingsPage = ReaderSettingsPage.TYPOGRAPHY
                                Log.i(READER_LOG_TAG, "VplibReader: settings page opened from index gear")
                            },
                            modifier = Modifier
                                .testTag("reader_settings_gear")
                                .semantics { contentDescription = "阅读设置" },
                        ) {
                            GearIcon()
                        }
                    }
                    Spacer(Modifier.height(4.dp))
                    if (chapterEntries.isEmpty()) {
                        Text(
                            text = "暂无目录",
                            color = Color(0xFF9A8468),
                            fontSize = 13.sp,
                            modifier = Modifier.padding(vertical = 6.dp),
                        )
                    } else {
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(max = 320.dp)
                                .verticalScroll(rememberScrollState())
                                .testTag("reader_index_list"),
                        ) {
                            chapterEntries.forEach { entry ->
                                val isCurrentChapter = entry.chapterIndex == page.chapterIndex
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .background(
                                            if (isCurrentChapter) Color(0xFFEAD9BC) else Color.Transparent,
                                            RoundedCornerShape(8.dp),
                                        )
                                        .clickable {
                                            Log.i(
                                                READER_LOG_TAG,
                                                "VplibReader: index jump chapter=${entry.chapterIndex} page=${entry.pageIndex}",
                                            )
                                            showMenu = false
                                            val delta = entry.pageIndex - safeIndex
                                            if (delta != 0) changePage(delta)
                                        }
                                        .padding(horizontal = 10.dp, vertical = 10.dp)
                                        .testTag("reader_index_entry_${entry.chapterIndex}"),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Text(
                                        text = entry.title,
                                        color = inkColor,
                                        fontSize = 15.sp,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f),
                                    )
                                    Text(
                                        text = "第 ${entry.pageIndex + 1} 页",
                                        color = Color(0xFF7A5230),
                                        fontSize = 12.sp,
                                        fontWeight = FontWeight.Light,
                                        modifier = Modifier.padding(start = 10.dp),
                                    )
                                }
                            }
                        }
                    }
                    return@Column
                }

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        TextButton(
                            onClick = { showSettingsPage = false },
                            modifier = Modifier.testTag("reader_settings_back"),
                        ) {
                            Text("目录", color = Color(0xFF7A5230), fontSize = 15.sp)
                        }
                        Text(
                            text = "阅读设置",
                            color = inkColor,
                            fontSize = 18.sp,
                            fontWeight = FontWeight.SemiBold,
                            modifier = Modifier.testTag("reader_settings_title"),
                        )
                    }
                    TextButton(
                        onClick = {
                            showMenu = false
                            showSettingsPage = false
                        },
                        modifier = Modifier.testTag("reader_settings_done"),
                    ) {
                        Text("完成", color = Color(0xFF7A5230), fontSize = 15.sp)
                    }
                }
                Spacer(Modifier.height(4.dp))

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    ReaderSettingsPage.entries.forEach { page ->
                        val selected = settingsPage == page
                        TextButton(
                            onClick = {
                                settingsPage = page
                                Log.i(READER_LOG_TAG, "VplibReader: settings tab=${page.tag}")
                            },
                            modifier = Modifier.testTag("reader_settings_tab_${page.tag}"),
                        ) {
                            Text(
                                text = page.label,
                                color = if (selected) inkColor else Color(0xFF9A8468),
                                fontSize = 15.sp,
                                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                            )
                        }
                    }
                }
                Spacer(Modifier.height(4.dp))

                when (settingsPage) {
                    ReaderSettingsPage.TYPOGRAPHY -> {
                        Column(
                            modifier = Modifier
                                .weight(1f)
                                .fillMaxWidth()
                                .verticalScroll(rememberScrollState())
                                .testTag("reader_settings_page_typography"),
                        ) {
                        // Font size controls.
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                text = "字号",
                                color = inkColor,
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
                                color = inkColor,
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
                        // Configurable blank lines above/below page content.
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                text = "顶部留白",
                                color = inkColor,
                                fontSize = 15.sp,
                                modifier = Modifier.padding(end = 12.dp),
                            )
                            TextButton(
                                onClick = {
                                    val next = (topBlankLines - 1).coerceAtLeast(ReaderFontStore.MIN_BLANK_LINES)
                                    if (next != topBlankLines) {
                                        topBlankLines = next
                                        fontStore.saveTopBlankLines(next)
                                    }
                                },
                                enabled = topBlankLines > ReaderFontStore.MIN_BLANK_LINES,
                                modifier = Modifier.testTag("reader_top_blank_down"),
                            ) {
                                Text("−", color = Color(0xFF7A5230), fontSize = 17.sp, fontWeight = FontWeight.Bold)
                            }
                            Text(
                                text = "${topBlankLines} 行",
                                color = inkColor,
                                fontSize = 16.sp,
                                modifier = Modifier
                                    .padding(horizontal = 8.dp)
                                    .testTag("reader_top_blank_value"),
                            )
                            TextButton(
                                onClick = {
                                    val next = (topBlankLines + 1).coerceAtMost(ReaderFontStore.MAX_BLANK_LINES)
                                    if (next != topBlankLines) {
                                        topBlankLines = next
                                        fontStore.saveTopBlankLines(next)
                                    }
                                },
                                enabled = topBlankLines < ReaderFontStore.MAX_BLANK_LINES,
                                modifier = Modifier.testTag("reader_top_blank_up"),
                            ) {
                                Text("+", color = Color(0xFF7A5230), fontSize = 17.sp, fontWeight = FontWeight.Bold)
                            }
                        }
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                text = "底部留白",
                                color = inkColor,
                                fontSize = 15.sp,
                                modifier = Modifier.padding(end = 12.dp),
                            )
                            TextButton(
                                onClick = {
                                    val next = (bottomBlankLines - 1)
                                        .coerceAtLeast(ReaderFontStore.MIN_BLANK_LINES)
                                    if (next != bottomBlankLines) {
                                        bottomBlankLines = next
                                        fontStore.saveBottomBlankLines(next)
                                    }
                                },
                                enabled = bottomBlankLines > ReaderFontStore.MIN_BLANK_LINES,
                                modifier = Modifier.testTag("reader_bottom_blank_down"),
                            ) {
                                Text("−", color = Color(0xFF7A5230), fontSize = 17.sp, fontWeight = FontWeight.Bold)
                            }
                            Text(
                                text = "${bottomBlankLines} 行",
                                color = inkColor,
                                fontSize = 16.sp,
                                modifier = Modifier
                                    .padding(horizontal = 8.dp)
                                    .testTag("reader_bottom_blank_value"),
                            )
                            TextButton(
                                onClick = {
                                    val next = (bottomBlankLines + 1).coerceAtMost(ReaderFontStore.MAX_BLANK_LINES)
                                    if (next != bottomBlankLines) {
                                        bottomBlankLines = next
                                        fontStore.saveBottomBlankLines(next)
                                    }
                                },
                                enabled = bottomBlankLines < ReaderFontStore.MAX_BLANK_LINES,
                                modifier = Modifier.testTag("reader_bottom_blank_up"),
                            ) {
                                Text("+", color = Color(0xFF7A5230), fontSize = 17.sp, fontWeight = FontWeight.Bold)
                            }
                        }
                        }
                    }

                    ReaderSettingsPage.FONT -> {
                        Column(
                            modifier = Modifier
                                .weight(1f)
                                .fillMaxWidth()
                                .testTag("reader_settings_page_font"),
                        ) {
                            Text(
                                text = "字体",
                                color = inkColor,
                                fontSize = 15.sp,
                                fontWeight = FontWeight.SemiBold,
                            )
                            Spacer(Modifier.height(4.dp))
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .weight(1f)
                                    .verticalScroll(rememberScrollState())
                                    .testTag("reader_font_list"),
                            ) {
                                fonts.forEach { option ->
                                    key(option.id) {
                                        val selected = option.id == selectedFontId
                                        val previewFamily = remember(option.id, fonts, assetManager) {
                                            resolveReaderFontFamily(option.id, fonts, assetManager)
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
                                                color = inkColor,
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
                        }
                    }

                    ReaderSettingsPage.IMPORT_FONT -> {
                        Column(
                            modifier = Modifier
                                .weight(1f)
                                .fillMaxWidth()
                                .verticalScroll(rememberScrollState())
                                .testTag("reader_settings_page_import_font"),
                        ) {
                        Text(
                            text = "导入字体",
                            color = inkColor,
                            fontSize = 15.sp,
                            fontWeight = FontWeight.SemiBold,
                        )
                        Spacer(Modifier.height(4.dp))
                        Text(
                            text = "从任意目录选择一个或多个字体文件，或直接导入整个文件夹（包含子文件夹）；导入后会自动切换到首个字体，并出现在“字体”页的列表中。",
                            color = Color(0xFF9A8468),
                            fontSize = 12.sp,
                        )
                        Spacer(Modifier.height(8.dp))
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            TextButton(
                                onClick = { fontPicker.launch(arrayOf("*/*")) },
                                modifier = Modifier.testTag("reader_import_font"),
                            ) {
                                Text("选择并导入字体（可多选）", color = Color(0xFF7A5230), fontSize = 15.sp)
                            }
                            Text(
                                text = "支持 .ttf / .otf / .ttc / .otc",
                                color = Color(0xFF9A8468),
                                fontSize = 11.sp,
                            )
                        }
                        TextButton(
                            onClick = { fontFolderPicker.launch(null) },
                            modifier = Modifier.testTag("reader_import_font_folder"),
                        ) {
                            Text("选择字体文件夹批量导入", color = Color(0xFF7A5230), fontSize = 15.sp)
                        }
                        importStatus?.let { status ->
                            Spacer(Modifier.height(4.dp))
                            Text(
                                text = status,
                                color = Color(0xFF7A5230),
                                fontSize = 13.sp,
                                modifier = Modifier.testTag("reader_font_import_status"),
                            )
                        }
                        }
                    }

                    ReaderSettingsPage.CODE -> {
                        Column(
                            modifier = Modifier
                                .weight(1f)
                                .fillMaxWidth()
                                .verticalScroll(rememberScrollState())
                                .testTag("reader_settings_page_code"),
                        ) {
                        Text(
                            text = "代码显示",
                            color = inkColor,
                            fontSize = 15.sp,
                            fontWeight = FontWeight.SemiBold,
                        )
                        Spacer(Modifier.height(4.dp))
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Column(modifier = Modifier.weight(1f)) {
                                Text(
                                    text = "代码块折行 / 横向滚动",
                                    color = inkColor,
                                    fontSize = 15.sp,
                                    fontWeight = FontWeight.SemiBold,
                                )
                                Text(
                                    text = if (codeBlockWrap) "当前：折行" else "当前：横向滚动",
                                    color = Color(0xFF7A5230),
                                    fontSize = 12.sp,
                                    modifier = Modifier.testTag("reader_code_block_wrap_state"),
                                )
                            }
                            Switch(
                                checked = codeBlockWrap,
                                onCheckedChange = { checked ->
                                    codeBlockWrap = checked
                                    fontStore.saveCodeBlockWrap(checked)
                                    Log.i(READER_LOG_TAG, "VplibReader: code_block_wrap=$checked")
                                },
                                modifier = Modifier.testTag("reader_code_block_wrap_switch"),
                            )
                        }
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Column(modifier = Modifier.weight(1f)) {
                                Text(
                                    text = "显示代码行号",
                                    color = inkColor,
                                    fontSize = 15.sp,
                                    fontWeight = FontWeight.SemiBold,
                                )
                                Text(
                                    text = if (showCodeLineNumbers) "当前：显示" else "当前：隐藏",
                                    color = Color(0xFF7A5230),
                                    fontSize = 12.sp,
                                    modifier = Modifier.testTag("reader_code_line_numbers_state"),
                                )
                            }
                            Switch(
                                checked = showCodeLineNumbers,
                                onCheckedChange = { checked ->
                                    showCodeLineNumbers = checked
                                    fontStore.saveShowCodeLineNumbers(checked)
                                    Log.i(READER_LOG_TAG, "VplibReader: show_code_line_numbers=$checked")
                                },
                                modifier = Modifier.testTag("reader_code_line_numbers_switch"),
                            )
                        }
                        }
                    }

                    ReaderSettingsPage.APPEARANCE -> {
                        Box(
                            modifier = Modifier
                                .weight(1f)
                                .fillMaxWidth()
                                .testTag("reader_appearance_panel"),
                        ) {
                            AppearanceBottomSheet(
                                config = appearance,
                                onConfigChange = { updated -> updateAppearance(updated) },
                                onDismissRequest = {},
                                modifier = Modifier.fillMaxSize(),
                                previewContent = {
                                    Column(
                                        modifier = Modifier
                                            .fillMaxSize()
                                            .drawBehind {
                                                drawRect(paperColor)
                                                drawPaperTexture(
                                                    textureId,
                                                    textureIntensity,
                                                    textureScale,
                                                )
                                            }
                                            .padding(20.dp),
                                    ) {
                                        Text(
                                            text = bookTitle.ifBlank { "阅读预览" },
                                            color = inkColor,
                                            fontSize = 17.sp,
                                            fontWeight = FontWeight.SemiBold,
                                        )
                                        Spacer(Modifier.height(8.dp))
                                        Text(
                                            text = pages.getOrNull(safeIndex)?.text
                                                ?.take(120)
                                                ?: "纸色、文字颜色与纸纹会实时应用到正文页面。",
                                            color = inkColor,
                                            fontSize = 14.sp,
                                            lineHeight = 22.sp,
                                        )
                                    }
                                },
                            )
                        }
                    }
                }
            }
        }
    }
}

/**
 * Shows or hides the system bars (top status bar and bottom navigation bar)
 * while the L3 reader owns the window. Both bars stay hidden for immersive
 * reading and are revealed together with the table-of-contents panel.
 */
internal fun setReaderStatusBarVisible(activity: Activity, view: View, visible: Boolean) {
    val controller = WindowCompat.getInsetsController(activity.window, view)
    if (visible) {
        controller.show(WindowInsetsCompat.Type.systemBars())
    } else {
        controller.hide(WindowInsetsCompat.Type.systemBars())
    }
}

private tailrec fun Context.findActivity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivity()
    else -> null
}

/** Renders one paginated page column (single-page or one side of a spread). */
@Composable
private fun ReaderPageBlocks(
    page: ReaderPage,
    placements: ReaderTextPlacementRegistry,
    fontFamily: FontFamily,
    fontSizeSp: Int,
    codeBlockWrap: Boolean,
    showCodeLineNumbers: Boolean,
    topBlankLines: Int,
    bottomBlankLines: Int,
    availableWidthPx: Float,
    inkColor: Color,
    paperColor: Color,
) {
    val density = LocalDensity.current
    val pageSegments = remember(page, codeBlockWrap, showCodeLineNumbers) {
        segmentReaderPage(page.text, ReaderCodeBlockApi.findCodeBlocks(page))
    }
    val lineHeightPx = with(density) { fontSizeSp.sp.toPx() * READER_LINE_HEIGHT_MULTIPLIER }
    val basePaddingPx = with(density) { 2.dp.toPx() }
    val topPaddingDp = with(density) { (basePaddingPx + topBlankLines * lineHeightPx).toDp() }
    val bottomPaddingDp = with(density) { (basePaddingPx + bottomBlankLines * lineHeightPx).toDp() }
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(top = topPaddingDp, bottom = bottomPaddingDp),
    ) {
        if (page.blocks.isNotEmpty()) {
            ReaderBlocksContent(
                blocks = page.blocks,
                fontFamily = fontFamily,
                fontSizeSp = fontSizeSp.toFloat(),
                codeBlockWrap = codeBlockWrap,
                placements = placements,
                inkColor = inkColor,
                paperColor = paperColor,
            )
        } else {
            pageSegments.forEachIndexed { segmentIndex, segment ->
                when (segment) {
                    is ReaderPageSegment.Prose -> {
                        val prose = page.text.substring(segment.startIndex, segment.endIndex)
                        val key = "prose_$segmentIndex"
                        Text(
                            text = prose,
                            color = inkColor,
                            fontFamily = fontFamily,
                            fontSize = fontSizeSp.sp,
                            lineHeight = (fontSizeSp * READER_LINE_HEIGHT_MULTIPLIER).sp,
                            onTextLayout = { placements.registerLayout(key, it) },
                            modifier = Modifier
                                .fillMaxWidth()
                                .onGloballyPositioned { coordinates ->
                                    placements.registerGeometry(
                                        key = key,
                                        coordinates = coordinates,
                                        charStart = segment.startIndex,
                                        selectable = true,
                                    )
                                }
                                .testTag("reader_page_prose"),
                        )
                    }
                    is ReaderPageSegment.Code -> {
                        val codeLayout = ReaderCodeLayout.layout(
                            text = segment.block.text,
                            wrap = codeBlockWrap,
                            showLineNumbers = showCodeLineNumbers,
                            fontSizePx = with(density) { fontSizeSp.sp.toPx() },
                            availableWidthPx = availableWidthPx,
                        )
                        ReaderCodeBlockView(
                            block = segment.block,
                            layout = codeLayout,
                            fontSizeSp = fontSizeSp,
                            codeBlockWrap = codeBlockWrap,
                            showLineNumbers = showCodeLineNumbers,
                            registry = placements,
                            keyPrefix = "code_$segmentIndex",
                            inkColor = inkColor,
                            paperColor = paperColor,
                        )
                    }
                }
            }
        }
    }
}

/** Renders one Android code block body with optional gutter/panning. */
@Composable
private fun ReaderCodeBlockView(
    block: ReaderCodeBlockHit,
    layout: ReaderCodeBlockLayout,
    fontSizeSp: Int,
    codeBlockWrap: Boolean,
    showLineNumbers: Boolean,
    registry: ReaderTextPlacementRegistry,
    keyPrefix: String,
    inkColor: Color,
    paperColor: Color,
) {
    val density = LocalDensity.current
    val gutterDp = with(density) { layout.gutterWidthPx.toDp() }
    val codeLineHeight = (fontSizeSp * 1.45f).sp
    val codeBackground = androidx.compose.ui.graphics.lerp(paperColor, inkColor, 0.06f)
    val numberColor = androidx.compose.ui.graphics.lerp(inkColor, paperColor, 0.45f)
    val horizontalScroll = rememberScrollState()

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp)
            .background(codeBackground, RoundedCornerShape(6.dp))
            .onGloballyPositioned { coordinates ->
                if (layout.overflowExtentPx > 0f) {
                    registry.registerCodePanArea("${keyPrefix}_pan", coordinates)
                }
            }
            .testTag("reader_code_block"),
    ) {
        if (codeBlockWrap) {
            layout.lines.forEachIndexed { index, line ->
                val lineKey = "${keyPrefix}_line_$index"
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.Top,
                ) {
                    if (showLineNumbers) {
                        Text(
                            text = line.lineNumber?.toString() ?: "",
                            color = numberColor,
                            fontFamily = FontFamily.Monospace,
                            fontSize = fontSizeSp.sp,
                            lineHeight = codeLineHeight,
                            textAlign = TextAlign.End,
                            modifier = Modifier
                                .width(gutterDp)
                                .onGloballyPositioned { coordinates ->
                                    registry.registerBlocker("${lineKey}_number", coordinates)
                                }
                                .testTag("reader_code_line_number"),
                        )
                    }
                    Text(
                        text = line.text.ifEmpty { " " },
                        color = inkColor,
                        fontFamily = FontFamily.Monospace,
                        fontSize = fontSizeSp.sp,
                        lineHeight = codeLineHeight,
                        onTextLayout = { registry.registerLayout(lineKey, it) },
                        modifier = Modifier
                            .weight(1f)
                            .onGloballyPositioned { coordinates ->
                                registry.registerGeometry(
                                    key = lineKey,
                                    coordinates = coordinates,
                                    charStart = block.startIndex + line.startOffset,
                                    selectable = true,
                                )
                            }
                            .testTag("reader_code_line"),
                    )
                }
            }
        } else {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.Top,
            ) {
                if (showLineNumbers) {
                    Column(
                        modifier = Modifier
                            .width(gutterDp)
                            .onGloballyPositioned { coordinates ->
                                registry.registerBlocker("${keyPrefix}_gutter", coordinates)
                            }
                            .testTag("reader_code_line_numbers"),
                    ) {
                        layout.lines.forEach { line ->
                            Text(
                                text = line.lineNumber?.toString() ?: "",
                                color = numberColor,
                                fontFamily = FontFamily.Monospace,
                                fontSize = fontSizeSp.sp,
                                lineHeight = codeLineHeight,
                                textAlign = TextAlign.End,
                                maxLines = 1,
                                softWrap = false,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }
                }
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .horizontalScroll(horizontalScroll),
                ) {
                    Column {
                        layout.lines.forEachIndexed { index, line ->
                            val lineKey = "${keyPrefix}_line_$index"
                            Text(
                                text = line.text.ifEmpty { " " },
                                color = inkColor,
                                fontFamily = FontFamily.Monospace,
                                fontSize = fontSizeSp.sp,
                                lineHeight = codeLineHeight,
                                maxLines = 1,
                                softWrap = false,
                                onTextLayout = { registry.registerLayout(lineKey, it) },
                                modifier = Modifier
                                    .onGloballyPositioned { coordinates ->
                                        registry.registerGeometry(
                                            key = lineKey,
                                            coordinates = coordinates,
                                            charStart = block.startIndex + line.startOffset,
                                            selectable = true,
                                        )
                                    }
                                    .testTag("reader_code_line"),
                            )
                        }
                    }
                }
            }
        }
    }
}

/** One selectable text span resolved from an Android long-press point. */
private data class ReaderPlacementHit(
    val charOffset: Int,
    val selectable: Boolean,
)

/**
 * Tracks per-text-node geometry on the Android reader page so long-press
 * selection offsets remain exact for segmented prose and code rows.
 * Line-number nodes are recorded only as blockers, never as selectable text,
 * so gutter glyphs cannot participate in selection or shift `char_offset`.
 */
private class ReaderTextPlacementRegistry {
    private data class Entry(
        var layout: TextLayoutResult? = null,
        var origin: Offset = Offset.Zero,
        var size: IntSize = IntSize.Zero,
        var charStart: Int = 0,
        var selectable: Boolean = true,
    )

    private data class RectEntry(
        val origin: Offset,
        val size: IntSize,
    )

    private val entries = HashMap<String, Entry>()
    private val blockers = HashMap<String, RectEntry>()
    private val codePanAreas = HashMap<String, RectEntry>()

    fun registerLayout(key: String, layout: TextLayoutResult) {
        entries.getOrPut(key) { Entry() }.layout = layout
    }

    fun registerGeometry(
        key: String,
        coordinates: androidx.compose.ui.layout.LayoutCoordinates,
        charStart: Int,
        selectable: Boolean,
    ) {
        val entry = entries.getOrPut(key) { Entry() }
        entry.origin = coordinates.positionInRoot()
        entry.size = coordinates.size
        entry.charStart = charStart
        entry.selectable = selectable
    }

    fun registerBlocker(
        key: String,
        coordinates: androidx.compose.ui.layout.LayoutCoordinates,
    ) {
        blockers[key] = RectEntry(coordinates.positionInRoot(), coordinates.size)
    }

    fun registerCodePanArea(
        key: String,
        coordinates: androidx.compose.ui.layout.LayoutCoordinates,
    ) {
        codePanAreas[key] = RectEntry(coordinates.positionInRoot(), coordinates.size)
    }

    fun isInCodePanArea(rootPosition: Offset): Boolean =
        codePanAreas.values.any { contains(it.origin, it.size, rootPosition) }

    fun locate(rootPosition: Offset): ReaderPlacementHit? {
        if (blockers.values.any { contains(it.origin, it.size, rootPosition) }) {
            return null
        }
        val active = entries.values.filter {
            it.layout != null && it.size.width > 0 && it.size.height > 0
        }
        if (active.isEmpty()) return null
        val chosen = active.firstOrNull { contains(it.origin, it.size, rootPosition) }
            ?: active.minByOrNull { distanceSquared(it, rootPosition) }
            ?: return null
        val layout = chosen.layout ?: return null
        val length = layout.layoutInput.text.length
        if (length <= 0) return null
        val local = Offset(
            rootPosition.x - chosen.origin.x,
            rootPosition.y - chosen.origin.y,
        )
        val indexInText = layout.getOffsetForPosition(local).coerceIn(0, length - 1)
        return ReaderPlacementHit(
            charOffset = chosen.charStart + indexInText,
            selectable = chosen.selectable,
        )
    }

    private fun contains(origin: Offset, size: IntSize, point: Offset): Boolean =
        point.x >= origin.x &&
            point.y >= origin.y &&
            point.x <= origin.x + size.width &&
            point.y <= origin.y + size.height

    private fun distanceSquared(entry: Entry, point: Offset): Float {
        val clampedX = point.x.coerceIn(entry.origin.x, entry.origin.x + entry.size.width)
        val clampedY = point.y.coerceIn(entry.origin.y, entry.origin.y + entry.size.height)
        val dx = point.x - clampedX
        val dy = point.y - clampedY
        return dx * dx + dy * dy
    }
}

/** Gear icon opening the reader typography settings page from the index panel. */
@Composable
private fun GearIcon(tint: Color = Color(0xFF7A5230)) {
    Canvas(modifier = Modifier.size(24.dp)) {
        val center = Offset(size.width / 2f, size.height / 2f)
        val outer = size.minDimension * 0.46f
        val body = size.minDimension * 0.30f
        val toothHalfWidth = size.minDimension * 0.085f
        repeat(8) { index ->
            rotate(degrees = index * 45f, pivot = center) {
                drawRoundRect(
                    color = tint,
                    topLeft = Offset(center.x - toothHalfWidth, center.y - outer),
                    size = Size(toothHalfWidth * 2f, outer - body + toothHalfWidth),
                    cornerRadius = CornerRadius(toothHalfWidth, toothHalfWidth),
                )
            }
        }
        drawCircle(color = tint, radius = body, center = center)
        drawCircle(color = Color(0xFFFBF3E4), radius = body * 0.42f, center = center)
    }
}

/** Compact, light-weight footer action placed close to the screen bottom edge. */
@Composable
private fun ReaderFooterAction(
    label: String,
    enabled: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Text(
        text = label,
        color = if (enabled) Color(0xFF7A5230) else Color(0x597A5230),
        fontSize = 12.sp,
        fontWeight = FontWeight.Light,
        modifier = modifier
            .clickable(enabled = enabled, onClick = onClick)
            .padding(horizontal = 8.dp, vertical = 4.dp),
    )
}

/**
 * Renders styled blocks resolved by the Rust `vplib-reader` engine (EPUB CSS
 * cascade): heading scale/alignment, paragraph first-line indent (2em),
 * inline bold/italic/colors/code, blockquotes, lists, code blocks and dividers.
 * Android must not re-implement HTML/CSS parsing in Kotlin.
 */
@Composable
private fun ReaderBlocksContent(
    blocks: List<ReaderBlock>,
    fontFamily: FontFamily,
    fontSizeSp: Float,
    codeBlockWrap: Boolean,
    placements: ReaderTextPlacementRegistry,
    inkColor: Color,
    paperColor: Color,
) {
    val density = LocalDensity.current
    var charCursor = 0
    blocks.forEachIndexed { blockIndex, block ->
        val blockCharStart = charCursor
        charCursor += block.text.length + 1
        val key = "rust_block_$blockIndex"
        when (block.kind) {
            "divider" -> {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(vertical = 10.dp)
                        .height(1.dp)
                        .background(inkColor.copy(alpha = 0.25f)),
                )
            }
            "image" -> {
                ReaderImageBlock(
                    block = block,
                    fontSizeSp = fontSizeSp,
                    fontFamily = fontFamily,
                    inkColor = inkColor,
                )
            }
            else -> {
                val blockScale = (block.fontSizePercent / 100f).coerceIn(0.5f, 4f)
                val blockFontSizeSp = (fontSizeSp * blockScale).coerceAtLeast(6f)
                val annotated = buildAnnotatedString {
                    block.spans.forEach { span ->
                        val spanColor = if (span.colorHex.isNotBlank()) {
                            readerColor(span.colorHex, inkColor)
                        } else {
                            Color.Unspecified
                        }
                        val spanStyle = SpanStyle(
                            color = spanColor,
                            fontWeight = if (span.bold || block.bold) FontWeight.Bold else null,
                            fontStyle = if (span.italic || block.italic) FontStyle.Italic else null,
                            fontFamily = if (span.monospace || block.monospace) {
                                FontFamily.Monospace
                            } else {
                                null
                            },
                            fontSize = if (span.fontSizePercent != 100f) {
                                (blockFontSizeSp * span.fontSizePercent / 100f).sp
                            } else {
                                androidx.compose.ui.unit.TextUnit.Unspecified
                            },
                            baselineShift = when {
                                span.superscript -> BaselineShift.Superscript
                                span.subscript -> BaselineShift.Subscript
                                else -> null
                            },
                        )
                        withStyle(spanStyle) { append(span.text) }
                    }
                }
                val isCode = block.kind == "code" || block.monospace
                val isBlockquote = block.kind == "blockquote"
                // Rust computes inter-block gaps from the base font size, not
                // the scaled heading/code font size, so use the same base here.
                val topPadding = with(density) {
                    (fontSizeSp * block.marginTopEm).sp.toDp()
                }
                val bottomPadding = with(density) {
                    (fontSizeSp * block.marginBottomEm).sp.toDp()
                }
                val leftPadding = with(density) {
                    (blockFontSizeSp * block.leftIndentEm).sp.toDp()
                }
                val padStart = with(density) { block.paddingLeftPx.toDp() }
                val padTop = with(density) { block.paddingTopPx.toDp() }
                val padEnd = with(density) { block.paddingRightPx.toDp() }
                val padBottom = with(density) { block.paddingBottomPx.toDp() }
                val borderLeft = with(density) { block.borderLeftPx.toDp() }
                var textModifier: Modifier = Modifier.fillMaxWidth()
                if (isCode) {
                    textModifier = textModifier
                        .padding(top = topPadding)
                        .background(
                            androidx.compose.ui.graphics.lerp(paperColor, inkColor, 0.06f),
                            RoundedCornerShape(6.dp),
                        )
                        .padding(
                            start = padStart,
                            top = padTop,
                            end = padEnd,
                            bottom = padBottom,
                        )
                        .then(
                            if (!codeBlockWrap) {
                                Modifier.horizontalScroll(rememberScrollState())
                            } else {
                                Modifier
                            },
                        )
                } else if (isBlockquote) {
                    textModifier = textModifier
                        .padding(top = topPadding, bottom = bottomPadding)
                        .background(inkColor.copy(alpha = 0.07f), RoundedCornerShape(2.dp))
                        .padding(
                            start = borderLeft + padStart,
                            top = padTop,
                            end = padEnd,
                            bottom = padBottom,
                        )
                } else {
                    textModifier = textModifier.padding(
                        start = leftPadding,
                        top = topPadding,
                        bottom = bottomPadding,
                    )
                }
                val textAlign = when (block.align) {
                    ReaderTextAlign.CENTER -> TextAlign.Center
                    ReaderTextAlign.RIGHT -> TextAlign.End
                    ReaderTextAlign.JUSTIFY -> TextAlign.Justify
                    ReaderTextAlign.LEFT -> TextAlign.Start
                }
                val firstLineIndent = if (
                    block.firstLineIndentEm > 0f &&
                    block.kind != "heading" &&
                    block.kind != "code"
                ) {
                    (blockFontSizeSp * block.firstLineIndentEm).sp
                } else {
                    0.sp
                }
                Text(
                    text = annotated,
                    softWrap = true,
                    overflow = TextOverflow.Visible,
                    style = TextStyle(
                        color = inkColor,
                        fontFamily = if (isCode) FontFamily.Monospace else fontFamily,
                        fontSize = blockFontSizeSp.sp,
                        lineHeight = (blockFontSizeSp * READER_LINE_HEIGHT_MULTIPLIER).sp,
                        fontWeight = if (block.bold) FontWeight.Bold else FontWeight.Normal,
                        fontStyle = if (block.italic) FontStyle.Italic else FontStyle.Normal,
                        textAlign = textAlign,
                        textIndent = TextIndent(firstLine = firstLineIndent),
                    ),
                    onTextLayout = { placements.registerLayout(key, it) },
                    modifier = textModifier
                        .onGloballyPositioned { coordinates ->
                            placements.registerGeometry(
                                key = key,
                                coordinates = coordinates,
                                charStart = blockCharStart,
                                selectable = true,
                            )
                        }
                        .testTag("reader_page_prose"),
                )
            }
        }
    }
}

/**
 * Renders one EPUB image block: decodes the raw bytes carried by the Rust
 * layout DTO and draws it in the fitted display box computed by Rust, falling
 * back to the `[图片]` placeholder when the resource is missing or undecodable.
 */
@Composable
private fun ReaderImageBlock(
    block: ReaderBlock,
    fontSizeSp: Float,
    fontFamily: FontFamily,
    inkColor: Color,
) {
    val density = LocalDensity.current
    val topPadding = with(density) { (fontSizeSp * block.marginTopEm).sp.toDp() }
    val bottomPadding = with(density) { (fontSizeSp * block.marginBottomEm).sp.toDp() }
    val bitmap = remember(block.imageData) {
        if (block.imageData.isEmpty()) {
            null
        } else {
            runCatching { BitmapFactory.decodeByteArray(block.imageData, 0, block.imageData.size) }
                .getOrNull()
        }
    }
    if (bitmap != null) {
        val widthDp = with(density) { block.imageWidthPx.coerceAtLeast(1f).toDp() }
        val heightDp = with(density) { block.imageHeightPx.coerceAtLeast(1f).toDp() }
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .padding(top = topPadding, bottom = bottomPadding),
            contentAlignment = Alignment.Center,
        ) {
            Image(
                bitmap = bitmap.asImageBitmap(),
                contentDescription = block.imageSrc.takeIf { it.isNotBlank() },
                modifier = Modifier
                    .size(widthDp, heightDp)
                    .testTag("reader_page_image"),
            )
        }
    } else {
        Text(
            text = block.text,
            color = inkColor,
            fontFamily = fontFamily,
            fontSize = fontSizeSp.sp,
            lineHeight = (fontSizeSp * READER_LINE_HEIGHT_MULTIPLIER).sp,
            modifier = Modifier
                .fillMaxWidth()
                .padding(top = topPadding, bottom = bottomPadding)
                .testTag("reader_page_prose"),
        )
    }
}

private fun readerColor(hex: String, fallback: Color): Color {
    val raw = hex.trim().removePrefix("#")
    if (raw.length != 6) return fallback
    val value = raw.toLongOrNull(16) ?: return fallback
    return Color(0xFF000000L or value)
}



