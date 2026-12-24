package com.vplib.ui.library3d

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import androidx.room.withTransaction
import com.vplib.data.db.AppDatabase
import com.vplib.data.db.BookEntity
import com.vplib.data.db.NoteDao
import com.vplib.data.parser.CategoryRule
import com.vplib.ui.reader.ReaderOverlayHost
import com.vplib.ui.reader.ReaderSelectionVisual
import com.vplib.ui.sync.SyncBookOption
import com.vplib.ui.sync.SyncPanelController
import com.vplib.ui.sync.SyncPanelHost
import com.vplib.ui.sync.SyncTransport
import com.vplib.ui.sync.UnavailableSyncTransport
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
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
import kotlin.math.roundToInt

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
) {
    val pinnedBooks: List<LibraryBook>
        get() = books.filter { it.isPinned || it.id in pinnedBookIds }

    val ribbonBookIds: Set<ULong>
        get() = books.filter { it.hasSpineRibbon }.map { it.id }.toSet()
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
    private val runtime: VplibRuntimeInterface? = null,
    private val eventBus: LibraryEventBus? = null,
    private val deviceId: String = DEFAULT_LOCAL_DEVICE_ID,
    private val clock: () -> Long = { System.currentTimeMillis() },
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) : ViewModel() {
    private val _state = MutableStateFlow(LibraryViewModelState())
    val state: StateFlow<LibraryViewModelState> = _state.asStateFlow()
    private val exitMutex = Mutex()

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
            try {
                runtime?.applyIncrementalSync(bookIds)
            } catch (_: Throwable) {
                // Room state is already merged; keep the sync panel responsive.
            }
        }
        eventBus?.emit(LibraryUiEvent.LibraryChanged)
        refresh()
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
            current.copy(readerSession = session, isReaderOpen = true)
        }
        runtime?.openBookInReader(bookId)
        if (existing == null) {
            viewModelScope.launch { hydrateReaderSession(bookId) }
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
        try {
            runtime?.applyIncrementalSync(syncBookIds)
        } catch (_: Throwable) {
            // The Room state is already durable; keep the UI exit responsive
            // so the L2 pinned shelf still reflects the saved progress.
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
    }
}

/**
 * End-to-end host for the L2 shelf and L3 reader on the SAME wgpu surface.
 *
 * [surfaceContent] stays mounted for the entire L2 -> L3 -> L2 cycle:
 *  - L2 renders [LibraryScreen] chrome above the shared surface.
 *  - Selecting a book opens details; "开始阅读" calls
 *    [LibraryViewModel.openBookInReader] and mounts the reader overlays
 *    ([ReaderOverlayHost] plus the exit bar) above the still-mounted surface.
 *  - Pressing "返回书架" persists progress/status/sync_log, invokes
 *    apply_incremental_sync and returns to L2 with the pinned shelf and spine
 *    ribbon immediately updated.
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
    surfaceContent: @Composable (Modifier) -> Unit = { surfaceModifier ->
        Library3DView(
            modifier = surfaceModifier,
            onViewCreated = { view ->
                view.onLandmarkClicked = { landmarkId ->
                    eventBus.landmarkClicked(landmarkId)
                }
                view.onBookSelected = { shelfId ->
                    eventBus.bookSelected(shelfId.toULong())
                }
            },
        )
    },
    readerVisualProvider: (TextSelectionDto) -> ReaderSelectionVisual? = { null },
    readerContent: (@Composable (ReaderSession) -> Unit)? = null,
    onBookSelectedFromScene: ((ULong) -> Unit)? = null,
    onBookPinnedChanged: ((LibraryBook, Boolean) -> Unit)? = null,
    onBookCategoryChanged: ((LibraryBook, Int) -> Unit)? = null,
    onShelfLayoutChanged: ((LibraryShelfLayout) -> Unit)? = null,
) {
    val state by viewModel.state.collectAsState()
    LaunchedEffect(viewModel) {
        viewModel.refreshNow()
    }
    val syncScope = rememberCoroutineScope()
    val syncController = remember(viewModel, eventBus, syncTransport) {
        SyncPanelController(
            transport = syncTransport ?: UnavailableSyncTransport,
            runtime = null,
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
                readerOpener = LibraryReaderOpener { bookId ->
                    viewModel.openBookInReader(bookId)
                },
                eventBus = eventBus,
                debounceMillis = debounceMillis,
                onBookSelectedFromScene = onBookSelectedFromScene,
                onBookPinnedChanged = onBookPinnedChanged,
                onBookCategoryChanged = onBookCategoryChanged,
                onShelfLayoutChanged = onShelfLayoutChanged,
                onOpenSyncPanel = { showSyncPanel = true },
                onSyncStateChanged = syncController::onSyncStateChanged,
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
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .testTag("reader_session_overlay"),
            ) {
                readerContent?.invoke(session)
                ReaderOverlayHost(
                    bookId = session.bookId,
                    eventBus = eventBus,
                    noteDao = noteDao,
                    deviceId = deviceId,
                    visualProvider = readerVisualProvider,
                )
                Surface(
                    modifier = Modifier
                        .align(Alignment.TopStart)
                        .padding(12.dp)
                        .testTag("reader_session_bar"),
                    shape = RoundedCornerShape(12.dp),
                    tonalElevation = 6.dp,
                    shadowElevation = 6.dp,
                    color = MaterialTheme.colorScheme.surface,
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        TextButton(
                            onClick = { viewModel.exitReader() },
                            modifier = Modifier.testTag("reader_exit_button"),
                        ) {
                            Text("返回书架")
                        }
                        Text(
                            text = "${session.progress.roundToInt().coerceIn(0, 100)}% · 第${session.chapterIndex + 1}章",
                            style = MaterialTheme.typography.labelMedium,
                            modifier = Modifier
                                .padding(end = 12.dp)
                                .testTag("reader_session_progress"),
                        )
                    }
                }
            }
        }
    }
}
