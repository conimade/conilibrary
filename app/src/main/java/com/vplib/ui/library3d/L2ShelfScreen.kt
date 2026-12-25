package com.vplib.ui.library3d

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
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
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.vplib.data.parser.CategoryRule
import kotlin.math.abs
import kotlin.math.roundToInt

private val SHELF_WOOD_DARK = Color(0xFF7A4A24)
private val SHELF_WOOD_MID = Color(0xFFA86B38)
private val SHELF_WOOD_LIGHT = Color(0xFFD19A61)
private val SHELF_BACK_WALL = Color(0xFF4B2C15)
private const val SHELF_UNITS = 5
private const val SHELF_TIERS = 6
private const val TIER_WIDTH_BUDGET_DP = 64f
private const val MIN_ZOOM = 0.85f
private const val MAX_ZOOM = 3.2f
private val SHELF_UNIT_SPACING = 4.dp
private val SHELF_BOARD_HEIGHT = 6.dp

private data class SpinePlacement(
    val book: LibraryBook,
    val unit: Int,
    val tier: Int,
    val widthDp: Float,
    val heightFraction: Float,
)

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
    val tiers = MutableList(SHELF_UNITS * SHELF_TIERS) { mutableListOf<SpinePlacement>() }
    var unit = 0
    var tier = 0
    var usedWidth = 0f
    fun advance() {
        tier += 1
        if (tier >= SHELF_TIERS) {
            tier = 0
            unit += 1
        }
        usedWidth = 0f
    }
    for (book in books) {
        if (unit >= SHELF_UNITS) break
        val seed = stableHash(book.title + book.id, book.id.toInt())
        val widthDp = 15f + (abs(seed) % 7).toFloat()
        if (usedWidth > 0f && usedWidth + widthDp > TIER_WIDTH_BUDGET_DP) {
            advance()
        }
        if (unit >= SHELF_UNITS) break
        val heightFraction = 0.82f + ((abs(seed / 7) % 17).toFloat() / 100f)
        val placement = SpinePlacement(book, unit, tier, widthDp, heightFraction)
        tiers[unit * SHELF_TIERS + tier].add(placement)
        usedWidth += widthDp
    }
    return tiers
}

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
    val saturation = (0.38f + (abs(seed / 17) % 20) / 100f).coerceIn(0.25f, 0.65f)
    val lightness = (0.34f + (abs(seed / 23) % 22) / 100f).coerceIn(0.24f, 0.62f)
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
    importStatus: String? = null,
    isImporting: Boolean = false,
    highlightedBookId: ULong? = null,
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
    val categoryIndex = sortedCategories.indexOfFirst { it.id == categoryId }
    val tiers = remember(categoryBooks) { layoutSpines(categoryBooks) }
    val laidOutCount = remember(tiers) { tiers.sumOf { it.size } }
    val density = LocalDensity.current

    var zoom by remember(categoryId) { mutableStateOf(1f) }
    var pan by remember(categoryId) { mutableStateOf(Offset.Zero) }
    var gestureLogState by remember(categoryId) { mutableStateOf(0) }

    fun resetZoom() {
        zoom = 1f
        pan = Offset.Zero
    }

    fun switchBy(delta: Int) {
        if (sortedCategories.isEmpty()) return
        val base = if (categoryIndex >= 0) categoryIndex else 0
        val next = (base + delta).mod(sortedCategories.size)
        val target = sortedCategories[next].id
        android.util.Log.i("VplibL2", "shelf_switch adjacent shelf from=$categoryId to=$target")
        onSelectCategory(target)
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
            "L2 shelf front view category=$categoryId name=$categoryName " +
                "5x6 grid slots=30 books=${categoryBooks.size} laid_out=$laidOutCount " +
                "spine_only=true perspective3d=true spines rendered",
        )
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(SHELF_BACK_WALL)
            .testTag("l2_shelf"),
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
                                        pan = if (newZoom > 1.02f) {
                                            val limit = (newZoom - 1f) * 700f
                                            Offset(
                                                (pan.x + panDelta.x).coerceIn(-limit, limit),
                                                (pan.y + panDelta.y).coerceIn(-limit, limit),
                                            )
                                        } else {
                                            Offset.Zero
                                        }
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
                                    if (mode == 1) {
                                        val dx = change.position.x - change.previousPosition.x
                                        val dy = change.position.y - change.previousPosition.y
                                        if (zoom > 1.02f) {
                                            val limit = (zoom - 1f) * 700f
                                            pan = Offset(
                                                (pan.x + dx).coerceIn(-limit, limit),
                                                (pan.y + dy).coerceIn(-limit, limit),
                                            )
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
                                    lerp(SHELF_BACK_WALL, Color.Black, 0.25f),
                                    SHELF_BACK_WALL,
                                    lerp(SHELF_BACK_WALL, Color.Black, 0.35f),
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
                    Row(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(3.dp),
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
                                                lerp(SHELF_BACK_WALL, Color.Black, 0.18f),
                                                SHELF_BACK_WALL,
                                                lerp(SHELF_BACK_WALL, SHELF_WOOD_DARK, 0.35f),
                                            ),
                                        ),
                                    ),
                            ) {
                                for (tier in 0 until SHELF_TIERS) {
                                    val tierIndex = unit * SHELF_TIERS + tier
                                    val spines = tiers[tierIndex]
                                    Column(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .weight(1f),
                                    ) {
                                        Row(
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .weight(1f)
                                                .padding(horizontal = 2.dp),
                                            verticalAlignment = Alignment.Bottom,
                                            horizontalArrangement = Arrangement.spacedBy(1.dp),
                                        ) {
                                            if (spines.isEmpty()) {
                                                Box(
                                                    modifier = Modifier
                                                        .fillMaxSize()
                                                        .testTag("l2_empty_tier_${unit}_${tier}"),
                                                )
                                            } else {
                                                for (placement in spines) {
                                                    ShelfSpine(
                                                        placement = placement,
                                                        categoryColor = color,
                                                        unitYaw = unitYaw * 0.45f,
                                                        highlighted = placement.book.id == highlightedBookId,
                                                        onClick = { onBookClick(placement.book) },
                                                    )
                                                }
                                            }
                                        }
                                        // Wooden shelf board under each tier with 3D bevel.
                                        Box(
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .height(SHELF_BOARD_HEIGHT)
                                                .background(
                                                    Brush.verticalGradient(
                                                        listOf(
                                                            SHELF_WOOD_LIGHT,
                                                            SHELF_WOOD_MID,
                                                            SHELF_WOOD_DARK,
                                                        ),
                                                    ),
                                                ),
                                        )
                                    }
                                }
                            }
                        }
                    }
                    // Soft vignette / depth shadow over the bookcase edges.
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .background(
                                Brush.horizontalGradient(
                                    0.0f to Color.Black.copy(alpha = 0.22f),
                                    0.12f to Color.Transparent,
                                    0.88f to Color.Transparent,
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
    onClick: () -> Unit,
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
    val titleChars = book.title.take(12)
    val progressChars = "$progressPct%"
    val density = LocalDensity.current

    Box(
        modifier = Modifier
            .width(placement.widthDp.dp)
            .fillMaxHeight(placement.heightFraction)
            .graphicsLayer {
                rotationY = unitYaw
                cameraDistance = 12f * density.density
            }
            .clickable(onClick = onClick)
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
                Column(horizontalAlignment = Alignment.CenterHorizontally) {
                    for (ch in titleChars) {
                        Text(
                            text = ch.toString(),
                            color = Color(0xFFF6EBDC),
                            fontSize = 8.sp,
                            lineHeight = 9.sp,
                            fontWeight = FontWeight.SemiBold,
                            maxLines = 1,
                        )
                    }
                }
                Spacer(Modifier.weight(1f))
                Column(horizontalAlignment = Alignment.CenterHorizontally) {
                    for (ch in progressChars) {
                        Text(
                            text = ch.toString(),
                            color = Color(0xFFFFE9C4).copy(alpha = 0.85f),
                            fontSize = 6.sp,
                            lineHeight = 6.5.sp,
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
