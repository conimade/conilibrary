package com.vplib.ui.library3d

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.zIndex
import com.vplib.data.parser.CategoryRule
import kotlin.math.abs
import kotlin.math.roundToInt

private val SHELF_WOOD_DARK = Color(0xFF6E421F)
private val SHELF_WOOD_MID = Color(0xFFA66B37)
private val SHELF_WOOD_LIGHT = Color(0xFFD9A25E)
private val SHELF_WOOD_HIGHLIGHT = Color(0xFFF2CE94)
private val SHELF_BACK_WALL = Color(0xFF4A2A14)
private val SHELF_INTERIOR_TOP = Color(0xFF36200F)
private val SHELF_INTERIOR_BOTTOM = Color(0xFF5B371B)
private const val SHELF_UNITS = 5
private const val SHELF_TIERS = 6
private const val TIER_WIDTH_BUDGET_DP = 64f
private const val MIN_ZOOM = 0.85f
private const val MAX_ZOOM = 3.2f
private val SHELF_UNIT_SPACING = 5.dp
private val SHELF_BOARD_HEIGHT = 7.dp

/** Colour families used by decorative filler spines so every cell stays colourful. */
private val FILLER_ACCENT_HUES = floatArrayOf(213f, 26f, 138f, 274f, 43f, 188f, 353f)

private data class FillerSpine(
    val leftDp: Float,
    val widthDp: Float,
    val heightFraction: Float,
    val hue: Float,
    val saturation: Float,
    val lightness: Float,
    val bandMode: Int,
    val labelMode: Int,
)

private data class SpinePlacement(
    val book: LibraryBook,
    val unit: Int,
    val tier: Int,
    val widthDp: Float,
    val heightFraction: Float,
) {
    /** Tier-major persisted shelf bay slot shared with Windows (0..29). */
    val slotIndex: Int get() = tier * SHELF_UNITS + unit
}

/** Deterministic 32-bit hash so spine geometry stays stable across recompositions. */
private fun stableHash(text: String, salt: Int = 0): Int {
    var h = 0x811C9DC5.toInt() xor salt
    for (ch in text) {
        h = h xor ch.code
        h *= 16777619
    }
    return h
}

private fun layoutSpines(books: List<LibraryBook>): List<List<SpinePlacement>> {
    // Stored column-major as [unit * SHELF_TIERS + tier] to preserve the 5x6
    // Compose grid order, while persisted `shelfSlot` is tier-major (slot =
    // tier * SHELF_UNITS + unit), matching the Windows client.
    val tiers = MutableList(SHELF_UNITS * SHELF_TIERS) { mutableListOf<SpinePlacement>() }
    val cellWidths = FloatArray(SHELF_UNITS * SHELF_TIERS)
    fun makePlacement(book: LibraryBook, unit: Int, tier: Int): SpinePlacement {
        val seed = stableHash(book.title + book.id, book.id.toInt())
        val widthDp = 15f + (abs(seed) % 7).toFloat()
        val heightFraction = 0.82f + ((abs(seed / 7) % 17).toFloat() / 100f)
        return SpinePlacement(book, unit, tier, widthDp, heightFraction)
    }
    val autoBooks = ArrayList<LibraryBook>(books.size)
    for (book in books) {
        val slot = book.shelfSlot
        if (slot != null && slot in 0 until SHELF_UNITS * SHELF_TIERS) {
            val unit = slot % SHELF_UNITS
            val tier = slot / SHELF_UNITS
            val cellIndex = unit * SHELF_TIERS + tier
            val placement = makePlacement(book, unit, tier)
            tiers[cellIndex].add(placement)
            cellWidths[cellIndex] += placement.widthDp
        } else {
            autoBooks.add(book)
        }
    }
    var unit = 0
    var tier = 0
    var cursor = 0
    var usedWidth = cellWidths[0]
    fun advance() {
        tier += 1
        if (tier >= SHELF_TIERS) {
            tier = 0
            unit += 1
        }
        cursor = unit * SHELF_TIERS + tier
        usedWidth = if (cursor in cellWidths.indices) cellWidths[cursor] else 0f
    }
    for (book in autoBooks) {
        if (unit >= SHELF_UNITS) break
        val seed = stableHash(book.title + book.id, book.id.toInt())
        val widthDp = 15f + (abs(seed) % 7).toFloat()
        while (unit < SHELF_UNITS &&
            usedWidth > 0f &&
            usedWidth + widthDp > TIER_WIDTH_BUDGET_DP
        ) {
            advance()
        }
        if (unit >= SHELF_UNITS) break
        val heightFraction = 0.82f + ((abs(seed / 7) % 17).toFloat() / 100f)
        val placement = SpinePlacement(book, unit, tier, widthDp, heightFraction)
        val cellIndex = unit * SHELF_TIERS + tier
        tiers[cellIndex].add(placement)
        cellWidths[cellIndex] += widthDp
        usedWidth = cellWidths[cellIndex]
    }
    return tiers
}

private fun stablePositive(hash: Int): Int = hash and 0x7FFFFFFF

/** Builds a deterministic, tightly packed row of decorative filler spines. */
private fun generateFillerSpines(
    categoryId: Int,
    unit: Int,
    tier: Int,
    categoryColor: Color,
): List<FillerSpine> {
    val hsl = FloatArray(3)
    androidx.core.graphics.ColorUtils.colorToHSL(
        android.graphics.Color.rgb(
            (categoryColor.red * 255f).roundToInt(),
            (categoryColor.green * 255f).roundToInt(),
            (categoryColor.blue * 255f).roundToInt(),
        ),
        hsl,
    )
    val categoryHue = hsl[0]
    val cellSeed = stableHash("filler-$categoryId-$unit-$tier", categoryId * 131 + unit * 37 + tier * 101)
    val spines = ArrayList<FillerSpine>(16)
    var cursor = 0f
    var index = 0
    while (cursor < 130f && index < 24) {
        val seed = stableHash("f-$index", cellSeed)
        val width = 6.4f + (stablePositive(seed) % 5) * 0.85f
        val height = 0.72f + (stablePositive(seed / 7) % 24) / 100f
        val useAccent = (stablePositive(seed / 11) % 100) < 52
        val jitter = ((stablePositive(seed / 13) % 37) - 18).toFloat()
        val hue = if (useAccent) {
            val base = FILLER_ACCENT_HUES[stablePositive(seed / 17) % FILLER_ACCENT_HUES.size]
            (base + jitter * 0.4f + 360f) % 360f
        } else {
            (categoryHue + jitter + 360f) % 360f
        }
        val saturation = 0.42f + (stablePositive(seed / 19) % 22) / 100f
        val lightness = 0.34f + (stablePositive(seed / 23) % 22) / 100f
        val bandMode = stablePositive(seed / 29) % 4
        val labelMode = stablePositive(seed / 31) % 3
        spines.add(
            FillerSpine(
                leftDp = cursor,
                widthDp = (width - 0.55f).coerceAtLeast(3.5f),
                heightFraction = height,
                hue = hue,
                saturation = saturation,
                lightness = lightness,
                bandMode = bandMode,
                labelMode = labelMode,
            ),
        )
        cursor += width
        index += 1
    }
    return spines
}

/** Paints a full shelf row of warm, colourful filler spines on one canvas. */
private fun DrawScope.drawFillerSpines(fillers: List<FillerSpine>) {
    val wPx = size.width
    val hPx = size.height
    if (wPx <= 0f || hPx <= 0f) return
    val dp = 1.dp.toPx()
    val padBottom = 1.5f * dp
    val usableH = (hPx - padBottom).coerceAtLeast(1f)
    for (filler in fillers) {
        val left = filler.leftDp * dp
        if (left >= wPx) break
        val right = (left + filler.widthDp.coerceAtLeast(3.5f) * dp).coerceAtMost(wPx)
        val width = (right - left).coerceAtLeast(1f)
        val spineH = usableH * filler.heightFraction
        val top = hPx - padBottom - spineH
        val face = Color.hsl(filler.hue, filler.saturation, filler.lightness)
        drawRect(face, topLeft = Offset(left, top), size = Size(width, spineH))
        // Rounded-looking highlight and shadow edges.
        val lightW = (width * 0.16f).coerceAtLeast(1f)
        drawRect(
            Color.White.copy(alpha = 0.18f),
            topLeft = Offset(left, top),
            size = Size(lightW, spineH),
        )
        val darkW = (width * 0.18f).coerceAtLeast(1f)
        drawRect(
            Color.Black.copy(alpha = 0.30f),
            topLeft = Offset(right - darkW, top),
            size = Size(darkW, spineH),
        )
        // Top cap and bottom foot band.
        val capH = (1.5f * dp).coerceAtLeast(1f)
        drawRect(
            Color.White.copy(alpha = 0.25f),
            topLeft = Offset(left, top),
            size = Size(width, capH),
        )
        val footH = (2.4f * dp).coerceAtLeast(1.5f)
        drawRect(
            Color.Black.copy(alpha = 0.28f),
            topLeft = Offset(left, top + spineH - footH),
            size = Size(width, footH),
        )
        // Decorative raised bands near the spine head and tail.
        val bandH = (1.3f * dp).coerceAtLeast(0.8f)
        when (filler.bandMode) {
            1 -> {
                val gold = Color(0xFFF3DDAF).copy(alpha = 0.72f)
                drawRect(gold, Offset(left, top + spineH * 0.12f), Size(width, bandH))
                drawRect(gold, Offset(left, top + spineH * 0.80f), Size(width, bandH))
            }
            2 -> {
                val gold = Color(0xFFE7BE74).copy(alpha = 0.62f)
                drawRect(gold, Offset(left, top + spineH * 0.07f), Size(width, bandH))
                drawRect(gold, Offset(left, top + spineH * 0.16f), Size(width, bandH))
                drawRect(gold, Offset(left, top + spineH * 0.78f), Size(width, bandH))
            }
            3 -> {
                val ink = Color.Black.copy(alpha = 0.26f)
                drawRect(ink, Offset(left, top + spineH * 0.20f), Size(width, bandH))
                drawRect(ink, Offset(left, top + spineH * 0.84f), Size(width, bandH))
            }
        }
        if (filler.labelMode == 1 || filler.labelMode == 2) {
            // Small cream paper label glued to some spines.
            val labelH = (spineH * 0.105f).coerceIn(3.2f * dp, 6.4f * dp)
            val labelW = (width * 0.70f).coerceAtLeast(2.5f * dp)
            val labelX = left + (width - labelW) * 0.5f
            val labelY = if (filler.labelMode == 1) {
                top + spineH * 0.17f
            } else {
                top + spineH * 0.70f
            }
            drawRect(
                Color(0xFFF1E3C8).copy(alpha = 0.92f),
                topLeft = Offset(labelX, labelY),
                size = Size(labelW, labelH),
            )
            val inkLine = (0.7f * dp).coerceAtLeast(0.5f)
            drawRect(
                Color(0xFF3E2A1A).copy(alpha = 0.62f),
                topLeft = Offset(labelX + labelW * 0.18f, labelY + labelH * 0.28f),
                size = Size(labelW * 0.64f, inkLine),
            )
            drawRect(
                Color(0xFF3E2A1A).copy(alpha = 0.45f),
                topLeft = Offset(labelX + labelW * 0.24f, labelY + labelH * 0.62f),
                size = Size(labelW * 0.52f, inkLine),
            )
        } else {
            // Vertical title glyph blocks.
            val ink = if (filler.lightness < 0.46f) {
                Color(0xFFF6E8D2).copy(alpha = 0.80f)
            } else {
                Color(0xFF2E1D12).copy(alpha = 0.70f)
            }
            val strokeW = (width * 0.30f).coerceIn(1f * dp, 2.4f * dp)
            val strokeH = (spineH * 0.032f).coerceIn(1.1f * dp, 3f * dp)
            val stride = (spineH * 0.078f).coerceAtLeast(3.2f * dp)
            var y = top + spineH * 0.13f
            var count = 0
            while (y + strokeH < top + spineH * 0.82f && count < 7) {
                drawRect(
                    ink,
                    topLeft = Offset(left + (width - strokeW) * 0.5f, y),
                    size = Size(strokeW, strokeH),
                )
                y += stride
                count += 1
            }
        }
    }
    // Soft interior shadows: top overhang, bottom board shadow and side walls.
    val topShadow = (hPx * 0.16f).coerceAtLeast(1f)
    drawRect(
        brush = Brush.verticalGradient(
            colors = listOf(Color.Black.copy(alpha = 0.36f), Color.Transparent),
            startY = 0f,
            endY = topShadow,
        ),
        topLeft = Offset(0f, 0f),
        size = Size(wPx, topShadow),
    )
    val bottomShadow = (hPx * 0.12f).coerceAtLeast(1f)
    drawRect(
        brush = Brush.verticalGradient(
            colors = listOf(Color.Transparent, Color.Black.copy(alpha = 0.24f)),
            startY = hPx - bottomShadow,
            endY = hPx,
        ),
        topLeft = Offset(0f, hPx - bottomShadow),
        size = Size(wPx, bottomShadow),
    )
    val sideShadow = (wPx * 0.10f).coerceAtLeast(1f)
    drawRect(
        brush = Brush.horizontalGradient(
            colors = listOf(Color.Black.copy(alpha = 0.34f), Color.Transparent),
            startX = 0f,
            endX = sideShadow,
        ),
        topLeft = Offset(0f, 0f),
        size = Size(sideShadow, hPx),
    )
    drawRect(
        brush = Brush.horizontalGradient(
            colors = listOf(Color.Transparent, Color.Black.copy(alpha = 0.34f)),
            startX = wPx - sideShadow,
            endX = wPx,
        ),
        topLeft = Offset(wPx - sideShadow, 0f),
        size = Size(sideShadow, hPx),
    )
}

private fun isCjkChar(ch: Char): Boolean =
    ch in '\u4E00'..'\u9FFF' ||
        ch in '\u3400'..'\u4DBF' ||
        ch in '\u3040'..'\u30FF' ||
        ch in '\uAC00'..'\uD7AF' ||
        ch in '\uF900'..'\uFAFF'

/**
 * True when [title] contains any non-CJK letter, i.e. an English title or a
 * mixed Chinese-English title. Such titles are rotated 90 degrees clockwise
 * on the spine so they read top-to-bottom like real book spines, while
 * Chinese-only and symbol/digit-only titles keep stacked upright glyphs.
 */
internal fun isRotatedSpineTitle(title: String): Boolean =
    title.any { ch -> ch.isLetter() && !isCjkChar(ch) }

/** Per-book spine color: category hue with deterministic saturation/lightness variation. */
private fun spineColor(categoryColor: Color, seed: Int): Color {
    val hsl = FloatArray(3)
    androidx.core.graphics.ColorUtils.colorToHSL(
        android.graphics.Color.rgb(
            (categoryColor.red * 255f).roundToInt(),
            (categoryColor.green * 255f).roundToInt(),
            (categoryColor.blue * 255f).roundToInt(),
        ),
        hsl,
    )
    val hue = (hsl[0] + ((abs(seed / 13) % 13) - 6) * 2.0f + 360f) % 360f
    val saturation = (0.46f + (abs(seed / 17) % 24) / 100f).coerceIn(0.32f, 0.74f)
    val lightness = (0.34f + (abs(seed / 23) % 22) / 100f).coerceIn(0.26f, 0.60f)
    return Color.hsl(hue, saturation, lightness)
}

/**
 * L2 front shelf view: five warm-wood shelf units, each six tiers high, showing
 * only upright book spines (side faces) with vertical spine titles, bands,
 * status ribbon and progress.
 *
 * The bookcase is rendered with 3D perspective (tilted shelf plane plus per-unit
 * yaw and camera parallax) and supports two-finger pinch zoom / pan for finding
 * books, double-tap to reset zoom, and single-finger horizontal swipe to switch
 * to the adjacent category shelf while at default zoom.
 */
@Composable
fun L2ShelfScreen(
    books: List<LibraryBook>,
    categories: List<CategoryRule>,
    categoryId: Int,
    onBack: () -> Unit,
    onSelectCategory: (Int) -> Unit,
    onBookClick: (LibraryBook) -> Unit,
    onImportFiles: () -> Unit,
    onImportFolder: (() -> Unit)? = null,
    importStatus: String? = null,
    isImporting: Boolean = false,
    highlightedBookId: ULong? = null,
    /** Called after a long-press drag drops a book into a tier-major bay slot 0..29. */
    onBookSlotChanged: ((LibraryBook, Int) -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val sortedCategories = remember(categories) { categories.sortedBy { it.id } }
    val category = remember(sortedCategories, categoryId) {
        sortedCategories.firstOrNull { it.id == categoryId }
    }
    val categoryName = category?.name ?: "分类 $categoryId"
    val zone = category?.zone ?: "?"
    val color = parseHexColor(category?.colorHex ?: "#8B5A3C")
    val categoryBooks = remember(books, categoryId) {
        books.filter { it.categoryId == categoryId }
    }
    val tiers = remember(categoryBooks) { layoutSpines(categoryBooks) }
    val laidOutCount = remember(tiers) { tiers.sumOf { it.size } }
    val density = LocalDensity.current
    val focusRequester = remember { FocusRequester() }

    var zoom by remember(categoryId) { mutableStateOf(1f) }
    var pan by remember(categoryId) { mutableStateOf(Offset.Zero) }
    var gestureLogState by remember(categoryId) { mutableStateOf(0) }
    var draggingBookId by remember(categoryId) { mutableStateOf<ULong?>(null) }
    var dragTargetSlot by remember(categoryId) { mutableStateOf<Int?>(null) }
    val cellBounds = remember(categoryId) { mutableStateMapOf<Int, Rect>() }
    val currentOnBookSlotChanged by rememberUpdatedState(onBookSlotChanged)

    fun updateDragTarget(rootPosition: Offset) {
        dragTargetSlot = cellBounds.entries
            .firstOrNull { (_, bounds) -> bounds.contains(rootPosition) }
            ?.key
    }

    fun finishSpineDrag(commit: Boolean, book: LibraryBook) {
        val target = dragTargetSlot
        draggingBookId = null
        dragTargetSlot = null
        if (commit && target != null && target in 0 until SHELF_UNITS * SHELF_TIERS) {
            android.util.Log.i(
                "VplibL2",
                "spine drop book=${book.id} category=$categoryId slot=$target",
            )
            currentOnBookSlotChanged?.invoke(book, target)
        }
    }

    fun resetZoom() {
        zoom = 1f
        pan = Offset.Zero
    }

    fun switchBy(delta: Int, source: String = "gesture") {
        if (sortedCategories.isEmpty()) return
        // Neighbour switching stays inside the current A-E zone and clamps at
        // the boundary instead of wrapping into another zone.
        val zoneCategories = sortedCategories.filter { it.zone == zone }
        val zoneList = if (zoneCategories.isNotEmpty()) zoneCategories else sortedCategories
        val base = zoneList.indexOfFirst { it.id == categoryId }
        if (base < 0) return
        val next = base + delta
        if (next !in zoneList.indices) {
            android.util.Log.i(
                "VplibL2",
                "shelf_switch boundary category=$categoryId zone=$zone delta=$delta source=$source",
            )
            return
        }
        val target = zoneList[next].id
        android.util.Log.i(
            "VplibL2",
            "shelf_switch adjacent shelf from=$categoryId to=$target zone=$zone source=$source",
        )
        onSelectCategory(target)
    }

    LaunchedEffect(categoryId) {
        runCatching { focusRequester.requestFocus() }
    }

    LaunchedEffect(categoryId, categoryBooks.size, highlightedBookId) {
        if (highlightedBookId != null && categoryBooks.any { it.id == highlightedBookId }) {
            android.util.Log.i(
                "VplibL2",
                "spine highlight book=$highlightedBookId category=$categoryId",
            )
        }
    }

    LaunchedEffect(categoryId, categoryBooks.size) {
        zoom = 1f
        pan = Offset.Zero
        android.util.Log.i(
            "VplibL2",
            "L2 shelf front view category=$categoryId name=$categoryName zone=$zone " +
                "5x6 grid slots=30 books=${categoryBooks.size} laid_out=$laidOutCount " +
                "spine_only=true perspective3d=true spines rendered",
        )
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(SHELF_BACK_WALL)
            .testTag("l2_shelf")
            .focusRequester(focusRequester)
            .onPreviewKeyEvent { event ->
                if (event.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
                when (event.key) {
                    Key.DirectionLeft -> {
                        switchBy(-1, source = "key")
                        true
                    }
                    Key.DirectionRight -> {
                        switchBy(1, source = "key")
                        true
                    }
                    else -> false
                }
            }
            .focusable(),
    ) {
        Column(modifier = Modifier.fillMaxSize().padding(horizontal = 8.dp, vertical = 8.dp)) {
            Surface(
                modifier = Modifier.fillMaxWidth().testTag("l2_top_bar"),
                shape = RoundedCornerShape(12.dp),
                color = Color(0xDD3B2415),
                tonalElevation = 4.dp,
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 6.dp, vertical = 4.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        TextButton(
                            onClick = onBack,
                            modifier = Modifier.testTag("l2_back_button"),
                        ) {
                            Text("返回 L1", color = Color.White)
                        }
                        Text(
                            text = "$categoryName · $zone 区",
                            color = Color.White,
                            fontSize = 16.sp,
                            fontWeight = FontWeight.SemiBold,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f).testTag("l2_category_title"),
                        )
                        TextButton(
                            onClick = onImportFiles,
                            enabled = !isImporting,
                            modifier = Modifier.testTag("l2_import_button"),
                        ) {
                            Text(
                                text = if (isImporting) "导入中…" else "导入图书",
                                color = Color(0xFFFFE0B2),
                                fontSize = 12.sp,
                            )
                        }
                        if (onImportFolder != null) {
                            TextButton(
                                onClick = onImportFolder,
                                enabled = !isImporting,
                                modifier = Modifier.testTag("l2_import_folder_button"),
                            ) {
                                Text(
                                    text = "导入文件夹",
                                    color = Color(0xFFFFE0B2),
                                    fontSize = 12.sp,
                                )
                            }
                        }
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(
                            modifier = Modifier.weight(1f).padding(start = 12.dp),
                        ) {
                            Text(
                                text = "${categoryBooks.size} 本藏书 · 5列 × 6层" +
                                    if (!importStatus.isNullOrBlank()) " · $importStatus" else "",
                                color = Color(0xFFFFE0B2),
                                fontSize = 11.sp,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.testTag("l2_book_count"),
                            )
                            Text(
                                text = if (zoom > 1.02f) {
                                    "已放大 ${"%.1f".format(zoom)}x · 双指移动 / 双击复位"
                                } else {
                                    "双指缩放查找 · 双击放大 · 左右滑动换架"
                                },
                                color = Color(0xFFE8C9A6).copy(alpha = 0.8f),
                                fontSize = 9.sp,
                                maxLines = 1,
                                modifier = Modifier.testTag("l2_zoom_hint"),
                            )
                        }
                        TextButton(
                            onClick = {
                                zoom = 1f
                                pan = Offset.Zero
                            },
                            enabled = zoom > 1.02f,
                            modifier = Modifier.testTag("l2_zoom_reset"),
                        ) {
                            Text("复位", color = Color.White, fontSize = 11.sp)
                        }
                        TextButton(
                            onClick = { switchBy(-1) },
                            modifier = Modifier.testTag("l2_prev_shelf"),
                        ) {
                            Text("上一架", color = Color.White, fontSize = 12.sp)
                        }
                        TextButton(
                            onClick = { switchBy(1) },
                            modifier = Modifier.testTag("l2_next_shelf"),
                        ) {
                            Text("下一架", color = Color.White, fontSize = 12.sp)
                        }
                    }
                }
            }

            Spacer(Modifier.height(6.dp))

            // 3D bookcase: five vertical shelf units with perspective tilt and pinch zoom.
            Surface(
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f)
                    .testTag("l2_shelf_frame")
                    .pointerInput(categoryId) {
                        detectTapGestures(
                            onTap = { LibrarySurfaceView.notifyActiveUserActivity() },
                            onDoubleTap = {
                                LibrarySurfaceView.notifyActiveUserActivity()
                                if (zoom > 1.02f) {
                                    zoom = 1f
                                    pan = Offset.Zero
                                    android.util.Log.i("VplibL2", "L2 pinch zoom=1.00 reset")
                                } else {
                                    zoom = 2.0f
                                    pan = Offset.Zero
                                    android.util.Log.i("VplibL2", "L2 pinch zoom=2.00 double_tap")
                                }
                            },
                        )
                    }
                    .pointerInput(categoryId) {
                        awaitEachGesture {
                            awaitFirstDown(requireUnconsumed = false)
                            LibrarySurfaceView.notifyActiveUserActivity()
                            var mode = 0 // 0 = undecided, 1 = single pointer, 2 = transform
                            var swipeTotal = 0f
                            var lastLog = 0L
                            do {
                                val event = awaitPointerEvent()
                                if (event.changes.any { it.pressed }) {
                                    LibrarySurfaceView.notifyActiveUserActivity()
                                }
                                val pressed = event.changes.filter { it.pressed }
                                if (pressed.size >= 2) {
                                    mode = 2
                                    val zoomFactor = event.calculateZoom()
                                    val panDelta = event.calculatePan()
                                    if (zoomFactor != 1f || panDelta != Offset.Zero) {
                                        val newZoom = (zoom * zoomFactor).coerceIn(MIN_ZOOM, MAX_ZOOM)
                                        zoom = newZoom
                                        // Unlimited pan: never clamp the shelf offset so it can be
                                        // dragged freely past any edge at every zoom level.
                                        pan = Offset(pan.x + panDelta.x, pan.y + panDelta.y)
                                        val now = System.currentTimeMillis()
                                        if (now - lastLog > 350L) {
                                            lastLog = now
                                            gestureLogState += 1
                                            android.util.Log.i(
                                                "VplibL2",
                                                "L2 pinch zoom=%.2f pan=(%.0f,%.0f)".format(
                                                    zoom,
                                                    pan.x,
                                                    pan.y,
                                                ),
                                            )
                                        }
                                        event.changes.forEach { change ->
                                            if (change.positionChanged()) change.consume()
                                        }
                                    }
                                } else if (pressed.size == 1) {
                                    val change = pressed[0]
                                    if (mode == 0) mode = 1
                                    if (mode == 1 && draggingBookId == null && !change.isConsumed) {
                                        val dx = change.position.x - change.previousPosition.x
                                        val dy = change.position.y - change.previousPosition.y
                                        if (zoom > 1.02f) {
                                            // Unlimited drag pan without boundary clamping.
                                            pan = Offset(pan.x + dx, pan.y + dy)
                                            change.consume()
                                        } else {
                                            swipeTotal += dx
                                        }
                                    }
                                }
                            } while (event.changes.any { it.pressed })
                            if (mode == 1 && zoom <= 1.02f) {
                                if (swipeTotal < -120f) switchBy(1)
                                else if (swipeTotal > 120f) switchBy(-1)
                            }
                        }
                    },
                shape = RoundedCornerShape(4.dp),
                color = SHELF_WOOD_MID,
                tonalElevation = 2.dp,
            ) {
                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .background(
                            Brush.verticalGradient(
                                listOf(
                                    SHELF_WOOD_LIGHT,
                                    SHELF_WOOD_MID,
                                    SHELF_WOOD_DARK,
                                ),
                            ),
                        )
                        .graphicsLayer {
                            scaleX = zoom
                            scaleY = zoom
                            translationX = pan.x
                            translationY = pan.y
                            rotationX = if (zoom > 1.4f) 1.5f else 6f
                            cameraDistance = 14f * density.density
                            transformOrigin = androidx.compose.ui.graphics.TransformOrigin(0.5f, 0.5f)
                        },
                ) {
                    Column(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(horizontal = 4.dp, vertical = 3.dp),
                    ) {
                        // Carved crown moulding across the top of the bookcase.
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(7.dp)
                                .background(
                                    Brush.verticalGradient(
                                        listOf(
                                            SHELF_WOOD_HIGHLIGHT,
                                            SHELF_WOOD_LIGHT,
                                            SHELF_WOOD_MID,
                                            SHELF_WOOD_DARK,
                                        ),
                                    ),
                                ),
                        )
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .weight(1f)
                                .padding(vertical = 2.dp),
                            horizontalArrangement = Arrangement.spacedBy(SHELF_UNIT_SPACING),
                        ) {
                            for (unit in 0 until SHELF_UNITS) {
                                // Per-unit yaw gives the bookcase a curved 3D front elevation.
                                val unitYaw = (unit - 2) * -6f
                                Column(
                                    modifier = Modifier
                                        .weight(1f)
                                        .fillMaxHeight()
                                        .graphicsLayer {
                                            rotationY = unitYaw
                                            cameraDistance = 16f * density.density
                                            transformOrigin = androidx.compose.ui.graphics.TransformOrigin(
                                                if (unit < 2) 0f else if (unit > 2) 1f else 0.5f,
                                                0.5f,
                                            )
                                        }
                                        .background(
                                            Brush.verticalGradient(
                                                listOf(
                                                    SHELF_WOOD_DARK,
                                                    SHELF_WOOD_MID,
                                                    SHELF_WOOD_DARK,
                                                ),
                                            ),
                                        ),
                                ) {
                                    for (tier in 0 until SHELF_TIERS) {
                                        val tierIndex = unit * SHELF_TIERS + tier
                                        val baySlot = tier * SHELF_UNITS + unit
                                        val spines = tiers[tierIndex]
                                        val fillers = remember(categoryId, unit, tier, color) {
                                            generateFillerSpines(categoryId, unit, tier, color)
                                        }
                                        Column(
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .weight(1f),
                                        ) {
                                            Box(
                                                modifier = Modifier
                                                    .fillMaxWidth()
                                                    .weight(1f)
                                                    .onGloballyPositioned { coords ->
                                                        cellBounds[baySlot] = coords.boundsInRoot()
                                                    }
                                                    .then(
                                                        if (draggingBookId != null && dragTargetSlot == baySlot) {
                                                            Modifier.border(
                                                                width = 2.dp,
                                                                color = Color(0xFFF6C445),
                                                                shape = RoundedCornerShape(2.dp),
                                                            )
                                                        } else {
                                                            Modifier
                                                        },
                                                    )
                                                    .background(
                                                        Brush.verticalGradient(
                                                            listOf(
                                                                SHELF_INTERIOR_TOP,
                                                                lerp(
                                                                    SHELF_INTERIOR_TOP,
                                                                    SHELF_INTERIOR_BOTTOM,
                                                                    0.35f,
                                                                ),
                                                                SHELF_INTERIOR_BOTTOM,
                                                            ),
                                                        ),
                                                    ),
                                            ) {
                                                // Dense decorative filler spines cover the whole cell.
                                                Canvas(modifier = Modifier.fillMaxSize()) {
                                                    drawFillerSpines(fillers)
                                                }
                                                if (spines.isEmpty()) {
                                                    Box(
                                                        modifier = Modifier
                                                            .fillMaxSize()
                                                            .testTag("l2_empty_tier_${unit}_${tier}"),
                                                    )
                                                }
                                                // Real books sit in front of the filler row.
                                                Row(
                                                    modifier = Modifier
                                                        .fillMaxSize()
                                                        .padding(horizontal = 2.dp, vertical = 1.dp),
                                                    verticalAlignment = Alignment.Bottom,
                                                    horizontalArrangement = Arrangement.spacedBy(1.dp),
                                                ) {
                                                    for (placement in spines) {
                                                        ShelfSpine(
                                                            placement = placement,
                                                            categoryColor = color,
                                                            unitYaw = unitYaw * 0.45f,
                                                            highlighted = placement.book.id == highlightedBookId,
                                                            dragging = draggingBookId == placement.book.id,
                                                            onClick = {
                                                                android.util.Log.i(
                                                                    "VplibL2",
                                                                    "spine selected book=${placement.book.id} category=$categoryId",
                                                                )
                                                                onBookClick(placement.book)
                                                            },
                                                            onDragStart = {
                                                                draggingBookId = placement.book.id
                                                                dragTargetSlot = placement.slotIndex
                                                            },
                                                            onDragMove = { rootPosition ->
                                                                updateDragTarget(rootPosition)
                                                            },
                                                            onDragEnd = { commit ->
                                                                finishSpineDrag(commit, placement.book)
                                                            },
                                                        )
                                                    }
                                                }
                                            }
                                            // Light wooden shelf lip with bevel and underside
                                            // shadow that gives every tier real depth.
                                            Box(
                                                modifier = Modifier
                                                    .fillMaxWidth()
                                                    .height(SHELF_BOARD_HEIGHT)
                                                    .background(
                                                        Brush.verticalGradient(
                                                            0.0f to SHELF_WOOD_HIGHLIGHT,
                                                            0.16f to SHELF_WOOD_LIGHT,
                                                            0.52f to SHELF_WOOD_MID,
                                                            0.86f to SHELF_WOOD_DARK,
                                                            1.0f to Color(0xFF3F2411),
                                                        ),
                                                    ),
                                            )
                                        }
                                    }
                                }
                            }
                        }
                        // Stepped wooden base plinth under the bottom tier.
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(9.dp)
                                .background(
                                    Brush.verticalGradient(
                                        listOf(
                                            SHELF_WOOD_LIGHT,
                                            SHELF_WOOD_MID,
                                            SHELF_WOOD_DARK,
                                            Color(0xFF422510),
                                        ),
                                    ),
                                ),
                        )
                    }
                    // Soft vignette / depth shadow over the bookcase edges.
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .background(
                                Brush.horizontalGradient(
                                    0.0f to Color.Black.copy(alpha = 0.22f),
                                    0.10f to Color.Transparent,
                                    0.90f to Color.Transparent,
                                    1.0f to Color.Black.copy(alpha = 0.22f),
                                ),
                            ),
                    )
                }
            }
        }
        // Keep state read so recomposition tracks zoom via the hint text.
        if (gestureLogState < 0) {
            Text(text = "", modifier = Modifier.testTag("l2_unused"))
        }
    }
}

@Composable
private fun ShelfSpine(
    placement: SpinePlacement,
    categoryColor: Color,
    unitYaw: Float,
    highlighted: Boolean,
    dragging: Boolean,
    onClick: () -> Unit,
    onDragStart: () -> Unit,
    onDragMove: (Offset) -> Unit,
    onDragEnd: (Boolean) -> Unit,
) {
    val book = placement.book
    val seed = stableHash(book.title + book.id, book.id.toInt())
    val face = spineColor(categoryColor, seed)
    val edgeLight = Color.White.copy(alpha = 0.18f)
    val edgeDark = Color.Black.copy(alpha = 0.28f)
    val progressPct = book.progress.roundToInt().coerceIn(0, 100)
    val ribbonColor = when {
        book.isFinished -> Color(0xFFF6C445)
        book.hasSpineRibbon -> Color(0xFFD64C3E)
        else -> null
    }
    val rotatedTitle = isRotatedSpineTitle(book.title)
    val titleChars = book.title.take(12)
    val rotatedTitleText = book.title.trim().take(24)
    val progressChars = "$progressPct%"
    val density = LocalDensity.current
    var dragOffset by remember(book.id) { mutableStateOf(Offset.Zero) }
    var coordinates by remember { mutableStateOf<LayoutCoordinates?>(null) }
    val currentOnDragStart by rememberUpdatedState(onDragStart)
    val currentOnDragMove by rememberUpdatedState(onDragMove)
    val currentOnDragEnd by rememberUpdatedState(onDragEnd)

    Box(
        modifier = Modifier
            .width(placement.widthDp.dp)
            .fillMaxHeight(placement.heightFraction)
            .zIndex(if (dragging) 10f else 0f)
            .onGloballyPositioned { coordinates = it }
            .graphicsLayer {
                rotationY = unitYaw
                cameraDistance = 12f * density.density
                translationX = dragOffset.x
                translationY = dragOffset.y
                scaleX = if (dragging) 1.08f else 1f
                scaleY = if (dragging) 1.08f else 1f
                alpha = if (dragging) 0.88f else 1f
            }
            .clickable(onClick = onClick)
            .pointerInput(book.id) {
                detectDragGesturesAfterLongPress(
                    onDragStart = {
                        dragOffset = Offset.Zero
                        currentOnDragStart()
                    },
                    onDrag = { change, dragAmount ->
                        change.consume()
                        dragOffset += dragAmount
                        coordinates?.localToRoot(change.position)?.let(currentOnDragMove)
                    },
                    onDragEnd = {
                        dragOffset = Offset.Zero
                        currentOnDragEnd(true)
                    },
                    onDragCancel = {
                        dragOffset = Offset.Zero
                        currentOnDragEnd(false)
                    },
                )
            }
            .semantics {
                contentDescription = "${book.title} | ${book.author} | 进度 $progressPct%" +
                    if (ribbonColor != null) {
                        if (book.isFinished) " | 金书签" else " | 红书签"
                    } else {
                        ""
                    }
            }
            .testTag("l2_book_${book.id}"),
    ) {
        // Thin dark side edge gives the spine visible thickness in 3D.
        Box(
            modifier = Modifier
                .fillMaxSize()
                .padding(end = 1.5.dp)
                .background(
                    Brush.horizontalGradient(
                        colorStops = arrayOf(
                            0.0f to lerp(face, edgeLight, 0.22f),
                            0.18f to lerp(face, edgeLight, 0.10f),
                            0.45f to face,
                            0.85f to face,
                            1.0f to lerp(face, edgeDark, 0.35f),
                        ),
                    ),
                ),
        ) {
            // Decorative spine bands near top and bottom.
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(3.dp)
                    .align(Alignment.TopCenter)
                    .background(Color.White.copy(alpha = 0.22f)),
            )
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(3.dp)
                    .align(Alignment.BottomCenter)
                    .background(Color.Black.copy(alpha = 0.20f)),
            )
            if (ribbonColor != null) {
                Box(
                    modifier = Modifier
                        .width(3.dp)
                        .height(14.dp)
                        .align(Alignment.TopEnd)
                        .background(ribbonColor)
                        .testTag("l2_book_ribbon_${book.id}"),
                )
            }
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(top = 6.dp, bottom = 5.dp, start = 1.dp, end = 1.5.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                if (rotatedTitle) {
                    // English and mixed Chinese-English titles read top-to-bottom
                    // along the spine: rotate the single line 90 degrees clockwise
                    // inside the title slot.
                    BoxWithConstraints(
                        modifier = Modifier
                            .fillMaxWidth()
                            .weight(1f)
                            .clipToBounds()
                            .testTag("l2_book_title_rotated_${book.id}"),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = rotatedTitleText,
                            color = Color(0xFFF6EBDC),
                            fontSize = 8.sp,
                            lineHeight = 8.sp,
                            letterSpacing = (-0.3).sp,
                            fontWeight = FontWeight.SemiBold,
                            maxLines = 1,
                            softWrap = false,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier
                                .width(maxHeight)
                                .rotate(90f),
                        )
                    }
                } else {
                    Column(horizontalAlignment = Alignment.CenterHorizontally) {
                        for (ch in titleChars) {
                            Text(
                                text = ch.toString(),
                                color = Color(0xFFF6EBDC),
                                fontSize = 8.sp,
                                lineHeight = 7.4.sp,
                                fontWeight = FontWeight.SemiBold,
                                maxLines = 1,
                            )
                        }
                    }
                }
                if (!rotatedTitle) {
                    Spacer(Modifier.weight(1f))
                }
                Column(horizontalAlignment = Alignment.CenterHorizontally) {
                    for (ch in progressChars) {
                        Text(
                            text = ch.toString(),
                            color = Color(0xFFFFE9C4).copy(alpha = 0.85f),
                            fontSize = 6.sp,
                            lineHeight = 5.6.sp,
                            maxLines = 1,
                        )
                    }
                }
            }
        }
        if (highlighted) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(Color(0x66FFD54F))
                    .testTag("l2_book_highlight_${book.id}"),
            )
        }
        // Right-hand thickness sliver for perspective depth.
        Box(
            modifier = Modifier
                .fillMaxHeight()
                .width(1.5.dp)
                .align(Alignment.CenterEnd)
                .background(lerp(face, Color.Black, 0.55f)),
        )
    }
}
