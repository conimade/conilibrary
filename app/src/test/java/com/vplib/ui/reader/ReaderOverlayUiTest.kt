package com.vplib.ui.reader

import android.content.Context
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import androidx.test.core.app.ApplicationProvider
import com.vplib.data.db.AppDatabase
import com.vplib.data.db.BookEntity
import com.vplib.data.db.NoteEntity
import com.vplib.ui.library3d.LibraryEventBus
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import uniffi.vplib.TextSelectionDto
import kotlin.math.hypot

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class ReaderOverlayUiTest {
    @get:Rule
    val composeRule = createComposeRule()

    private lateinit var db: AppDatabase
    private val localDevice = "reader-test-device"

    @Before
    fun setUp() {
        db = AppDatabase.buildInMemory(ApplicationProvider.getApplicationContext<Context>())
        assertTrue(
            db.bookDao().insert(
                BookEntity(
                    bookId = 7L,
                    title = "阅读划线测试",
                    categoryId = 1,
                    importedAt = 0L,
                    updatedAt = 0L,
                ),
                localDevice,
                100L,
            ),
        )
    }

    @After
    fun tearDown() {
        db.close()
    }

    private fun selection(
        start: UInt = 10u,
        end: UInt = 14u,
        text: String = "长按划词",
    ) = TextSelectionDto(
        bookId = 7uL,
        chapterIndex = 2u,
        startCharOffset = start,
        endCharOffset = end,
        selectedText = text,
        paragraphText = "这是一段长按划词测试段落。",
    )

    private fun sampleVisual() = ReaderSelectionVisual(
        highlightRects = listOf(
            ReaderRect(left = 40f, top = 200f, right = 148f, bottom = 228f),
        ),
        startHandle = ReaderHandle(
            isStart = true,
            anchorX = 40f,
            anchorY = 229f,
            centerX = 40f,
            centerY = 253f,
            radius = 11f,
            tipLength = 13f,
        ),
        endHandle = ReaderHandle(
            isStart = false,
            anchorX = 148f,
            anchorY = 229f,
            centerX = 148f,
            centerY = 253f,
            radius = 11f,
            tipLength = 13f,
        ),
        menuAnchorX = 94f,
        menuAnchorY = 200f,
    )

    @Test
    fun uniFfiTextSelectedCallbackShowsToolbarHandlesAndPersistsHighlight() {
        val bus = LibraryEventBus()
        var savedNote: NoteEntity? = null

        composeRule.setContent {
            MaterialTheme {
                ReaderOverlayHost(
                    bookId = 7uL,
                    eventBus = bus,
                    noteDao = db.noteDao(),
                    deviceId = localDevice,
                    visualProvider = { sampleVisual() },
                    clock = { 1234L },
                    noteIdFactory = { "note-highlight-1" },
                    onNoteSaved = { savedNote = it },
                )
            }
        }

        // Simulate the UniFFI LibraryEventCallback.on_text_selected callback.
        composeRule.runOnIdle {
            bus.asRustCallback().onTextSelected(selection())
        }
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("reader_selection_toolbar")
                .fetchSemanticsNodes().isNotEmpty()
        }

        composeRule.onNodeWithTag("reader_selection_toolbar").assertIsDisplayed()
        composeRule.onNodeWithTag("reader_action_copy").assertIsDisplayed()
        composeRule.onNodeWithTag("reader_action_highlight").assertIsDisplayed()
        composeRule.onNodeWithTag("reader_action_wavy").assertIsDisplayed()
        composeRule.onNodeWithTag("reader_action_note").assertIsDisplayed()
        composeRule.onNodeWithTag("reader_action_lookup").assertIsDisplayed()
        composeRule.onNodeWithTag("reader_selection_canvas").assertIsDisplayed()
        composeRule.onNodeWithTag("reader_selection_handle_start").assertIsDisplayed()
        composeRule.onNodeWithTag("reader_selection_handle_end").assertIsDisplayed()

        composeRule.onNodeWithTag("reader_action_highlight").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            db.noteDao().getById("note-highlight-1") != null
        }
        val note = db.noteDao().getById("note-highlight-1")!!
        assertEquals(7L, note.bookId)
        assertEquals(2, note.chapterIndex)
        assertEquals(10, note.startCharOffset)
        assertEquals(14, note.endCharOffset)
        assertEquals(ReaderNoteStyle.HIGHLIGHT, note.styleType)
        assertEquals("长按划词", note.selectedText)
        assertEquals("", note.noteText)
        assertEquals(1234L, note.createdAt)
        assertEquals(1234L, note.updatedAt)
        assertFalse(note.isDeleted)
        assertEquals("note-highlight-1", savedNote?.noteId)
    }

    @Test
    fun wavyUnderlineAndNoteInputPersistExactChapterAndOffsets() {
        val bus = LibraryEventBus()
        val savedIds = ArrayList<String>()
        var nextId = 0

        composeRule.setContent {
            MaterialTheme {
                ReaderOverlayHost(
                    bookId = 7uL,
                    eventBus = bus,
                    noteDao = db.noteDao(),
                    deviceId = localDevice,
                    clock = { 2_000L },
                    noteIdFactory = { "note-${++nextId}" },
                    onNoteSaved = { savedIds.add(it.noteId) },
                )
            }
        }

        // Wavy underline action.
        composeRule.runOnIdle {
            bus.asRustCallback().onTextSelected(selection(text = "波浪线文字"))
        }
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("reader_action_wavy")
                .fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("reader_action_wavy").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            db.noteDao().getById("note-1") != null
        }
        val wavy = db.noteDao().getById("note-1")!!
        assertEquals(ReaderNoteStyle.WAVY_UNDERLINE, wavy.styleType)
        assertEquals(2, wavy.chapterIndex)
        assertEquals(10, wavy.startCharOffset)
        assertEquals(14, wavy.endCharOffset)
        assertEquals("波浪线文字", wavy.selectedText)
        assertEquals("", wavy.noteText)

        // Write note action with note text.
        composeRule.runOnIdle {
            bus.asRustCallback().onTextSelected(selection(text = "写想法触发"))
        }
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("reader_action_note")
                .fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("reader_action_note").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("reader_note_input")
                .fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("reader_note_selected_text").assertTextContains("写想法触发")
        composeRule.onNodeWithTag("reader_note_input").performTextInput("这里是批注内容")
        composeRule.onNodeWithTag("reader_note_confirm").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            db.noteDao().getById("note-2") != null
        }
        val note = db.noteDao().getById("note-2")!!
        assertEquals(ReaderNoteStyle.NOTE, note.styleType)
        assertEquals("这里是批注内容", note.noteText)
        assertEquals(2, note.chapterIndex)
        assertEquals(10, note.startCharOffset)
        assertEquals(14, note.endCharOffset)
        assertEquals("写想法触发", note.selectedText)
        assertEquals(listOf("note-1", "note-2"), savedIds)
        assertEquals(2, db.noteDao().getActiveForBook(7L).size)
        assertEquals(2, db.noteDao().getActiveForBook(7L).map { it.chapterIndex }.distinct().single())
    }

    @Test
    fun copyAndLookupActionsInvokeCallbacksWithoutPersistingNotes() {
        val bus = LibraryEventBus()
        var copied: TextSelectionDto? = null
        var lookedUp: String? = null
        val actions = ArrayList<ReaderSelectionAction>()

        composeRule.setContent {
            MaterialTheme {
                ReaderOverlayHost(
                    bookId = 7uL,
                    eventBus = bus,
                    noteDao = db.noteDao(),
                    deviceId = localDevice,
                    onCopy = { copied = it },
                    onLookupWord = { lookedUp = it },
                    onActionHandled = { actions.add(it) },
                )
            }
        }

        val first = selection(text = "复制文字")
        composeRule.runOnIdle { bus.asRustCallback().onTextSelected(first) }
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("reader_action_copy")
                .fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("reader_action_copy").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) { copied != null }
        assertEquals(first, copied)
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("reader_selection_toolbar")
                .fetchSemanticsNodes().isEmpty()
        }

        val second = selection(start = 20u, end = 22u, text = "查词")
        composeRule.runOnIdle { bus.asRustCallback().onTextSelected(second) }
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("reader_action_lookup")
                .fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("reader_action_lookup").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) { lookedUp != null }
        assertEquals("查词", lookedUp)
        assertEquals(
            listOf(ReaderSelectionAction.COPY, ReaderSelectionAction.LOOKUP_WORD),
            actions,
        )
        assertTrue(db.noteDao().getAllIncludingDeleted().isEmpty())
    }

    @Test
    fun waterDropHandleGeometryMatchesRustTeardropShape() {
        val tip = Offset(40f, 229f)
        val center = Offset(40f, 253f)
        val radius = 11f
        val points = waterDropOutlinePoints(
            tipX = tip.x,
            tipY = tip.y,
            centerX = center.x,
            centerY = center.y,
            radius = radius,
            segments = 32,
        )
        assertTrue(points.size >= 32)
        points.forEach { point ->
            val distance = hypot(point.x - center.x, point.y - center.y)
            assertEquals(radius, distance, 0.01f)
        }
        val path = buildWaterDropPath(tip, center, radius)
        assertNotNull(path.getBounds())
        // All bulb points sit below the tip, forming the water-drop silhouette.
        assertTrue(points.all { it.y > center.y - radius - 0.01f })
        assertTrue(points.any { it.y > center.y + radius * 0.9f })
    }
}
