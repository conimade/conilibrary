package com.vplib.ui.library3d

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import android.net.Uri
import android.util.Log
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import androidx.room.withTransaction
import com.vplib.data.db.AppDatabase
import com.vplib.data.db.BookEntity
import com.vplib.data.db.NoteDao
import com.vplib.data.parser.BookContentStore
import com.vplib.data.parser.BookDocument
import com.vplib.data.parser.BookImporter
import com.vplib.data.parser.BookTextLoader
import com.vplib.data.parser.CategoryRule
import com.vplib.data.parser.DefaultReaderLayoutSpec
import com.vplib.data.parser.ImportProgress
import com.vplib.data.parser.ImportReport
import com.vplib.data.parser.ImportedBook
import com.vplib.data.parser.ReaderLayoutSpec
import com.vplib.data.parser.ReaderPage
import com.vplib.data.parser.toReaderLayout
import com.vplib.ui.reader.ReaderContentScreen
import com.vplib.ui.reader.ReaderOverlayHost
import com.vplib.ui.reader.ReaderSelectionVisual
import com.vplib.ui.sync.SyncBookOption
import com.vplib.ui.sync.SyncPanelController
import com.vplib.ui.sync.SyncPanelHost
import com.vplib.ui.sync.SyncTransport
import com.vplib.ui.sync.UnavailableSyncTransport
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import com.vplib.ui.state.ReaderLifecycleEvent
import com.vplib.ui.state.ReaderLifecycleState
import com.vplib.ui.state.reduce
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import uniffi.vplib.TextSelectionDto
import uniffi.vplib.VplibRuntimeInterface

/** Reading lifecycle values persisted in Room books.status. */
object ReaderBookStatus {
    const val UNREAD: String = "UNREAD"
    const val READING: String = "READING"
    const val FINISHED: String = "FINISHED"
}

/** Must match vplib_renderer::SPINE_FLAG_READING_RIBBON. */
const val SPINE_FLAG_READING_RIBBON: Int = 1 shl 0

/** Must match vplib_renderer::SPINE_FLAG_READ_GLOW (golden finished glow). */
const val SPINE_FLAG_READ_GLOW: Int = 1 shl 1

/** Maps a persisted reading status to the Rust spine instance flags. */
fun spineRibbonFlagsForStatus(status: String): Int = when (status.trim().uppercase()) {
    ReaderBookStatus.FINISHED -> SPINE_FLAG_READING_RIBBON or SPINE_FLAG_READ_GLOW
    ReaderBookStatus.READING -> SPINE_FLAG_READING_RIBBON
    else -> 0
}

/** Clamps progress to the 0.0..=100.0 percentage contract. */
fun normalizeReadingProgress(progress: Double): Double {
    if (!progress.isFinite()) return 0.0
    return progress.coerceIn(0.0, 100.0)
}

/**
 * True when a page carries at least one visible text, code, table or image
 * block. Empty cover/titlepage spine items paginate to contentless pages.
 */
internal fun ReaderPage.hasReadableContent(): Boolean {
    if (blocks.isEmpty()) return text.isNotBlank()
    return blocks.any { block ->
        when (block.kind) {
            "image" -> true
            "divider" -> false
            else -> block.text.isNotBlank() || block.spans.any { it.text.isNotBlank() }
        }
    }
}

/**
 * Resolves the page to show when opening a book: keeps [preferredIndex] when
 * it has readable content, otherwise prefers the next readable page, then the
 * previous one, so blank leading pages never trap a fresh open.
 */
internal fun findReadableReaderPageIndex(pages: List<ReaderPage>, preferredIndex: Int): Int {
    if (pages.isEmpty()) return 0
    val start = preferredIndex.coerceIn(0, pages.lastIndex)
    if (pages[start].hasReadableContent()) return start
    for (index in start + 1 until pages.size) {
        if (pages[index].hasReadableContent()) return index
    }
    for (index in start - 1 downTo 0) {
        if (pages[index].hasReadableContent()) return index
    }
    return start
}

/**
 * Resolves the status written when leaving the reader. Leaving L3 always means
 * the book is at least READING; reaching 100% (or explicit finish) marks it
 * FINISHED so the spine switches to the gold ribbon/glow presentation.
 */
fun resolveReadingStatus(
    progress: Double,
    requestedStatus: String? = null,
    finished: Boolean = false,
): String {
    val normalized = normalizeReadingProgress(progress)
    if (finished || normalized >= 100.0) return ReaderBookStatus.FINISHED
    if (requestedStatus?.trim().equals(ReaderBookStatus.FINISHED, ignoreCase = true)) {
        return ReaderBookStatus.FINISHED
    }
    return ReaderBookStatus.READING
}

/** Active L3 reading session tracked by [LibraryViewModel]. */
data class ReaderSession(
    val bookId: ULong,
    val chapterIndex: Int = 0,
    val charOffset: Int = 0,
    val progress: Double = 0.0,
    val status: String = ReaderBookStatus.READING,
) {
    val isFinished: Boolean get() = status == ReaderBookStatus.FINISHED
    val ribbonFlags: Int get() = spineRibbonFlagsForStatus(status)
}

/** Progress snapshot supplied when the L3 reader collapses back to L2. */
data class ReaderExitUpdate(
    val bookId: ULong,
    val progress: Double = 0.0,
    val chapterIndex: Int = 0,
    val charOffset: Int = 0,
    val status: String? = null,
    val finished: Boolean = false,
)

/** Result of persisting an L3 exit and triggering incremental 3D refresh. */
data class ReaderExitResult(
    val book: LibraryBook,
    val syncBookIds: List<ULong>,
    val pinned: Boolean,
)

/** Observable state rendered by [LibraryViewModelHost]. */
data class LibraryViewModelState(
    val books: List<LibraryBook> = emptyList(),
    val notes: List<LibraryNote> = emptyList(),
    val pinnedBookIds: Set<ULong> = emptySet(),
    val readerSession: ReaderSession? = null,
    val isReaderOpen: Boolean = false,
    val lastIncrementalSyncBookIds: List<ULong> = emptyList(),
    val lastSavedBook: LibraryBook? = null,
    val openedShelfCategory: Int? = null,
    val isImporting: Boolean = false,
    val importStatus: String? = null,
    val readerDocument: BookDocument? = null,
    val readerPages: List<ReaderPage> = emptyList(),
    val readerPageIndex: Int = 0,
    val readerLoading: Boolean = false,
    val readerError: String? = null,
    /** Last viewport/font spec used to ask Rust `vplib-reader` for pagination. */
    val readerLayoutSpec: ReaderLayoutSpec? = null,
) {
    val pinnedBooks: List<LibraryBook>
        get() = books.filter { it.isPinned || it.id in pinnedBookIds }

    val ribbonBookIds: Set<ULong>
        get() = books.filter { it.hasSpineRibbon }.map { it.id }.toSet()
}

/** Formats a streaming scan/import heartbeat for the library status line. */
internal fun formatImportProgress(progress: ImportProgress): String = when (progress) {
    is ImportProgress.Scanning ->
        "正在扫描文件夹：已检查 ${progress.scannedDirectories} 个文件夹 · 发现 ${progress.foundCandidates} 项可导入…"
    is ImportProgress.Importing -> {
        val total = progress.total.coerceAtLeast(0)
        val processed = progress.processed.coerceIn(0, total)
        val counts = buildString {
            append("已导入 ${progress.imported}")
            if (progress.skipped > 0) append(" · 跳过 ${progress.skipped}")
            if (progress.failed > 0) append(" · 失败 ${progress.failed}")
        }
        val name = progress.currentName?.takeIf { processed < total }
        if (name != null) {
            val shown = if (name.length > 24) name.take(23) + "…" else name
            "正在导入 ${processed + 1}/$total：$shown（$counts）"
        } else {
            "正在导入 $processed/$total（$counts）"
        }
    }
}

internal fun BookEntity.toLibraryBook(): LibraryBook = LibraryBook(
    id = bookId.toULong(),
    title = title,
    author = author,
    categoryId = categoryId,
    shelfId = categoryId.toULong(),
    coverPath = coverPath,
    isPinned = isPinned,
    progress = progress,
    status = status,
    chapterIndex = chapterIndex,
    charOffset = charOffset,
    contentHash = contentHash,
    updatedAt = updatedAt,
    shelfSlot = shelfSlot,
)

/**
 * Library state holder closing the L2 <-> L3 reading loop.
 *
 * Entering the reader records the active session and calls
 * `open_book_in_reader(book_id)`. Leaving the reader:
 *  1. atomically updates progress / chapter_index / char_offset / status and
 *     pins the book into the central "常用书架" through BookDao.update, which
 *     also appends the MessagePack UPSERT row to sync_log in the same Room
 *     transaction,
 *  2. invokes `apply_incremental_sync([bookId])` so the Rust 3D shelf refreshes
 *     only that spine's red/gold bookmark ribbon,
 *  3. publishes the refreshed books and pinned ids for immediate Compose update.
 */
class LibraryViewModel(
    private val database: AppDatabase,
    val runtime: VplibRuntimeInterface? = null,
    private val eventBus: LibraryEventBus? = null,
    private val deviceId: String = DEFAULT_LOCAL_DEVICE_ID,
    private val clock: () -> Long = { System.currentTimeMillis() },
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val bookImporter: BookImporter? = null,
    private val contentStore: BookContentStore? = null,
    private val textLoader: BookTextLoader = BookTextLoader(),
    private val readerCacheDir: java.io.File? = null,
) : ViewModel() {
    private val _state = MutableStateFlow(LibraryViewModelState())
    val state: StateFlow<LibraryViewModelState> = _state.asStateFlow()
    private val exitMutex = Mutex()
    private var readerLifecycle = ReaderLifecycleState()

    /** Launches an asynchronous refresh from Room for Compose callers. */
    fun refresh() {
        viewModelScope.launch { refreshNow() }
    }

    /**
     * Called after an incremental sync completes: asks Rust to refresh only
     * the affected 3D spines, notifies UI collectors and reloads Room so the
     * shelf ribbon and highlight notes reflect the merged state.
     */
    fun applySyncResult(bookIds: List<ULong>) {
        if (bookIds.isNotEmpty()) {
            android.util.Log.i("VplibRuntime", "apply_incremental_sync book_ids=$bookIds")
            try {
                runtime?.applyIncrementalSync(bookIds)
            } catch (error: Throwable) {
                android.util.Log.w(
                    "VplibRuntime",
                    "apply_incremental_sync bridge failed: ${error.message}",
                )
            }
        }
        eventBus?.emit(LibraryUiEvent.LibraryChanged)
        refresh()
    }

    /** Forwards the L1/L2 camera navigation request to the Rust runtime. */
    fun navigateToShelf(shelfId: ULong, bookId: ULong?) {
        android.util.Log.i("VplibRuntime", "navigate_to_shelf shelf_id=$shelfId book_id=$bookId")
        try {
            runtime?.navigateToShelf(shelfId, bookId)
        } catch (error: Throwable) {
            android.util.Log.w("VplibRuntime", "navigate_to_shelf bridge failed: ${error.message}")
        }
    }

    /** Reloads active books and notes from Room into [state]. */
    suspend fun refreshNow() {
        val books = withContext(ioDispatcher) {
            database.bookDao().getActiveBooks().map { it.toLibraryBook() }
        }
        val notes = withContext(ioDispatcher) {
            database.noteDao().getAllIncludingDeleted()
                .filter { !it.isDeleted }
                .map { note ->
                    LibraryNote(
                        bookId = note.bookId.toULong(),
                        selectedText = note.selectedText,
                        noteText = note.noteText,
                    )
                }
        }
        _state.update { current ->
            current.copy(
                books = books,
                notes = notes,
                pinnedBookIds = books.filter { it.isPinned }.map { it.id }.toSet(),
            )
        }
    }

    /** Opens or closes the L2 category shelf view without touching Room. */
    fun openShelfCategory(categoryId: Int?) {
        _state.update { current -> current.copy(openedShelfCategory = categoryId) }
    }

    /**
     * Persists a manual L2 shelf drag result into `books.shelf_slot` through
     * BookDao.update, which also appends the MessagePack UPSERT sync_log row
     * in the same transaction so the new position syncs to other devices.
     * [shelfSlot] must be a tier-major bay index in 0..29; null restores
     * automatic layout. Returns the updated book (or null when not found).
     */
    fun updateBookShelfSlot(bookId: ULong, shelfSlot: Int?): Boolean {
        val normalized = shelfSlot?.takeIf { it in 0 until LibraryShelfLayout.SHELF_SLOT_CAPACITY }
        viewModelScope.launch {
            val saved = withContext(ioDispatcher) {
                val existing = database.bookDao().getById(bookId.toLong())
                    ?: return@withContext emptyList()
                if (existing.isDeleted) return@withContext emptyList()
                if (existing.shelfSlot == normalized) {
                    val activeOccupant = normalized?.let { target ->
                        database.bookDao().getActiveBooks().firstOrNull {
                            it.bookId != existing.bookId &&
                                it.categoryId == existing.categoryId &&
                                it.shelfSlot == target
                        }
                    }
                    if (activeOccupant == null) {
                        listOf(existing)
                    } else {
                        persistShelfSlotSwap(existing, normalized)
                    }
                } else {
                    persistShelfSlotSwap(existing, normalized)
                }
            }
            if (saved.isEmpty()) return@launch
            val libraryBooks = saved.map { it.toLibraryBook() }
            _state.update { current ->
                val byId = libraryBooks.associateBy { it.id }
                current.copy(books = current.books.map { byId[it.id] ?: it })
            }
            eventBus?.emit(LibraryUiEvent.LibraryChanged)
            try {
                runtime?.applyIncrementalSync(libraryBooks.map { it.id })
            } catch (error: Throwable) {
                android.util.Log.w(
                    "VplibRuntime",
                    "apply_incremental_sync bridge failed: ${error.message}",
                )
            }
        }
        return true
    }

    /**
     * Writes [existing]'s new `shelf_slot` and, when another active book of the
     * same category occupies the target bay, swaps that occupant into the
     * dragged book's previous slot (or the first free bay) in one transaction.
     * Every changed row appends its own MessagePack UPSERT sync_log entry.
     */
    private suspend fun persistShelfSlotSwap(
        existing: BookEntity,
        normalized: Int?,
    ): List<BookEntity> = database.withTransaction {
        val now = clock()
        val active = database.bookDao().getActiveBooks()
        val occupant = normalized?.let { target ->
            active.firstOrNull {
                it.bookId != existing.bookId &&
                    it.categoryId == existing.categoryId &&
                    it.shelfSlot == target
            }
        }
        val previousSlot = existing.shelfSlot
        if (occupant != null) {
            val occupied = active.asSequence()
                .filter {
                    it.bookId != existing.bookId &&
                        it.bookId != occupant.bookId &&
                        it.categoryId == existing.categoryId
                }
                .mapNotNull { it.shelfSlot }
                .toSet()
            val fallback = previousSlot?.takeIf { it != normalized && it !in occupied }
                ?: (0 until LibraryShelfLayout.SHELF_SLOT_CAPACITY)
                    .firstOrNull { it != normalized && it !in occupied }
            val movedOccupant = occupant.copy(shelfSlot = fallback)
            database.bookDao().update(movedOccupant, deviceId, now)
        }
        val updated = existing.copy(shelfSlot = normalized)
        database.bookDao().update(updated, deviceId, now)
        active.map { it.bookId }
            .plus(existing.bookId)
            .distinct()
            .mapNotNull { database.bookDao().getById(it) }
    }

    /** Imports SAF document URIs on the IO dispatcher and refreshes Room. */
    fun importBooks(uris: List<Uri>) {
        val importer = bookImporter
        if (uris.isEmpty()) return
        if (importer == null) {
            _state.update { it.copy(importStatus = "导入器未初始化") }
            return
        }
        if (_state.value.isImporting) return
        _state.update { it.copy(isImporting = true, importStatus = "正在导入…") }
        viewModelScope.launch {
            val outcome = runCatching {
                importer.importUris(uris) { progress -> publishImportProgress(progress) }
            }
            refreshNow()
            val status = outcome.fold(
                onSuccess = { report -> formatImportStatus(report) },
                onFailure = { error -> "导入失败：${error.message ?: error.javaClass.simpleName}" },
            )
            _state.update { current -> current.copy(isImporting = false, importStatus = status) }
            outcome.getOrNull()?.let { report ->
                warmImportedReaderCaches(report.imported)
            }
        }
    }

    private fun publishImportProgress(progress: ImportProgress) {
        _state.update { it.copy(importStatus = formatImportProgress(progress)) }
    }

    private fun formatImportStatus(report: ImportReport): String = buildString {
        append("已导入 ${report.imported.size} 本")
        if (report.duplicateCount > 0) append("，跳过重复 ${report.duplicateCount} 本")
        if (report.unsupportedCount > 0) append("，不支持 ${report.unsupportedCount} 个")
        if (report.failed.isNotEmpty()) append("，失败 ${report.failed.size} 个")
    }

    /**
     * Imports the selected SAF document URIs and opens the first resulting
     * book in the reader. Used by ConiReader's standalone file picker.
     */
    fun importAndOpenBooks(uris: List<Uri>) {
        val importer = bookImporter
        if (uris.isEmpty()) return
        if (importer == null) {
            _state.update { it.copy(importStatus = "导入器未初始化") }
            return
        }
        viewModelScope.launch {
            val outcome = runCatching {
                importer.importUris(uris) { progress -> publishImportProgress(progress) }
            }
            handleImportAndOpen(outcome)
        }
    }

    /**
     * Recursively imports a SAF folder tree and opens the first resulting book.
     * Used by ConiReader's standalone folder picker.
     */
    fun importFolderAndOpenBooks(treeUri: Uri) {
        val importer = bookImporter
        if (importer == null) {
            _state.update { it.copy(importStatus = "导入器未初始化") }
            return
        }
        viewModelScope.launch {
            _state.update { it.copy(importStatus = "正在扫描文件夹…") }
            val outcome = runCatching {
                importer.importTree(treeUri) { progress -> publishImportProgress(progress) }
            }
            handleImportAndOpen(outcome)
        }
    }

    private suspend fun handleImportAndOpen(outcome: Result<ImportReport>) {
        refreshNow()
        outcome.onSuccess { report ->
            val importedId = report.imported.firstOrNull()?.bookId
            val targetId = importedId ?: report.skipped.firstNotNullOfOrNull { skipped ->
                val hash = skipped.contentHash ?: return@firstNotNullOfOrNull null
                withContext(ioDispatcher) {
                    database.bookDao().getAllIncludingDeleted()
                        .firstOrNull { it.contentHash == hash && !it.isDeleted }
                        ?.bookId
                }
            }
            if (targetId != null) {
                openBookInReader(targetId.toULong())
            } else {
                val reason = report.failed.firstOrNull()?.message
                    ?: if (report.unsupportedCount > 0) "不支持的电子书格式" else "导入失败"
                _state.update { it.copy(importStatus = reason) }
            }
        }
        outcome.onFailure { error ->
            _state.update {
                it.copy(importStatus = "导入失败：${error.message ?: error.javaClass.simpleName}")
            }
        }
    }

    /**
     * Low-priority post-import parse-cache warm-up. Runs in a detached
     * coroutine on the IO dispatcher after the import transaction has already
     * committed; failures are logged and never roll back the import.
     */
    private fun warmImportedReaderCaches(imported: List<ImportedBook>) {
        val runtime = runtime ?: return
        val cacheDir = readerCacheDir ?: return
        val store = contentStore ?: return
        val targets = imported.filter { it.format == "EPUB" || it.format == "TXT" }
        if (targets.isEmpty()) return
        val spec = _state.value.readerLayoutSpec ?: DefaultReaderLayoutSpec
        viewModelScope.launch(ioDispatcher) {
            for (book in targets) {
                runCatching {
                    val file = store.locate(book.contentHash) ?: return@runCatching
                    val dto = runtime.loadReaderBookCached(
                        filePath = file.absolutePath,
                        cacheDir = cacheDir.absolutePath,
                        viewportWidth = spec.widthPx.toDouble(),
                        viewportHeight = spec.heightPx.toDouble(),
                        fontSize = spec.fontSizePx.toDouble(),
                        lineHeight = spec.lineHeight.toDouble(),
                        codeBlockWrap = spec.codeBlockWrap,
                        showCodeLineNumbers = spec.showCodeLineNumbers,
                    )
                    if (dto.error.isNotEmpty()) {
                        Log.w(TAG, "reader cache warm-up skipped for ${book.title}: ${dto.error}")
                    }
                }.onFailure { error ->
                    Log.w(TAG, "reader cache warm-up failed for ${book.title}", error)
                }
            }
        }
    }

    /** Recursively imports all supported ebooks in a SAF folder tree. */
    fun importFolder(treeUri: Uri) {
        val importer = bookImporter
        if (importer == null) {
            _state.update { it.copy(importStatus = "导入器未初始化") }
            return
        }
        if (_state.value.isImporting) return
        _state.update { it.copy(isImporting = true, importStatus = "正在扫描文件夹…") }
        viewModelScope.launch {
            val outcome = runCatching {
                importer.importTree(treeUri) { progress -> publishImportProgress(progress) }
            }
            refreshNow()
            val status = outcome.fold(
                onSuccess = { report -> formatImportStatus(report) },
                onFailure = { error -> "导入失败：${error.message ?: error.javaClass.simpleName}" },
            )
            _state.update { current -> current.copy(isImporting = false, importStatus = status) }
            outcome.getOrNull()?.let { report ->
                warmImportedReaderCaches(report.imported)
            }
        }
    }

    fun dismissImportStatus() {
        _state.update { it.copy(importStatus = null) }
    }

    /**
     * Opens L3 on the existing 3D surface host and invokes the Rust
     * open_book_in_reader bridge. If the book was not loaded yet, its saved
     * progress is hydrated asynchronously from Room.
     */
    fun openBookInReader(bookId: ULong) {
        val existing = _state.value.books.firstOrNull { it.id == bookId }
        val initialStatus = if (existing?.status == ReaderBookStatus.FINISHED) {
            ReaderBookStatus.FINISHED
        } else {
            ReaderBookStatus.READING
        }
        val session = ReaderSession(
            bookId = bookId,
            chapterIndex = existing?.chapterIndex ?: 0,
            charOffset = existing?.charOffset ?: 0,
            progress = normalizeReadingProgress(existing?.progress ?: 0.0),
            status = initialStatus,
        )
        _state.update { current ->
            current.copy(
                readerSession = session,
                isReaderOpen = true,
                readerDocument = null,
                readerPages = emptyList(),
                readerPageIndex = 0,
                readerLoading = true,
                readerError = null,
                readerLayoutSpec = current.readerLayoutSpec ?: DefaultReaderLayoutSpec,
            )
        }
        readerLifecycle = reduce(readerLifecycle, ReaderLifecycleEvent.TypographyChanged)
        android.util.Log.i("VplibRuntime", "open_book_in_reader book_id=$bookId")
        try {
            runtime?.openBookInReader(bookId)
        } catch (error: Throwable) {
            android.util.Log.w("VplibRuntime", "open_book_in_reader bridge failed: ${error.message}")
        }
        viewModelScope.launch {
            if (existing == null) hydrateReaderSession(bookId)
            loadReaderDocument(bookId, existing)
        }
    }

    /**
     * Requests a reflow from the Rust `vplib-reader` paginator using the current
     * viewport and typography preferences reported by the Compose reader.
     *
     * The anchor (chapter + char offset) is preserved by [loadReaderDocument],
     * so changing font size / window size never drifts the reading position.
     */
    fun requestReaderLayout(
        widthPx: Float,
        heightPx: Float,
        fontSizePx: Float,
        lineHeight: Float,
        codeBlockWrap: Boolean,
        showCodeLineNumbers: Boolean,
    ) {
        val session = _state.value.readerSession ?: return
        if (widthPx < 1f || heightPx < 1f || fontSizePx < 1f) return
        val spec = ReaderLayoutSpec(
            widthPx = widthPx.toInt().coerceAtLeast(1),
            heightPx = heightPx.toInt().coerceAtLeast(1),
            fontSizePx = fontSizePx,
            lineHeight = lineHeight,
            codeBlockWrap = codeBlockWrap,
            showCodeLineNumbers = showCodeLineNumbers,
        )
        val current = _state.value
        if (current.readerLayoutSpec == spec &&
            (current.readerPages.isNotEmpty() || current.readerLoading)
        ) {
            return
        }
        _state.update { state ->
            if (state.readerSession?.bookId != session.bookId) state
            else state.copy(
                readerLayoutSpec = spec,
                readerLoading = true,
                readerError = null,
            )
        }
        viewModelScope.launch {
            loadReaderDocument(session.bookId, null)
        }
    }

    private suspend fun loadReaderDocument(bookId: ULong, fallbackBook: LibraryBook?) {
        // Reducer-backed generation gate (T-FV-10, mirrors android_lifecycle.qnt).
        readerLifecycle = reduce(readerLifecycle, ReaderLifecycleEvent.TypographyChanged)
        val generation = readerLifecycle.paginationGen
        val book = fallbackBook ?: withContext(ioDispatcher) {
            database.bookDao().getById(bookId.toLong())?.takeIf { !it.isDeleted }?.toLibraryBook()
        }
        if (book == null) {
            _state.update { current ->
                if (current.readerSession?.bookId != bookId) current
                else current.copy(readerLoading = false, readerError = "找不到这本书")
            }
            return
        }
        val spec = _state.value.readerLayoutSpec
        if (spec == null) return
        val outcome = withContext(ioDispatcher) {
            runCatching {
                val store = contentStore
                    ?: throw IllegalStateException("内容存储未初始化")
                val file = store.locate(book.contentHash)
                    ?: throw IllegalStateException("找不到正文文件，请重新导入")
                val runtime = runtime
                    ?: throw IllegalStateException("Rust 排版引擎未初始化")
                val cacheDir = readerCacheDir
                val dto = if (cacheDir != null) {
                    runtime.loadReaderBookCached(
                        filePath = file.absolutePath,
                        cacheDir = cacheDir.absolutePath,
                        viewportWidth = spec.widthPx.toDouble(),
                        viewportHeight = spec.heightPx.toDouble(),
                        fontSize = spec.fontSizePx.toDouble(),
                        lineHeight = spec.lineHeight.toDouble(),
                        codeBlockWrap = spec.codeBlockWrap,
                        showCodeLineNumbers = spec.showCodeLineNumbers,
                    )
                } else {
                    runtime.loadReaderBook(
                        filePath = file.absolutePath,
                        viewportWidth = spec.widthPx.toDouble(),
                        viewportHeight = spec.heightPx.toDouble(),
                        fontSize = spec.fontSizePx.toDouble(),
                        lineHeight = spec.lineHeight.toDouble(),
                        codeBlockWrap = spec.codeBlockWrap,
                        showCodeLineNumbers = spec.showCodeLineNumbers,
                    )
                }
                val layout = dto.toReaderLayout(book.title, book.author)
                layout
            }
        }
        if (!readerLifecycle.acceptsPage(generation)) return
        if (outcome.isSuccess) {
            readerLifecycle = reduce(readerLifecycle, ReaderLifecycleEvent.PageCommitted(generation))
        }
        _state.update { current ->
            val session = current.readerSession
            if (session == null || session.bookId != bookId) return@update current
            outcome.fold(
                onSuccess = { layout ->
                    val document = layout.document
                    val pages = layout.pages
                    val preferredPageIndex = findReaderPageIndex(
                        pages = pages,
                        chapterIndex = session.chapterIndex,
                        charOffset = session.charOffset,
                    )
                    // Many EPUBs start with empty cover/titlepage spine items
                    // that paginate to contentless pages. On a fresh open (or
                    // whenever the saved anchor lands on a blank page) jump
                    // forward, then backward, to the first readable page.
                    val pageIndex = findReadableReaderPageIndex(pages, preferredPageIndex)
                    val page = pages.getOrNull(pageIndex)
                    current.copy(
                        readerDocument = document,
                        readerPages = pages,
                        readerPageIndex = pageIndex,
                        readerLoading = false,
                        readerError = null,
                        readerSession = if (page != null) {
                            session.copy(
                                chapterIndex = page.chapterIndex,
                                charOffset = page.startCharOffset,
                                progress = readerProgress(pageIndex, pages.size),
                                status = if (pageIndex == pages.lastIndex) {
                                    ReaderBookStatus.FINISHED
                                } else if (session.status == ReaderBookStatus.FINISHED) {
                                    ReaderBookStatus.FINISHED
                                } else {
                                    ReaderBookStatus.READING
                                },
                            )
                        } else {
                            session
                        },
                    )
                },
                onFailure = { error ->
                    current.copy(
                        readerLoading = false,
                        readerError = error.message ?: error.javaClass.simpleName,
                    )
                },
            )
        }
    }

    internal fun findReaderPageIndex(
        pages: List<ReaderPage>,
        chapterIndex: Int,
        charOffset: Int,
    ): Int {
        if (pages.isEmpty()) return 0
        // Rust offsets are global across the whole book, while older Android
        // builds stored chapter-local offsets. When a saved offset is smaller
        // than the chapter's Rust start offset it can only be a legacy local
        // offset; rebase it onto the chapter start without discarding data.
        val chapterStart = pages.firstOrNull { it.chapterIndex == chapterIndex }?.startCharOffset
        val normalizedOffset = if (chapterStart != null && chapterStart > 0 && charOffset < chapterStart) {
            chapterStart + charOffset
        } else {
            charOffset
        }
        val inChapter = pages.indexOfFirst {
            it.chapterIndex == chapterIndex && it.startCharOffset <= normalizedOffset
        }
        if (inChapter >= 0) {
            // Pick the last page that still starts at or before normalizedOffset.
            var candidate = inChapter
            while (candidate + 1 < pages.size &&
                pages[candidate + 1].chapterIndex == chapterIndex &&
                pages[candidate + 1].startCharOffset <= normalizedOffset
            ) {
                candidate += 1
            }
            return candidate
        }
        val chapterFirstPage = pages.indexOfFirst { it.chapterIndex == chapterIndex }
        if (chapterFirstPage >= 0) return chapterFirstPage
        return pages.indexOfFirst { it.chapterIndex >= chapterIndex }.let {
            if (it >= 0) it else 0
        }
    }

    private fun readerProgress(pageIndex: Int, pageCount: Int): Double =
        if (pageCount <= 1) 100.0 else pageIndex * 100.0 / (pageCount - 1)

    /** Turns the L3 reader page by [delta] (negative = previous, positive = next). */
    fun turnReaderPage(delta: Int) {
        if (delta == 0) return
        _state.update { current ->
            val pages = current.readerPages
            val session = current.readerSession
            if (session == null || pages.isEmpty()) return@update current
            val target = (current.readerPageIndex + delta).coerceIn(0, pages.size - 1)
            if (target == current.readerPageIndex) return@update current
            val page = pages[target]
            val progress = readerProgress(target, pages.size)
            current.copy(
                readerPageIndex = target,
                readerSession = session.copy(
                    chapterIndex = page.chapterIndex,
                    charOffset = page.startCharOffset,
                    progress = progress,
                    status = if (progress >= 100.0) {
                        ReaderBookStatus.FINISHED
                    } else {
                        ReaderBookStatus.READING
                    },
                ),
            )
        }
    }

    /** Jumps to an absolute reader page index. */
    fun goToReaderPage(pageIndex: Int) {
        _state.update { current ->
            val pages = current.readerPages
            val session = current.readerSession
            if (session == null || pages.isEmpty()) return@update current
            val target = pageIndex.coerceIn(0, pages.size - 1)
            val page = pages[target]
            val progress = readerProgress(target, pages.size)
            current.copy(
                readerPageIndex = target,
                readerSession = session.copy(
                    chapterIndex = page.chapterIndex,
                    charOffset = page.startCharOffset,
                    progress = progress,
                    status = if (progress >= 100.0) {
                        ReaderBookStatus.FINISHED
                    } else {
                        ReaderBookStatus.READING
                    },
                ),
            )
        }
    }

    private suspend fun hydrateReaderSession(bookId: ULong) {
        val entity = withContext(ioDispatcher) {
            database.bookDao().getById(bookId.toLong())
        } ?: return
        if (entity.isDeleted) return
        _state.update { current ->
            val session = current.readerSession
            if (session == null || session.bookId != bookId) return@update current
            // Never overwrite progress reported by an active reader before our
            // database read completed.
            if (session.chapterIndex != 0 || session.charOffset != 0 || session.progress != 0.0) {
                return@update current
            }
            current.copy(
                readerSession = session.copy(
                    chapterIndex = entity.chapterIndex,
                    charOffset = entity.charOffset,
                    progress = normalizeReadingProgress(entity.progress),
                    status = if (entity.status == ReaderBookStatus.FINISHED) {
                        ReaderBookStatus.FINISHED
                    } else {
                        ReaderBookStatus.READING
                    },
                ),
            )
        }
    }

    /** Updates the live L3 reading position without touching Room until exit. */
    fun updateReaderPosition(
        chapterIndex: Int? = null,
        charOffset: Int? = null,
        progress: Double? = null,
        finished: Boolean = false,
    ) {
        _state.update { current ->
            val session = current.readerSession ?: return@update current
            val nextProgress = progress?.let(::normalizeReadingProgress) ?: session.progress
            val nextStatus = when {
                finished || nextProgress >= 100.0 -> ReaderBookStatus.FINISHED
                else -> ReaderBookStatus.READING
            }
            current.copy(
                readerSession = session.copy(
                    chapterIndex = chapterIndex?.coerceAtLeast(0) ?: session.chapterIndex,
                    charOffset = charOffset?.coerceAtLeast(0) ?: session.charOffset,
                    progress = nextProgress,
                    status = nextStatus,
                ),
            )
        }
    }

    /** Convenience overload used by page-turn callbacks with an explicit book id. */
    fun updateReadingProgress(
        bookId: ULong,
        progress: Double,
        chapterIndex: Int = 0,
        charOffset: Int = 0,
        finished: Boolean = false,
    ) {
        _state.update { current ->
            val session = current.readerSession
            if (session != null && session.bookId != bookId) return@update current
            val nextProgress = normalizeReadingProgress(progress)
            val nextStatus = when {
                finished || nextProgress >= 100.0 -> ReaderBookStatus.FINISHED
                else -> ReaderBookStatus.READING
            }
            current.copy(
                readerSession = (session ?: ReaderSession(bookId = bookId)).copy(
                    chapterIndex = chapterIndex.coerceAtLeast(0),
                    charOffset = charOffset.coerceAtLeast(0),
                    progress = nextProgress,
                    status = nextStatus,
                ),
                isReaderOpen = true,
            )
        }
    }

    /**
     * Persists a reader exit inside one Room transaction (book UPSERT +
     * sync_log), then asks Rust to incrementally refresh the target spine and
     * pins the book to the central pinned shelf.
     */
    suspend fun persistReaderExit(update: ReaderExitUpdate): ReaderExitResult? = exitMutex.withLock {
        val bookId = update.bookId
        val existing = withContext(ioDispatcher) {
            database.bookDao().getById(bookId.toLong())
        } ?: return@withLock null
        if (existing.isDeleted) return@withLock null

        val now = clock()
        val progress = normalizeReadingProgress(update.progress)
        val status = resolveReadingStatus(progress, update.status, update.finished)
        val updatedEntity = existing.copy(
            progress = progress,
            chapterIndex = update.chapterIndex.coerceAtLeast(0),
            charOffset = update.charOffset.coerceAtLeast(0),
            status = status,
            isPinned = true,
        )

        val saved = withContext(ioDispatcher) {
            database.withTransaction {
                // BookDao.update writes the books row and appends the
                // MessagePack UPSERT sync_log entry atomically in-transaction.
                if (!database.bookDao().update(updatedEntity, deviceId, now)) {
                    null
                } else {
                    database.bookDao().getById(bookId.toLong())
                }
            }
        } ?: return@withLock null

        val syncBookIds = listOf(bookId)
        android.util.Log.i("VplibRuntime", "apply_incremental_sync book_ids=$syncBookIds")
        try {
            runtime?.applyIncrementalSync(syncBookIds)
        } catch (error: Throwable) {
            // The Room state is already durable; keep the UI exit responsive
            // so the L2 pinned shelf still reflects the saved progress.
            android.util.Log.w(
                "VplibRuntime",
                "apply_incremental_sync bridge failed: ${error.message}",
            )
        }
        eventBus?.emit(LibraryUiEvent.LibraryChanged)

        val libraryBook = saved.toLibraryBook()
        _state.update { current ->
            val books = if (current.books.any { it.id == libraryBook.id }) {
                current.books.map { if (it.id == libraryBook.id) libraryBook else it }
            } else {
                current.books + libraryBook
            }
            current.copy(
                books = books,
                pinnedBookIds = books.filter { it.isPinned }.map { it.id }.toSet(),
                readerSession = null,
                isReaderOpen = false,
                lastIncrementalSyncBookIds = syncBookIds,
                lastSavedBook = libraryBook,
            )
        }
        ReaderExitResult(
            book = libraryBook,
            syncBookIds = syncBookIds,
            pinned = libraryBook.isPinned,
        )
    }

    /**
     * Collects the latest L3 state and persists the exit asynchronously.
     * Any explicitly supplied arguments override the in-memory session.
     */
    fun exitReader(
        bookId: ULong? = null,
        progress: Double? = null,
        chapterIndex: Int? = null,
        charOffset: Int? = null,
        status: String? = null,
        finished: Boolean = false,
        onResult: ((ReaderExitResult?) -> Unit)? = null,
    ) {
        val session = _state.value.readerSession
        val targetBookId = bookId ?: session?.bookId
        if (targetBookId == null) {
            onResult?.invoke(null)
            return
        }
        val update = ReaderExitUpdate(
            bookId = targetBookId,
            progress = progress ?: session?.progress ?: 0.0,
            chapterIndex = chapterIndex ?: session?.chapterIndex ?: 0,
            charOffset = charOffset ?: session?.charOffset ?: 0,
            status = status ?: session?.status,
            finished = finished || session?.isFinished == true,
        )
        viewModelScope.launch {
            val result = persistReaderExit(update)
            onResult?.invoke(result)
        }
    }

    companion object {
        const val DEFAULT_LOCAL_DEVICE_ID: String = "local"
        private const val TAG: String = "ConiLibrary"
    }
}

/**
 * End-to-end host for the L2 shelf and L3 reader on the SAME wgpu surface.
 *
 * [surfaceContent] stays mounted for the entire L2 -> L3 -> L2 cycle:
 *  - L2 renders [LibraryScreen] chrome above the shared surface.
 *  - Selecting a book opens details; "开始阅读" calls
 *    [LibraryViewModel.openBookInReader] and mounts the reader overlays
 *    ([ReaderOverlayHost]) above the still-mounted surface.
 *  - Edge swipes / system back while reading persist progress/status/sync_log,
 *    invoke apply_incremental_sync and return to L2 with the pinned shelf and
 *    spine ribbon immediately updated; a second back on L2 leaves to desktop.
 */
@Composable
fun LibraryViewModelHost(
    viewModel: LibraryViewModel,
    eventBus: LibraryEventBus,
    categories: List<CategoryRule> = emptyList(),
    modifier: Modifier = Modifier,
    noteDao: NoteDao? = null,
    deviceId: String = LibraryViewModel.DEFAULT_LOCAL_DEVICE_ID,
    debounceMillis: Long = DEFAULT_SEARCH_DEBOUNCE_MS,
    syncTransport: SyncTransport? = null,
    runtime: VplibRuntimeInterface? = null,
    surfaceContent: @Composable (Modifier) -> Unit = { surfaceModifier ->
        Library3DView(
            modifier = surfaceModifier,
            onViewCreated = { view ->
                view.onLandmarkClicked = { landmarkId ->
                    eventBus.landmarkClicked(landmarkId)
                }
                view.onBookSelected = { bookId ->
                    val id = bookId.toULong()
                    if (categoryIdFromSceneShelfId(id) != null) {
                        // Defensive legacy path: older native builds encoded shelf
                        // hits in onNativeBookSelected; still route to ShelfSelected.
                        eventBus.shelfSelected(id)
                    } else {
                        eventBus.bookSelected(id)
                    }
                }
                view.onShelfSelected = { shelfId ->
                    eventBus.shelfSelected(shelfId.toULong())
                }
            },
        )
    },
    readerVisualProvider: (TextSelectionDto) -> ReaderSelectionVisual? = { null },
    readerContent: (@Composable (ReaderSession) -> Unit)? = null,
    onBookSelectedFromScene: ((ULong) -> Unit)? = null,
    onBookPinnedChanged: ((LibraryBook, Boolean) -> Unit)? = null,
    onBookCategoryChanged: ((LibraryBook, Int) -> Unit)? = null,
    onBookShelfSlotChanged: ((LibraryBook, Int) -> Unit)? = null,
    onShelfLayoutChanged: ((LibraryShelfLayout) -> Unit)? = null,
    /** Optional external reader launcher (Android ConiReader); returns true when it handled the tap. */
    readerLauncher: ((ULong) -> Boolean)? = null,
) {
    val state by viewModel.state.collectAsState()
    LaunchedEffect(viewModel) {
        viewModel.refreshNow()
    }
    val syncScope = rememberCoroutineScope()
    val syncController = remember(viewModel, eventBus, syncTransport) {
        SyncPanelController(
            transport = syncTransport ?: UnavailableSyncTransport,
            runtime = runtime,
            scope = syncScope,
            onSyncApplied = { bookIds -> viewModel.applySyncResult(bookIds) },
        )
    }
    var showSyncPanel by remember { mutableStateOf(false) }
    LaunchedEffect(state.books) {
        syncController.updateAvailableBooks(
            state.books.map { book -> SyncBookOption(book.id, book.title) },
        )
    }

    val session = state.readerSession
    Box(modifier = modifier.fillMaxSize()) {
        surfaceContent(Modifier.fillMaxSize())

        if (session == null) {
            LibraryScreen(
                modifier = Modifier.fillMaxSize(),
                books = state.books,
                notes = state.notes,
                categories = categories,
                pinnedBookIds = state.pinnedBookIds,
                navigator = LibraryNavigator { shelfId, bookId ->
                    viewModel.navigateToShelf(shelfId, bookId)
                },
                readerOpener = LibraryReaderOpener { bookId ->
                    val handled = readerLauncher?.invoke(bookId) == true
                    if (!handled) viewModel.openBookInReader(bookId)
                },
                eventBus = eventBus,
                debounceMillis = debounceMillis,
                onBookSelectedFromScene = onBookSelectedFromScene,
                onBookPinnedChanged = onBookPinnedChanged,
                onBookCategoryChanged = onBookCategoryChanged,
                onBookShelfSlotChanged = onBookShelfSlotChanged ?: { book, slot ->
                    viewModel.updateBookShelfSlot(book.id, slot)
                    Unit
                },
                onShelfLayoutChanged = onShelfLayoutChanged,
                onOpenSyncPanel = { showSyncPanel = true },
                onSyncStateChanged = syncController::onSyncStateChanged,
                onImportUris = { uris -> viewModel.importBooks(uris) },
                onImportFolder = { treeUri -> viewModel.importFolder(treeUri) },
                importStatus = state.importStatus,
                isImporting = state.isImporting,
                openedShelfCategory = state.openedShelfCategory,
                onShelfCategoryChanged = { categoryId -> viewModel.openShelfCategory(categoryId) },
                surfaceContent = { _ -> },
            )
            if (showSyncPanel) {
                SyncPanelHost(
                    controller = syncController,
                    onDismiss = { showSyncPanel = false },
                    modifier = Modifier.fillMaxSize(),
                )
            }
        } else {
            // System back / either-edge back gesture (go back once) returns to the
            // bookshelf; a second consecutive back on L2 then leaves to desktop.
            BackHandler { viewModel.exitReader() }
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .testTag("reader_session_overlay"),
            ) {
                if (readerContent != null) {
                    readerContent.invoke(session)
                } else {
                    ReaderContentScreen(
                        bookTitle = state.readerDocument?.title
                            ?: state.books.firstOrNull { it.id == session.bookId }?.title
                            ?: "",
                        pages = state.readerPages,
                        pageIndex = state.readerPageIndex,
                        loading = state.readerLoading,
                        error = state.readerError,
                        onPageChange = { delta -> viewModel.turnReaderPage(delta) },
                        modifier = Modifier.fillMaxSize(),
                        bookId = session.bookId,
                        onTextSelected = { selection ->
                            eventBus.emit(LibraryUiEvent.TextSelected(selection))
                        },
                        onExitReader = { viewModel.exitReader() },
                        onLayoutRequest = {
                                widthPx,
                                heightPx,
                                fontSizePx,
                                lineHeight,
                                codeBlockWrap,
                                showCodeLineNumbers,
                            ->
                            viewModel.requestReaderLayout(
                                widthPx = widthPx,
                                heightPx = heightPx,
                                fontSizePx = fontSizePx,
                                lineHeight = lineHeight,
                                codeBlockWrap = codeBlockWrap,
                                showCodeLineNumbers = showCodeLineNumbers,
                            )
                        },
                        runtime = runtime,
                    )
                }
                ReaderOverlayHost(
                    bookId = session.bookId,
                    eventBus = eventBus,
                    noteDao = noteDao,
                    deviceId = deviceId,
                    visualProvider = readerVisualProvider,
                )
            }
        }
    }
}
