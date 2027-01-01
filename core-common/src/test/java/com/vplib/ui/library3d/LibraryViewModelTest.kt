package com.vplib.ui.library3d

import android.content.Context
import androidx.compose.foundation.layout.Box
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.DisposableEffect
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeRight
import androidx.test.core.app.ApplicationProvider
import com.vplib.data.db.AppDatabase
import com.vplib.data.db.BookEntity
import com.vplib.data.parser.CategoryClassifier
import com.vplib.data.parser.ImportProgress
import com.vplib.data.parser.ReaderPage
import com.vplib.ui.reader.ReaderHandle
import com.vplib.ui.reader.ReaderNoteStyle
import com.vplib.ui.reader.ReaderRect
import com.vplib.ui.reader.ReaderSelectionVisual
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.msgpack.core.MessagePack
import org.msgpack.value.Value
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import uniffi.vplib.LibraryEventCallback
import uniffi.vplib.LibrarySnapshotDto
import uniffi.vplib.ReaderBookDto
import uniffi.vplib.ReaderThemeDto
import uniffi.vplib.TextSelectionDto
import uniffi.vplib.VplibRuntimeInterface

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class LibraryViewModelTest {
    @get:Rule
    val composeRule = createComposeRule()

    private lateinit var db: AppDatabase
    private val localDevice = "viewmodel-test-device"

    private class FakeRuntime : VplibRuntimeInterface {
        val openReaderCalls = ArrayList<ULong>()
        val incrementalCalls = ArrayList<List<ULong>>()

        override fun apiVersion(): String = "1.1.0"

        override fun applyIncrementalSync(bookIds: List<ULong>) {
            incrementalCalls.add(bookIds.toList())
        }

        override fun currentReaderTheme(): ReaderThemeDto = error("unused in test")

        override fun loadReaderBook(
            filePath: String,
            viewportWidth: Double,
            viewportHeight: Double,
            fontSize: Double,
            lineHeight: Double,
            codeBlockWrap: Boolean,
            showCodeLineNumbers: Boolean,
        ): ReaderBookDto = error("unused in test")

        override fun loadReaderBookCached(
            filePath: String,
            cacheDir: String,
            viewportWidth: Double,
            viewportHeight: Double,
            fontSize: Double,
            lineHeight: Double,
            codeBlockWrap: Boolean,
            showCodeLineNumbers: Boolean,
        ): ReaderBookDto = error("unused in test")

        override fun navigateToShelf(shelfId: ULong, bookId: ULong?) = Unit

        override fun openBookInReader(bookId: ULong) {
            openReaderCalls.add(bookId)
        }

        override fun registerEventCallback(callback: LibraryEventCallback): ULong = 1UL

        override fun setReaderTheme(theme: ReaderThemeDto) = Unit

        override fun testSnapshot(): LibrarySnapshotDto = error("unused in test")

        override fun unregisterEventCallback(handle: ULong) = Unit

        override fun classifyBooksBatch(
            inputs: List<uniffi.vplib.BookClassificationInputDto>,
            modelDir: String?,
        ): List<uniffi.vplib.BookClassificationResultDto> = emptyList()

        override fun applyRemoteReaderAppearance(
            remote: uniffi.vplib.ReaderAppearanceDto,
        ): uniffi.vplib.ReaderAppearanceDto = error("unused in test")

        override fun applyAppearanceSyncPayload(
            deviceId: String,
            payload: ByteArray,
        ): uniffi.vplib.ReaderAppearanceDto = error("unused in test")

        override fun attachDatabase(dbPath: String): Boolean = false

        override fun exportAppearanceSyncPayload(deviceId: String): ByteArray = ByteArray(0)

        override fun checkAppearanceContrast(
            paperHex: String,
            textHex: String,
        ): uniffi.vplib.AppearanceContrastReportDto = error("unused in test")

        override fun getReaderAppearance(): uniffi.vplib.ReaderAppearanceDto = error("unused in test")

        override fun optimizeTextContrast(paperHex: String, textHex: String): String = paperHex

        override fun paperColorPresets(): List<uniffi.vplib.PaperColorPresetDto> = emptyList()

        override fun quickAppearancePresets(): List<uniffi.vplib.QuickAppearancePresetDto> = emptyList()

        override fun registerAppearanceCallback(
            callback: uniffi.vplib.AppearanceChangedCallback,
        ): ULong = 1UL

        override fun textColorPresets(): List<uniffi.vplib.TextColorPresetDto> = emptyList()

        override fun unregisterAppearanceCallback(handle: ULong) = Unit

        override fun updateReaderAppearance(
            config: uniffi.vplib.ReaderAppearanceDto,
        ): uniffi.vplib.ReaderAppearanceDto = config
    }

    @Before
    fun setUp() {
        db = AppDatabase.buildInMemory(ApplicationProvider.getApplicationContext<Context>())
    }

    @After
    fun tearDown() {
        db.close()
    }

    private fun insertBook(
        bookId: Long,
        title: String,
        isPinned: Boolean = false,
        progress: Double = 0.0,
        status: String = ReaderBookStatus.UNREAD,
        chapterIndex: Int = 0,
        charOffset: Int = 0,
    ) {
        val entity = BookEntity(
            bookId = bookId,
            title = title,
            author = "测试作者",
            categoryId = 1,
            zone = "A",
            categoryColorHex = "#D97706",
            progress = progress,
            chapterIndex = chapterIndex,
            charOffset = charOffset,
            status = status,
            isPinned = isPinned,
            importedAt = 100L,
            updatedAt = 100L,
        )
        assertTrue(db.bookDao().insert(entity, localDevice, 100L))
    }

    @Test
    fun importProgressFormattingShowsLiveScanAndPerFileCounts() {
        val scanning = formatImportProgress(ImportProgress.Scanning(4, 2))
        assertTrue(scanning.contains("已检查 4 个文件夹"))
        assertTrue(scanning.contains("发现 2 项可导入"))

        val importing = formatImportProgress(
            ImportProgress.Importing(
                processed = 1,
                total = 5,
                currentName = "streaming-book.epub",
                imported = 1,
                skipped = 0,
                failed = 0,
            ),
        )
        assertTrue(importing.contains("2/5"))
        assertTrue(importing.contains("streaming-book.epub"))
        assertTrue(importing.contains("已导入 1"))

        val finished = formatImportProgress(
            ImportProgress.Importing(
                processed = 5,
                total = 5,
                currentName = null,
                imported = 3,
                skipped = 1,
                failed = 1,
            ),
        )
        assertTrue(finished.contains("5/5"))
        assertTrue(finished.contains("跳过 1"))
        assertTrue(finished.contains("失败 1"))
    }

    @Test
    fun exitReaderPersistsProgressStatusSyncLogPinsBookAndRequestsRibbonRefresh() = runBlocking {
        insertBook(101L, "被讨厌的勇气")
        val runtime = FakeRuntime()
        val bus = LibraryEventBus()
        val viewModel = LibraryViewModel(
            database = db,
            runtime = runtime,
            eventBus = bus,
            deviceId = localDevice,
            clock = { 5_000L },
            ioDispatcher = Dispatchers.IO,
        )

        viewModel.refreshNow()
        assertTrue(viewModel.state.value.pinnedBookIds.isEmpty())
        assertEquals(ReaderBookStatus.UNREAD, viewModel.state.value.books.single().status)

        viewModel.openBookInReader(101uL)
        assertEquals(listOf(101uL), runtime.openReaderCalls)
        assertTrue(viewModel.state.value.isReaderOpen)
        assertEquals(101uL, viewModel.state.value.readerSession?.bookId)

        viewModel.updateReaderPosition(
            chapterIndex = 3,
            charOffset = 256,
            progress = 37.5,
        )
        val session = viewModel.state.value.readerSession!!
        assertEquals(3, session.chapterIndex)
        assertEquals(256, session.charOffset)
        assertEquals(37.5, session.progress, 0.0)

        val result = viewModel.persistReaderExit(
            ReaderExitUpdate(
                bookId = 101uL,
                progress = 37.5,
                chapterIndex = 3,
                charOffset = 256,
            ),
        )
        assertNotNull(result)
        result!!
        assertEquals(101uL, result.book.id)
        assertEquals(listOf(101uL), result.syncBookIds)
        assertTrue(result.pinned)
        assertEquals(ReaderBookStatus.READING, result.book.status)
        assertEquals(SPINE_FLAG_READING_RIBBON, result.book.ribbonFlags())
        assertTrue(result.book.hasSpineRibbon)

        // Room book row + transactionally appended sync_log row.
        val saved = db.bookDao().getById(101L)!!
        assertEquals(37.5, saved.progress, 0.0)
        assertEquals(3, saved.chapterIndex)
        assertEquals(256, saved.charOffset)
        assertEquals(ReaderBookStatus.READING, saved.status)
        assertTrue(saved.isPinned)
        assertEquals(5_000L, saved.updatedAt)
        assertEquals(2L, saved.syncVersion)
        assertFalse(saved.isDeleted)

        val bookLogs = db.syncLogDao().getForEntity("book", "101")
        assertEquals(2, bookLogs.size)
        val exitLog = bookLogs.last()
        assertEquals("UPSERT", exitLog.operation)
        assertEquals(localDevice, exitLog.deviceId)
        assertEquals(5_000L, exitLog.createdAt)
        val envelope = decodeMap(exitLog.payloadMsgpack)
        assertEquals("UPSERT", envelope["operation"])
        val record = envelope.record()
        assertEquals(37.5, record["progress"] as Double, 0.0)
        assertEquals(3L, record["chapter_index"])
        assertEquals(256L, record["char_offset"])
        assertEquals(ReaderBookStatus.READING, record["status"])
        assertEquals(true, record["is_pinned"])
        assertEquals(2L, record["sync_version"])

        // Incremental 3D refresh called only for the target book.
        assertEquals(listOf(listOf(101uL)), runtime.incrementalCalls)
        val state = viewModel.state.value
        assertFalse(state.isReaderOpen)
        assertEquals(null, state.readerSession)
        assertEquals(listOf(101uL), state.lastIncrementalSyncBookIds)
        assertEquals(setOf(101uL), state.pinnedBookIds)
        assertEquals(101uL, state.lastSavedBook?.id)
        assertTrue(state.books.first { it.id == 101uL }.hasSpineRibbon)
        assertEquals(setOf(101uL), state.ribbonBookIds)
    }

    @Test
    fun finishedReaderExitWritesFinishedStatusAndGoldRibbonFlags() = runBlocking {
        insertBook(102L, "活着")
        val runtime = FakeRuntime()
        val viewModel = LibraryViewModel(
            database = db,
            runtime = runtime,
            deviceId = localDevice,
            clock = { 6_000L },
            ioDispatcher = Dispatchers.IO,
        )
        viewModel.refreshNow()
        viewModel.openBookInReader(102uL)
        viewModel.updateReaderPosition(chapterIndex = 9, charOffset = 1_000, progress = 100.0)

        val result = viewModel.persistReaderExit(
            ReaderExitUpdate(
                bookId = 102uL,
                progress = 100.0,
                chapterIndex = 9,
                charOffset = 1_000,
            ),
        )
        assertNotNull(result)
        result!!
        assertEquals(ReaderBookStatus.FINISHED, result.book.status)
        assertEquals(
            SPINE_FLAG_READING_RIBBON or SPINE_FLAG_READ_GLOW,
            result.book.ribbonFlags(),
        )
        assertTrue(result.book.isFinished)
        val saved = db.bookDao().getById(102L)!!
        assertEquals(ReaderBookStatus.FINISHED, saved.status)
        assertEquals(9, saved.chapterIndex)
        assertEquals(1_000, saved.charOffset)
        assertEquals(100.0, saved.progress, 0.0)
        assertTrue(saved.isPinned)
        val record = decodeMap(db.syncLogDao().getForEntity("book", "102").last().payloadMsgpack).record()
        assertEquals(ReaderBookStatus.FINISHED, record["status"])
        assertEquals(true, record["is_pinned"])
        assertEquals(100.0, record["progress"] as Double, 0.0)

        // Status helpers cover the full READING/FINISHED contract.
        assertEquals(ReaderBookStatus.FINISHED, resolveReadingStatus(100.0))
        assertEquals(ReaderBookStatus.FINISHED, resolveReadingStatus(99.0, finished = true))
        assertEquals(ReaderBookStatus.FINISHED, resolveReadingStatus(50.0, requestedStatus = "FINISHED"))
        assertEquals(ReaderBookStatus.READING, resolveReadingStatus(99.0))
        assertEquals(0, spineRibbonFlagsForStatus(ReaderBookStatus.UNREAD))
        assertEquals(SPINE_FLAG_READING_RIBBON, spineRibbonFlagsForStatus(ReaderBookStatus.READING))
        assertEquals(100.0, normalizeReadingProgress(150.0), 0.0)
        assertEquals(0.0, normalizeReadingProgress(-5.0), 0.0)
    }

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
    fun l2PullToL3SelectionExitUpdatesPinnedShelfAndSpineRibbonOnSameSurface() {
        insertBook(101L, "被讨厌的勇气")
        insertBook(102L, "另一本书")
        val runtime = FakeRuntime()
        val bus = LibraryEventBus()
        val viewModel = LibraryViewModel(
            database = db,
            runtime = runtime,
            eventBus = bus,
            deviceId = localDevice,
            clock = { 9_000L },
            ioDispatcher = Dispatchers.IO,
        )
        var surfaceMounts = 0
        var surfaceDisposals = 0
        val categories = CategoryClassifier
            .fromAssets(ApplicationProvider.getApplicationContext<Context>())
            .categories

        composeRule.setContent {
            MaterialTheme {
                LibraryViewModelHost(
                    viewModel = viewModel,
                    eventBus = bus,
                    categories = categories,
                    noteDao = db.noteDao(),
                    deviceId = localDevice,
                    debounceMillis = 0L,
                    surfaceContent = { modifier ->
                        DisposableEffect(Unit) {
                            surfaceMounts += 1
                            onDispose { surfaceDisposals += 1 }
                        }
                        Box(modifier.testTag("shared_3d_surface"))
                    },
                    readerVisualProvider = { sampleVisual() },
                )
            }
        }

        // L2 shelf loaded with no pinned books yet.
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("pinned_shelf_empty", useUnmergedTree = true)
                .fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("shared_3d_surface").assertIsDisplayed()
        composeRule.onNodeWithTag("pinned_shelf_count", useUnmergedTree = true).assertTextContains("0 本")
        assertEquals(1, surfaceMounts)
        assertEquals(0, surfaceDisposals)

        // L2 抽书：Rust on_book_selected opens the detail sheet, then "开始阅读".
        composeRule.runOnIdle {
            bus.asRustCallback().onBookSelected(101uL)
        }
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("book_detail_sheet")
                .fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("book_detail_start_reading")
            .performSemanticsAction(SemanticsActions.OnClick)
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("reader_session_overlay")
                .fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("reader_session_overlay").assertIsDisplayed()
        composeRule.onAllNodesWithTag("reader_exit_button").fetchSemanticsNodes().let {
            assertTrue(it.isEmpty())
        }
        composeRule.onAllNodesWithTag("reader_session_bar").fetchSemanticsNodes().let {
            assertTrue(it.isEmpty())
        }
        assertEquals(listOf(101uL), runtime.openReaderCalls)
        // Same Surface stayed mounted while L2 chrome swapped to L3 overlays.
        assertEquals(1, surfaceMounts)
        assertEquals(0, surfaceDisposals)
        composeRule.onNodeWithTag("shared_3d_surface").assertIsDisplayed()

        // L3 翻页 updates the live session position.
        composeRule.runOnIdle {
            viewModel.updateReaderPosition(
                chapterIndex = 2,
                charOffset = 88,
                progress = 55.0,
            )
        }
        assertEquals(55.0, viewModel.state.value.readerSession?.progress ?: -1.0, 0.0)
        assertEquals(2, viewModel.state.value.readerSession?.chapterIndex)
        assertEquals(88, viewModel.state.value.readerSession?.charOffset)

        // L3 划线/批注 through the UniFFI on_text_selected callback.
        composeRule.waitForIdle()
        composeRule.runOnIdle {
            bus.asRustCallback().onTextSelected(
                TextSelectionDto(
                    bookId = 101uL,
                    chapterIndex = 2u,
                    startCharOffset = 88u,
                    endCharOffset = 92u,
                    selectedText = "被讨厌的勇气",
                    paragraphText = "这是一段被讨厌的勇气选段。",
                ),
            )
        }
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("reader_action_highlight")
                .fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("reader_selection_handle_start").assertIsDisplayed()
        composeRule.onNodeWithTag("reader_selection_handle_end").assertIsDisplayed()
        composeRule.onNodeWithTag("reader_action_highlight").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            db.noteDao().getActiveForBook(101L).isNotEmpty()
        }
        val note = db.noteDao().getActiveForBook(101L).single()
        assertEquals(ReaderNoteStyle.HIGHLIGHT, note.styleType)
        assertEquals(2, note.chapterIndex)
        assertEquals(88, note.startCharOffset)
        assertEquals(92, note.endCharOffset)

        // 收起书页返回 L2：左右边缘滑动退出，persists progress/status/sync_log, calls
        // apply_incremental_sync and pins the book with a live ribbon.
        composeRule.onNodeWithTag("reader_content_page").performTouchInput {
            swipeRight(startX = 1f, endX = width * 0.6f, durationMillis = 200)
        }
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("pinned_book_101", useUnmergedTree = true)
                .fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("pinned_book_101", useUnmergedTree = true).assertIsDisplayed()
        composeRule.onNodeWithTag("pinned_ribbon_101", useUnmergedTree = true).assertIsDisplayed()
        composeRule.onNodeWithTag("pinned_ribbon_101", useUnmergedTree = true)
            .assertTextContains("红书签")
        composeRule.onNodeWithTag("pinned_shelf_count", useUnmergedTree = true).assertTextContains("1 本")
        composeRule.onAllNodesWithTag("reader_session_overlay").fetchSemanticsNodes().let {
            assertTrue(it.isEmpty())
        }
        assertEquals(1, surfaceMounts)
        assertEquals(0, surfaceDisposals)
        assertEquals(listOf(listOf(101uL)), runtime.incrementalCalls)

        val saved = db.bookDao().getById(101L)!!
        assertEquals(55.0, saved.progress, 0.0)
        assertEquals(2, saved.chapterIndex)
        assertEquals(88, saved.charOffset)
        assertEquals(ReaderBookStatus.READING, saved.status)
        assertTrue(saved.isPinned)
        assertEquals(9_000L, saved.updatedAt)
        val bookLogs = db.syncLogDao().getForEntity("book", "101")
        assertEquals(2, bookLogs.size)
        assertEquals("UPSERT", bookLogs.last().operation)
        assertEquals(9_000L, bookLogs.last().createdAt)
        val record = decodeMap(bookLogs.last().payloadMsgpack).record()
        assertEquals(55.0, record["progress"] as Double, 0.0)
        assertEquals(2L, record["chapter_index"])
        assertEquals(88L, record["char_offset"])
        assertEquals(ReaderBookStatus.READING, record["status"])
        assertEquals(true, record["is_pinned"])

        // Note survived the exit and remains anchored in Room notes.
        assertEquals(1, db.noteDao().getActiveForBook(101L).size)
        assertTrue(101uL in viewModel.state.value.pinnedBookIds)
        assertEquals(setOf(101uL), viewModel.state.value.ribbonBookIds)
    }

    @Test
    fun freshOpenSkipsLeadingBlankPagesAndLandsOnFirstReadablePage() {
        val pages = listOf(
            blankPage(chapterIndex = 0),
            blankPage(chapterIndex = 1),
            textPage(chapterIndex = 2, text = "封面", blocks = listOf(readerBlock("image"))),
            textPage(chapterIndex = 3, text = "第一章"),
        )

        assertEquals(2, findReadableReaderPageIndex(pages, 0))
    }

    @Test
    fun savedPositionOnReadablePageIsPreserved() {
        val pages = listOf(
            blankPage(chapterIndex = 0),
            textPage(chapterIndex = 1, text = "第一章"),
            textPage(chapterIndex = 2, text = "第二章"),
        )

        assertEquals(2, findReadableReaderPageIndex(pages, 2))
    }

    @Test
    fun blankSavedPageFallsBackToPreviousReadablePageWhenNoNextExists() {
        val pages = listOf(
            textPage(chapterIndex = 0, text = "最后一章正文"),
            ReaderPage(
                chapterIndex = 1,
                startCharOffset = 0,
                chapterTitle = "空页",
                text = "",
                blocks = listOf(readerBlock("divider")),
            ),
        )

        assertEquals(0, findReadableReaderPageIndex(pages, 1))
    }

    @Test
    fun updateBookShelfSlotPacksIntoOccupiedCellWithoutMovingExistingBooks() = runBlocking {
        val books = db.bookDao()
        val logs = db.syncLogDao()
        fun entity(id: Long, title: String, slot: Int) = BookEntity(
            bookId = id,
            title = title,
            author = "测试作者",
            categoryId = 1,
            zone = "A",
            categoryColorHex = "#D97706",
            progress = 42.0,
            chapterIndex = 3,
            charOffset = 1024,
            status = ReaderBookStatus.READING,
            shelfSlot = slot,
            importedAt = 100L,
            updatedAt = 100L,
        )
        assertTrue(books.insert(entity(201L, "拖拽书一", 2), localDevice, 100L))
        assertTrue(books.insert(entity(202L, "拖拽书二", 7), localDevice, 100L))
        assertEquals(2, logs.count())

        val runtime = FakeRuntime()
        val bus = LibraryEventBus()
        val viewModel = LibraryViewModel(
            database = db,
            runtime = runtime,
            eventBus = bus,
            deviceId = localDevice,
            clock = { 9_000L },
            ioDispatcher = Dispatchers.IO,
        )
        viewModel.refreshNow()
        assertEquals(2, viewModel.state.value.books.first { it.id == 201uL }.shelfSlot)

        assertTrue(viewModel.updateBookShelfSlot(201uL, 7))

        // Persistence runs on the IO dispatcher; wait for the move to land.
        var moved = books.getById(201L)!!
        var existing = books.getById(202L)!!
        repeat(100) {
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
            moved = books.getById(201L)!!
            existing = books.getById(202L)!!
            if (moved.shelfSlot == 7) return@repeat
            Thread.sleep(20)
        }
        assertEquals(7, moved.shelfSlot)
        // The existing book in the target cell stays in that cell.
        assertEquals(7, existing.shelfSlot)
        assertTrue(moved.syncVersion > 1L)
        assertEquals(1L, existing.syncVersion)
        // Non-slot user data is preserved.
        assertEquals(42.0, moved.progress, 0.0)
        assertEquals(3, moved.chapterIndex)
        assertEquals(1024, moved.charOffset)
        assertEquals("拖拽书二", existing.title)

        // Only the dragged row appended a MessagePack UPSERT with shelf_slot.
        val moveRecord = decodeMap(logs.getForEntity("book", "201").last().payloadMsgpack).record()
        assertEquals(7L, moveRecord["shelf_slot"])
        val existingRecord = decodeMap(logs.getForEntity("book", "202").last().payloadMsgpack).record()
        assertEquals(7L, existingRecord["shelf_slot"])
        assertEquals(1, logs.getForEntity("book", "202").size)

        // In-memory state exposes the target slot for both books.
        repeat(100) {
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
            val state = viewModel.state.value.books
            if (state.first { it.id == 201uL }.shelfSlot == 7) return@repeat
            Thread.sleep(20)
        }
        val state = viewModel.state.value.books
        assertEquals(7, state.first { it.id == 201uL }.shelfSlot)
        assertEquals(7, state.first { it.id == 202uL }.shelfSlot)
        assertEquals(listOf(201uL), runtime.incrementalCalls.last().toList())

        // Out-of-range slot is normalized to automatic placement (null).
        assertTrue(viewModel.updateBookShelfSlot(201uL, 999))
        repeat(100) {
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
            if (books.getById(201L)!!.shelfSlot == null) return@repeat
            Thread.sleep(20)
        }
        assertEquals(null, books.getById(201L)!!.shelfSlot)
        assertEquals(7, books.getById(202L)!!.shelfSlot)
    }

    private fun blankPage(chapterIndex: Int) = ReaderPage(
        chapterIndex = chapterIndex,
        startCharOffset = 0,
        chapterTitle = "空白",
        text = "",
        blocks = emptyList(),
    )

    private fun textPage(chapterIndex: Int, text: String, blocks: List<com.vplib.data.parser.ReaderBlock> = emptyList()) =
        ReaderPage(
            chapterIndex = chapterIndex,
            startCharOffset = 0,
            chapterTitle = "第${chapterIndex + 1}章",
            text = text,
            blocks = blocks,
        )

    private fun readerBlock(kind: String) = com.vplib.data.parser.ReaderBlock(
        kind = kind,
        spans = if (kind == "divider") emptyList() else listOf(
            com.vplib.data.parser.ReaderInlineSpan(text = "封面图"),
        ),
    )

    private fun decodeMap(bytes: ByteArray): Map<String, Any?> {
        MessagePack.newDefaultUnpacker(bytes).use { unpacker ->
            val root = toKotlin(unpacker.unpackValue())
            @Suppress("UNCHECKED_CAST")
            return root as Map<String, Any?>
        }
    }

    private fun toKotlin(value: Value): Any? = when {
        value.isNilValue() -> null
        value.isBooleanValue() -> value.asBooleanValue().getBoolean()
        value.isIntegerValue() -> value.asIntegerValue().toLong()
        value.isFloatValue() -> value.asFloatValue().toDouble()
        value.isStringValue() -> value.asStringValue().asString()
        value.isMapValue() -> value.asMapValue().map().entries.associate { (key, item) ->
            toKotlin(key) as String to toKotlin(item)
        }
        value.isArrayValue() -> value.asArrayValue().list().map { toKotlin(it) }
        else -> error("Unsupported MessagePack value: $value")
    }

    @Suppress("UNCHECKED_CAST")
    private fun Map<String, Any?>.record(): Map<String, Any?> = this["record"] as Map<String, Any?>
}
