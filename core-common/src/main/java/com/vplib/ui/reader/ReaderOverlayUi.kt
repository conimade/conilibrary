package com.vplib.ui.reader

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.vplib.data.db.NoteDao
import com.vplib.data.db.NoteEntity
import com.vplib.ui.library3d.LibraryEventBus
import com.vplib.ui.library3d.LibraryUiEvent
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.vplib.TextSelectionDto
import java.util.UUID
import kotlin.math.PI
import kotlin.math.acos
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.sin

/** Toolbar actions shown after a long-press selection. */
enum class ReaderSelectionAction(
    val label: String,
    val testTag: String,
) {
    COPY("复制", "reader_action_copy"),
    HIGHLIGHT("荧光划线", "reader_action_highlight"),
    WAVY_UNDERLINE("波浪线", "reader_action_wavy"),
    WRITE_NOTE("写想法", "reader_action_note"),
    LOOKUP_WORD("查词", "reader_action_lookup"),
}

/** Style types stored in Room notes.style_type for reader annotations. */
object ReaderNoteStyle {
    const val HIGHLIGHT: String = "HIGHLIGHT"
    const val WAVY_UNDERLINE: String = "UNDERLINE"
    const val NOTE: String = "NOTE"
}

/** Rect in page pixel coordinates (top-left origin), mirroring Rust selection geometry. */
data class ReaderRect(
    val left: Float,
    val top: Float,
    val right: Float,
    val bottom: Float,
) {
    val width: Float get() = right - left
    val height: Float get() = bottom - top
}

/** Water-drop handle geometry mirroring Rust SelectionHandle. */
data class ReaderHandle(
    val isStart: Boolean,
    val anchorX: Float,
    val anchorY: Float,
    val centerX: Float,
    val centerY: Float,
    val radius: Float,
    val tipLength: Float,
)

/** Selection overlay geometry mirrored from the Rust GlyphHitBox spatial index. */
data class ReaderSelectionVisual(
    val highlightRects: List<ReaderRect> = emptyList(),
    val startHandle: ReaderHandle? = null,
    val endHandle: ReaderHandle? = null,
    val menuAnchorX: Float? = null,
    val menuAnchorY: Float? = null,
)

/** Persists selection-anchored highlights, wavy underlines and notes into Room. */
class ReaderNoteStore(
    private val noteDao: NoteDao,
    private val deviceId: String,
    private val clock: () -> Long = { System.currentTimeMillis() },
    private val noteIdFactory: () -> String = { UUID.randomUUID().toString() },
) {
    suspend fun saveSelectionNote(
        selection: TextSelectionDto,
        styleType: String,
        noteText: String = "",
    ): NoteEntity? = withContext(Dispatchers.IO) {
        val now = clock()
        val note = NoteEntity(
            noteId = noteIdFactory(),
            bookId = selection.bookId.toLong(),
            chapterIndex = selection.chapterIndex.toInt(),
            startCharOffset = selection.startCharOffset.toInt(),
            endCharOffset = selection.endCharOffset.toInt(),
            styleType = styleType,
            selectedText = selection.selectedText,
            noteText = noteText,
            createdAt = now,
            updatedAt = now,
        )
        if (noteDao.insert(note, deviceId, now)) {
            noteDao.getById(note.noteId)
        } else {
            null
        }
    }

    suspend fun loadChapterNotes(
        bookId: ULong,
        chapterIndex: Int,
    ): List<NoteEntity> = withContext(Dispatchers.IO) {
        noteDao.getActiveForBook(bookId.toLong())
            .filter { it.chapterIndex == chapterIndex }
    }
}

private val SelectionHighlightColor = Color(0x662E7D32)
private val HandleFillColor = Color(0xFF2E7D32)

/**
 * Compose overlay for the L3 reader.
 *
 * Consumes a UniFFI TextSelectionDto (normally delivered through
 * LibraryEventBus.asRustCallback().onTextSelected) and renders the selection
 * highlight rects plus left/right water-drop handles mirrored from Rust.
 * The floating toolbar exposes copy / highlight / wavy underline / write note
 * / dictionary lookup actions; annotation actions persist the anchor tuple
 * (chapter_index, start_char_offset, end_char_offset) into Room notes.
 */
@Composable
fun ReaderOverlayUi(
    selection: TextSelectionDto?,
    visual: ReaderSelectionVisual? = null,
    noteDao: NoteDao? = null,
    deviceId: String = "local",
    modifier: Modifier = Modifier,
    onDismissSelection: () -> Unit = {},
    onCopy: ((TextSelectionDto) -> Unit)? = null,
    onLookupWord: ((String) -> Unit)? = null,
    onNoteSaved: ((NoteEntity) -> Unit)? = null,
    onActionHandled: ((ReaderSelectionAction) -> Unit)? = null,
    clock: () -> Long = { System.currentTimeMillis() },
    noteIdFactory: () -> String = { UUID.randomUUID().toString() },
) {
    if (selection == null) return

    val clipboard = LocalClipboardManager.current
    val scope = rememberCoroutineScope()
    var noteDialogVisible by remember(selection) { mutableStateOf(false) }
    var noteDraft by remember(selection) { mutableStateOf("") }
    val store = remember(noteDao, deviceId) {
        noteDao?.let { ReaderNoteStore(it, deviceId, clock, noteIdFactory) }
    }

    fun finishAction(action: ReaderSelectionAction) {
        onActionHandled?.invoke(action)
        onDismissSelection()
    }

    fun persistNote(
        styleType: String,
        noteText: String,
        action: ReaderSelectionAction,
    ) {
        val activeStore = store
        if (activeStore == null) {
            finishAction(action)
            return
        }
        scope.launch {
            val saved = activeStore.saveSelectionNote(selection, styleType, noteText)
            if (saved != null) onNoteSaved?.invoke(saved)
            onActionHandled?.invoke(action)
            onDismissSelection()
        }
    }

    fun handleAction(action: ReaderSelectionAction) {
        when (action) {
            ReaderSelectionAction.COPY -> {
                clipboard.setText(AnnotatedString(selection.selectedText))
                onCopy?.invoke(selection)
                finishAction(action)
            }
            ReaderSelectionAction.LOOKUP_WORD -> {
                onLookupWord?.invoke(selection.selectedText)
                finishAction(action)
            }
            ReaderSelectionAction.HIGHLIGHT -> persistNote(
                styleType = ReaderNoteStyle.HIGHLIGHT,
                noteText = "",
                action = action,
            )
            ReaderSelectionAction.WAVY_UNDERLINE -> persistNote(
                styleType = ReaderNoteStyle.WAVY_UNDERLINE,
                noteText = "",
                action = action,
            )
            ReaderSelectionAction.WRITE_NOTE -> {
                noteDialogVisible = true
            }
        }
    }

    val activeVisual = visual ?: ReaderSelectionVisual()
    val density = LocalDensity.current

    BoxWithConstraints(
        modifier = modifier
            .fillMaxSize()
            .testTag("reader_overlay"),
    ) {
        Canvas(
            modifier = Modifier
                .fillMaxSize()
                .testTag("reader_selection_canvas")
                .semantics { contentDescription = "text_selection_overlay" },
        ) {
            activeVisual.highlightRects.forEach { rect ->
                val width = rect.width.coerceAtLeast(1f)
                val height = rect.height.coerceAtLeast(1f)
                drawRoundRect(
                    color = SelectionHighlightColor,
                    topLeft = Offset(rect.left, rect.top),
                    size = Size(width, height),
                    cornerRadius = CornerRadius(3f, 3f),
                )
            }
        }

        activeVisual.startHandle?.let { handle ->
            SelectionHandleCanvas(
                handle = handle,
                modifier = Modifier.testTag("reader_selection_handle_start"),
            )
        }
        activeVisual.endHandle?.let { handle ->
            SelectionHandleCanvas(
                handle = handle,
                modifier = Modifier.testTag("reader_selection_handle_end"),
            )
        }

        val maxWidthPx = constraints.maxWidth.toFloat()
        val maxHeightPx = constraints.maxHeight.toFloat()
        val anchorX = activeVisual.menuAnchorX ?: (maxWidthPx * 0.5f)
        val anchorY = activeVisual.menuAnchorY ?: 120f
        val toolbarWidthPx = with(density) { 300.dp.toPx() }
        val toolbarHeightPx = with(density) { 48.dp.toPx() }
        val marginPx = with(density) { 8.dp.toPx() }
        val toolbarX = (anchorX - toolbarWidthPx * 0.5f)
            .coerceIn(marginPx, max(marginPx, maxWidthPx - toolbarWidthPx - marginPx))
        val toolbarY = (anchorY - toolbarHeightPx - with(density) { 10.dp.toPx() })
            .coerceIn(marginPx, max(marginPx, maxHeightPx - toolbarHeightPx - marginPx))

        SelectionToolbar(
            onAction = ::handleAction,
            modifier = Modifier.offset {
                IntOffset(toolbarX.roundToInt(), toolbarY.roundToInt())
            },
        )

        if (noteDialogVisible) {
            AlertDialog(
                onDismissRequest = { noteDialogVisible = false },
                title = {
                    Text(
                        text = "写想法",
                        modifier = Modifier.testTag("reader_note_title"),
                    )
                },
                text = {
                    Column {
                        Text(
                            text = selection.selectedText.take(80),
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.testTag("reader_note_selected_text"),
                        )
                        Spacer(modifier = Modifier.height(8.dp))
                        OutlinedTextField(
                            value = noteDraft,
                            onValueChange = { noteDraft = it },
                            modifier = Modifier
                                .fillMaxWidth()
                                .testTag("reader_note_input"),
                            label = { Text("批注内容") },
                            maxLines = 4,
                        )
                    }
                },
                confirmButton = {
                    TextButton(
                        onClick = {
                            val noteText = noteDraft.trim()
                            noteDialogVisible = false
                            persistNote(
                                styleType = ReaderNoteStyle.NOTE,
                                noteText = noteText,
                                action = ReaderSelectionAction.WRITE_NOTE,
                            )
                        },
                        modifier = Modifier.testTag("reader_note_confirm"),
                    ) {
                        Text("保存")
                    }
                },
                dismissButton = {
                    TextButton(
                        onClick = { noteDialogVisible = false },
                        modifier = Modifier.testTag("reader_note_cancel"),
                    ) {
                        Text("取消")
                    }
                },
            )
        }
    }
}

/**
 * Host that listens to the UniFFI LibraryEventCallback bridge
 * (LibraryEventBus) for TextSelected events and feeds ReaderOverlayUi.
 */
@Composable
fun ReaderOverlayHost(
    bookId: ULong,
    eventBus: LibraryEventBus,
    noteDao: NoteDao? = null,
    modifier: Modifier = Modifier,
    deviceId: String = "local",
    visualProvider: (TextSelectionDto) -> ReaderSelectionVisual? = { null },
    onCopy: ((TextSelectionDto) -> Unit)? = null,
    onLookupWord: ((String) -> Unit)? = null,
    onNoteSaved: ((NoteEntity) -> Unit)? = null,
    onActionHandled: ((ReaderSelectionAction) -> Unit)? = null,
    clock: () -> Long = { System.currentTimeMillis() },
    noteIdFactory: () -> String = { UUID.randomUUID().toString() },
) {
    var selection by remember { mutableStateOf<TextSelectionDto?>(null) }
    LaunchedEffect(eventBus, bookId) {
        eventBus.events.collect { event ->
            if (event is LibraryUiEvent.TextSelected && event.selection.bookId == bookId) {
                selection = event.selection
            }
        }
    }
    ReaderOverlayUi(
        selection = selection,
        visual = selection?.let(visualProvider),
        noteDao = noteDao,
        deviceId = deviceId,
        modifier = modifier,
        onDismissSelection = { selection = null },
        onCopy = onCopy,
        onLookupWord = onLookupWord,
        onNoteSaved = onNoteSaved,
        onActionHandled = onActionHandled,
        clock = clock,
        noteIdFactory = noteIdFactory,
    )
}

@Composable
private fun SelectionToolbar(
    onAction: (ReaderSelectionAction) -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        modifier = modifier.testTag("reader_selection_toolbar"),
        shape = RoundedCornerShape(12.dp),
        tonalElevation = 6.dp,
        shadowElevation = 6.dp,
        color = MaterialTheme.colorScheme.surface,
    ) {
        Row(
            modifier = Modifier,
            verticalAlignment = androidx.compose.ui.Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(0.dp),
        ) {
            ReaderSelectionAction.entries.forEach { action ->
                TextButton(
                    onClick = { onAction(action) },
                    contentPadding = PaddingValues(horizontal = 7.dp, vertical = 4.dp),
                    modifier = Modifier.testTag(action.testTag),
                ) {
                    Text(
                        text = action.label,
                        fontSize = 12.sp,
                        fontWeight = FontWeight.Medium,
                        maxLines = 1,
                    )
                }
            }
        }
    }
}

@Composable
private fun SelectionHandleCanvas(
    handle: ReaderHandle,
    modifier: Modifier = Modifier,
) {
    val padding = 6f
    val minX = min(handle.anchorX, handle.centerX - handle.radius) - padding
    val minY = min(handle.anchorY, handle.centerY - handle.radius) - padding
    val maxX = max(handle.anchorX, handle.centerX + handle.radius) + padding
    val maxY = max(handle.anchorY, handle.centerY + handle.radius) + padding
    val widthPx = (maxX - minX).coerceAtLeast(1f)
    val heightPx = (maxY - minY).coerceAtLeast(1f)
    val density = LocalDensity.current
    val widthDp = with(density) { widthPx.toDp() }
    val heightDp = with(density) { heightPx.toDp() }
    Canvas(
        modifier = modifier
            .offset { IntOffset(minX.roundToInt(), minY.roundToInt()) }
            .size(widthDp, heightDp)
            .semantics {
                contentDescription = if (handle.isStart) "selection_handle_start" else "selection_handle_end"
            },
    ) {
        val tip = Offset(handle.anchorX - minX, handle.anchorY - minY)
        val center = Offset(handle.centerX - minX, handle.centerY - minY)
        val path = buildWaterDropPath(tip, center, handle.radius)
        drawPath(path, color = HandleFillColor)
        drawPath(path, color = Color.White, style = Stroke(width = 1.2f))
    }
}

/** Points around the circular bulb of a water-drop handle, starting at the tangent. */
internal fun waterDropOutlinePoints(
    tipX: Float,
    tipY: Float,
    centerX: Float,
    centerY: Float,
    radius: Float,
    segments: Int = 24,
): List<Offset> {
    val safeRadius = radius.coerceAtLeast(0.5f)
    val safeSegments = segments.coerceAtLeast(4)
    val dx = tipX - centerX
    val dy = tipY - centerY
    val distance = hypot(dx, dy).coerceAtLeast(safeRadius + 0.01f)
    val tipAngle = atan2(dy, dx)
    val beta = acos((safeRadius / distance).coerceIn(-1f, 1f))
    val startAngle = tipAngle + beta
    val sweep = (2.0 * PI - 2.0 * beta).toFloat()
    val points = ArrayList<Offset>(safeSegments + 1)
    for (index in 0..safeSegments) {
        val angle = startAngle + sweep * index / safeSegments
        points.add(
            Offset(
                centerX + cos(angle) * safeRadius,
                centerY + sin(angle) * safeRadius,
            ),
        )
    }
    return points
}

/** Builds the closed teardrop path used to draw a water-drop drag handle. */
internal fun buildWaterDropPath(
    tip: Offset,
    center: Offset,
    radius: Float,
    segments: Int = 24,
): Path {
    val path = Path()
    path.moveTo(tip.x, tip.y)
    waterDropOutlinePoints(
        tipX = tip.x,
        tipY = tip.y,
        centerX = center.x,
        centerY = center.y,
        radius = radius,
        segments = segments,
    ).forEach { point ->
        path.lineTo(point.x, point.y)
    }
    path.close()
    return path
}
