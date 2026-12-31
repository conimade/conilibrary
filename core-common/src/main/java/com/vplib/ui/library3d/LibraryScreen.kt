package com.vplib.ui.library3d

import android.app.Activity
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.vplib.data.db.AppDatabase
import com.vplib.data.parser.BookImporter
import com.vplib.data.parser.CategoryClassifier
import com.vplib.data.parser.CategoryRule
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.withContext
import uniffi.vplib.LibraryEventCallback
import uniffi.vplib.TextSelectionDto
import uniffi.vplib.VplibRuntimeInterface
import java.util.Locale

/** UI projection of a library book used by the service desk and category index. */
data class LibraryBook(
    val id: ULong,
    val title: String,
    val author: String = "",
    val isbn: String = "",
    val categoryId: Int,
    val shelfId: ULong = categoryId.toULong(),
    val coverPath: String? = null,
    val isPinned: Boolean = false,
    val progress: Double = 0.0,
    val status: String = ReaderBookStatus.UNREAD,
    val chapterIndex: Int = 0,
    val charOffset: Int = 0,
    val contentHash: String = "",
    val updatedAt: Long = 0L,
    /** Persisted manual shelf bay slot (tier-major 0..29); null = automatic. */
    val shelfSlot: Int? = null,
) {
    val hasSpineRibbon: Boolean
        get() = ribbonFlags() != 0

    val isFinished: Boolean
        get() = status == ReaderBookStatus.FINISHED

    fun ribbonFlags(): Int = spineRibbonFlagsForStatus(status)
}

/** Note text indexed by the service desk search. */
data class LibraryNote(
    val bookId: ULong,
    val selectedText: String = "",
    val noteText: String = "",
)

/** Minimal navigation bridge implemented by the Rust UniFFI runtime (or a fake in tests). */
fun interface LibraryNavigator {
    fun navigateToShelf(shelfId: ULong, bookId: ULong?)
}

class VplibLibraryNavigator(
    private val runtime: VplibRuntimeInterface,
) : LibraryNavigator {
    override fun navigateToShelf(shelfId: ULong, bookId: ULong?) {
        runtime.navigateToShelf(shelfId, bookId)
    }
}

/** Opens the L3 reader through Rust open_book_in_reader(book_id). */
fun interface LibraryReaderOpener {
    fun openBookInReader(bookId: ULong)
}

class VplibLibraryReaderOpener(
    private val runtime: VplibRuntimeInterface,
) : LibraryReaderOpener {
    override fun openBookInReader(bookId: ULong) {
        runtime.openBookInReader(bookId)
    }
}

sealed interface LibraryUiEvent {
    data object LibraryChanged : LibraryUiEvent
    data class BookSelected(val bookId: ULong) : LibraryUiEvent
    data class ShelfSelected(val shelfId: ULong) : LibraryUiEvent
    data class LandmarkClicked(val landmarkId: String) : LibraryUiEvent
    data class TextSelected(val selection: TextSelectionDto) : LibraryUiEvent
    data class SyncStateChanged(val state: String, val progress: Double) : LibraryUiEvent
}

/**
 * Buffered bridge from Rust LibraryEventCallback calls to the Compose screen.
 *
 * A Channel keeps events emitted before the first collector attaches, so a
 * fast cold-start landmark click is never dropped.
 */
class LibraryEventBus {
    private val channel = Channel<LibraryUiEvent>(Channel.BUFFERED)
    val events: Flow<LibraryUiEvent> = channel.receiveAsFlow()

    fun emit(event: LibraryUiEvent) {
        channel.trySend(event)
    }

    fun landmarkClicked(landmarkId: String) {
        emit(LibraryUiEvent.LandmarkClicked(landmarkId))
    }

    fun bookSelected(bookId: ULong) {
        emit(LibraryUiEvent.BookSelected(bookId))
    }

    fun shelfSelected(shelfId: ULong) {
        emit(LibraryUiEvent.ShelfSelected(shelfId))
    }

    fun asRustCallback(): LibraryEventCallback = object : LibraryEventCallback {
        override fun onLibraryChanged() {
            emit(LibraryUiEvent.LibraryChanged)
        }

        override fun onBookSelected(bookId: ULong) {
            emit(LibraryUiEvent.BookSelected(bookId))
        }

        override fun onLandmarkClicked(landmarkId: String) {
            emit(LibraryUiEvent.LandmarkClicked(landmarkId))
        }

        override fun onTextSelected(selection: TextSelectionDto) {
            emit(LibraryUiEvent.TextSelected(selection))
        }

        override fun onSyncStateChanged(state: String, progress: Double) {
            emit(LibraryUiEvent.SyncStateChanged(state, progress))
        }
    }
}

/** Snapshot loaded from Room for the library UI layer. */
data class LibraryScreenData(
    val books: List<LibraryBook>,
    val notes: List<LibraryNote>,
    val categories: List<CategoryRule>,
)

suspend fun loadLibraryScreenData(
    database: AppDatabase,
    classifier: CategoryClassifier,
): LibraryScreenData = withContext(Dispatchers.IO) {
    val books = database.bookDao().getActiveBooks().map { entity ->
        LibraryBook(
            id = entity.bookId.toULong(),
            title = entity.title,
            author = entity.author,
            categoryId = entity.categoryId,
            coverPath = entity.coverPath,
            isPinned = entity.isPinned,
            progress = entity.progress,
            status = entity.status,
            chapterIndex = entity.chapterIndex,
            charOffset = entity.charOffset,
            contentHash = entity.contentHash,
            shelfSlot = entity.shelfSlot,
        )
    }
    val notes = database.noteDao().getAllIncludingDeleted()
        .filter { !it.isDeleted }
        .map { note ->
            LibraryNote(
                bookId = note.bookId.toULong(),
                selectedText = note.selectedText,
                noteText = note.noteText,
            )
        }
    LibraryScreenData(
        books = books,
        notes = notes,
        categories = classifier.categories,
    )
}

internal fun parseHexColor(hex: String): Color {
    val clean = hex.trim().removePrefix("#")
    val value = clean.toLongOrNull(16)
        ?: return Color(0xFF9E9E9E)
    val argb = when (clean.length) {
        6 -> 0xFF000000L or value
        8 -> value
        else -> 0xFF9E9E9E
    }
    return Color(argb.toInt())
}

/**
 * Main 3D library host screen.
 *
 * Hosts the Rust wgpu surface and overlays:
 *  - the persistent central "常用书架" (pinned books) strip,
 *  - the bottom-right "图书分类索引" entry opening the 21-category drawer,
 *  - the debounced "服务台" search dialog triggered by the Rust
 *    on_landmark_clicked("service_desk") callback.
 *
 * Selecting a search result or filtered category book closes the overlay and
 * invokes navigate_to_shelf(shelf_id, book_id) through [navigator].
 */
@Composable
fun LibraryScreen(
    modifier: Modifier = Modifier,
    books: List<LibraryBook> = emptyList(),
    notes: List<LibraryNote> = emptyList(),
    categories: List<CategoryRule> = emptyList(),
    pinnedBookIds: Set<ULong> = emptySet(),
    navigator: LibraryNavigator? = null,
    readerOpener: LibraryReaderOpener? = null,
    eventBus: LibraryEventBus? = null,
    debounceMillis: Long = DEFAULT_SEARCH_DEBOUNCE_MS,
    onBookSelectedFromScene: ((ULong) -> Unit)? = null,
    onBookPinnedChanged: ((LibraryBook, Boolean) -> Unit)? = null,
    onBookCategoryChanged: ((LibraryBook, Int) -> Unit)? = null,
    onBookShelfSlotChanged: ((LibraryBook, Int) -> Unit)? = null,
    onShelfLayoutChanged: ((LibraryShelfLayout) -> Unit)? = null,
    onOpenSyncPanel: (() -> Unit)? = null,
    onSyncStateChanged: ((String, Double) -> Unit)? = null,
    onImportUris: ((List<Uri>) -> Unit)? = null,
    onImportFolder: ((Uri) -> Unit)? = null,
    importStatus: String? = null,
    isImporting: Boolean = false,
    openedShelfCategory: Int? = null,
    onShelfCategoryChanged: ((Int?) -> Unit)? = null,
    surfaceContent: @Composable (Modifier) -> Unit = { surfaceModifier ->
        Library3DView(modifier = surfaceModifier)
    },
) {
    val context = LocalContext.current
    val storageLocations = remember(context) { StorageLocations.fromContext(context) }
    val resolvedCategories = remember(categories) {
        categories.ifEmpty {
            runCatching { CategoryClassifier.fromAssets(context).categories }
                .getOrDefault(emptyList())
        }
    }
    var showServiceDesk by remember { mutableStateOf(false) }
    var showStorageSettings by remember { mutableStateOf(false) }
    var showCategoryIndex by remember { mutableStateOf(false) }
    var showPinnedShelf by remember { mutableStateOf(false) }
    var showReadingArea by remember { mutableStateOf(false) }
    var shelfCategoryId by rememberSaveable { mutableStateOf(openedShelfCategory) }
    LaunchedEffect(openedShelfCategory) {
        shelfCategoryId = openedShelfCategory
    }
    var selectedBookId by remember { mutableStateOf<ULong?>(null) }
    var highlightedBookId by remember { mutableStateOf<ULong?>(null) }

    fun changeShelfCategory(categoryId: Int?) {
        shelfCategoryId = categoryId
        highlightedBookId = null
        onShelfCategoryChanged?.invoke(categoryId)
    }
    var categoryOverrides by remember { mutableStateOf<Map<ULong, Int>>(emptyMap()) }
    var pinnedOverrides by remember { mutableStateOf<Map<ULong, Boolean>>(emptyMap()) }
    var slotOverrides by remember { mutableStateOf<Map<ULong, Int>>(emptyMap()) }
    var shelfLayout by remember {
        mutableStateOf(LibraryShelfLayout.build(books, resolvedCategories))
    }

    val effectiveBooks = remember(
        books,
        pinnedBookIds,
        categoryOverrides,
        pinnedOverrides,
        slotOverrides,
    ) {
        books.map { book ->
            val categoryId = categoryOverrides[book.id] ?: book.categoryId
            val isPinned = pinnedOverrides[book.id] ?: (book.isPinned || book.id in pinnedBookIds)
            val shelfSlot = slotOverrides[book.id] ?: book.shelfSlot
            book.copy(
                categoryId = categoryId,
                shelfId = categoryId.toULong(),
                isPinned = isPinned,
                shelfSlot = shelfSlot,
            )
        }
    }

    LaunchedEffect(books, resolvedCategories) {
        shelfLayout = LibraryShelfLayout.build(effectiveBooks, resolvedCategories)
    }
    LaunchedEffect(shelfLayout) {
        onShelfLayoutChanged?.invoke(shelfLayout)
    }

    val pinnedBooks = remember(effectiveBooks) {
        effectiveBooks.filter { it.isPinned }
            .sortedBy { it.title.lowercase(Locale.ROOT) }
    }
    val selectedBook = remember(selectedBookId, effectiveBooks) {
        selectedBookId?.let { id -> effectiveBooks.firstOrNull { it.id == id } }
    }

    fun applyShelfSlot(book: LibraryBook, slotIndex: Int) {
        val clamped = slotIndex.coerceIn(0, LibraryShelfLayout.SHELF_SLOT_CAPACITY - 1)
        val updated = book.copy(shelfSlot = clamped)
        val nextLayout = shelfLayout.moveBookToSlot(updated, clamped)
        val nextOverrides = slotOverrides.toMutableMap()
        nextOverrides[book.id] = clamped
        // Keep a swapped occupant's local override in sync with the layout so
        // the L2 spine grid places it in its new bay immediately.
        nextLayout.shelf(updated.categoryId)?.slots?.values?.forEach { slot ->
            if (slot.book.id == book.id) return@forEach
            val persisted = books.firstOrNull { it.id == slot.book.id }?.shelfSlot
            val previous = slotOverrides[slot.book.id] ?: persisted
            if (previous != slot.slotIndex) {
                nextOverrides[slot.book.id] = slot.slotIndex
            }
        }
        slotOverrides = nextOverrides
        shelfLayout = nextLayout
        onBookShelfSlotChanged?.invoke(updated, clamped)
    }

    /** Looks up the category of a shelf selected from the L1 scene. */
    fun openShelfCategory(categoryId: Int) {
        showServiceDesk = false
        showCategoryIndex = false
        showPinnedShelf = false
        showReadingArea = false
        changeShelfCategory(categoryId)
    }

    val importLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            val uris = BookImporter.extractUris(result.data)
            if (uris.isNotEmpty()) onImportUris?.invoke(uris)
        }
    }

    fun launchImportPicker() {
        if (onImportUris == null) return
        runCatching { importLauncher.launch(BookImporter.createImportFilesIntent()) }
            .onFailure { error ->
                selectedBookId = null
                android.util.Log.w("VplibImport", "Unable to open SAF import picker: ${error.message}")
            }
    }

    val importFolderLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            result.data?.data?.let { treeUri -> onImportFolder?.invoke(treeUri) }
        }
    }

    fun launchImportFolderPicker() {
        if (onImportFolder == null) return
        runCatching { importFolderLauncher.launch(BookImporter.createImportFolderIntent()) }
            .onFailure { error ->
                selectedBookId = null
                android.util.Log.w(
                    "VplibImport",
                    "Unable to open SAF import folder picker: ${error.message}",
                )
            }
    }

    fun navigateToBook(book: LibraryBook) {
        selectedBookId = book.id
        onBookSelectedFromScene?.invoke(book.id)
        navigator?.navigateToShelf(book.shelfId, book.id)
    }

    fun applyPin(book: LibraryBook, pinned: Boolean) {
        val updated = book.copy(isPinned = pinned)
        pinnedOverrides = pinnedOverrides + (book.id to pinned)
        shelfLayout = shelfLayout.updateBook(updated)
        onBookPinnedChanged?.invoke(updated, pinned)
    }

    fun applyCategory(book: LibraryBook, newCategoryId: Int) {
        val updated = book.copy(
            categoryId = newCategoryId,
            shelfId = newCategoryId.toULong(),
        )
        categoryOverrides = categoryOverrides + (book.id to newCategoryId)
        shelfLayout = shelfLayout.moveBookCategory(updated, newCategoryId, resolvedCategories)
        onBookCategoryChanged?.invoke(updated, newCategoryId)
    }

    LaunchedEffect(eventBus) {
        eventBus?.events?.collect { event ->
            when (event) {
                is LibraryUiEvent.LandmarkClicked -> when (event.landmarkId) {
                    LANDMARK_SERVICE_DESK, LANDMARK_ENTRANCE -> {
                        showServiceDesk = true
                        showPinnedShelf = false
                        showReadingArea = false
                    }
                    LANDMARK_CATEGORY_INDEX -> showCategoryIndex = true
                    LANDMARK_PINNED_RING -> {
                        showPinnedShelf = true
                        showReadingArea = false
                    }
                    LANDMARK_READING_AREA -> {
                        showReadingArea = true
                        showPinnedShelf = false
                    }
                    else -> Unit
                }
                is LibraryUiEvent.BookSelected -> {
                    onBookSelectedFromScene?.invoke(event.bookId)
                    showServiceDesk = false
                    showCategoryIndex = false
                    showPinnedShelf = false
                    showReadingArea = false
                    changeShelfCategory(null)
                    selectedBookId = event.bookId
                }
                is LibraryUiEvent.ShelfSelected -> {
                    val categoryId = categoryIdFromSceneShelfId(event.shelfId)
                    if (categoryId != null) {
                        openShelfCategory(categoryId)
                    } else {
                        showServiceDesk = false
                        showCategoryIndex = false
                        showPinnedShelf = false
                        showReadingArea = false
                        selectedBookId = event.shelfId
                    }
                }
                is LibraryUiEvent.LibraryChanged,
                is LibraryUiEvent.TextSelected -> Unit
                is LibraryUiEvent.SyncStateChanged -> {
                    onSyncStateChanged?.invoke(event.state, event.progress)
                }
            }
        }
    }

    Box(modifier = modifier.fillMaxSize()) {
        surfaceContent(Modifier.fillMaxSize())

        if (shelfCategoryId == null) {
            PinnedShelfBar(
                pinnedBooks = pinnedBooks,
                onBookClick = ::navigateToBook,
                onOpen = { showPinnedShelf = true },
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .padding(start = 16.dp, end = 16.dp, bottom = 16.dp),
            )

            CategoryIndexEntryCard(
                bookCount = effectiveBooks.size,
                onClick = { showCategoryIndex = true },
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .padding(end = 16.dp, bottom = 86.dp),
            )

            if (onOpenSyncPanel != null) {
                SyncEntryCard(
                    onClick = onOpenSyncPanel,
                    modifier = Modifier
                        .align(Alignment.BottomStart)
                        .padding(start = 16.dp, bottom = 86.dp),
                )
            }

            NearbyDevicesBadge(
                onlineCount = 0,
                onClick = if (onOpenSyncPanel != null) {
                    { onOpenSyncPanel.invoke() }
                } else {
                    null
                },
                modifier = Modifier
                    .align(Alignment.TopStart)
                    .padding(start = 16.dp, top = 16.dp),
            )

            Column(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .padding(top = 16.dp, end = 16.dp),
                horizontalAlignment = Alignment.End,
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Surface(
                        modifier = Modifier
                            .clip(RoundedCornerShape(16.dp))
                            .clickable { showStorageSettings = true }
                            .testTag("settings_button"),
                        shape = RoundedCornerShape(16.dp),
                        tonalElevation = 4.dp,
                        shadowElevation = 4.dp,
                    ) {
                        Text(
                            text = "设置",
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold,
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 9.dp),
                        )
                    }
                    if (onImportUris != null) {
                        Spacer(Modifier.width(8.dp))
                        Surface(
                            modifier = Modifier
                                .clip(RoundedCornerShape(16.dp))
                                .clickable(enabled = !isImporting) { launchImportPicker() }
                                .testTag("import_books_button"),
                            shape = RoundedCornerShape(16.dp),
                            tonalElevation = 4.dp,
                            shadowElevation = 4.dp,
                        ) {
                            Text(
                                text = if (isImporting) "导入中…" else "导入图书",
                                style = MaterialTheme.typography.titleSmall,
                                fontWeight = FontWeight.SemiBold,
                                modifier = Modifier.padding(horizontal = 14.dp, vertical = 9.dp),
                            )
                        }
                    }
                    if (onImportFolder != null) {
                        Spacer(Modifier.width(8.dp))
                        Surface(
                            modifier = Modifier
                                .clip(RoundedCornerShape(16.dp))
                                .clickable(enabled = !isImporting) { launchImportFolderPicker() }
                                .testTag("import_folder_button"),
                            shape = RoundedCornerShape(16.dp),
                            tonalElevation = 4.dp,
                            shadowElevation = 4.dp,
                        ) {
                            Text(
                                text = if (isImporting) "导入中…" else "导入文件夹",
                                style = MaterialTheme.typography.titleSmall,
                                fontWeight = FontWeight.SemiBold,
                                modifier = Modifier.padding(horizontal = 14.dp, vertical = 9.dp),
                            )
                        }
                    }
                }
                if ((onImportUris != null || onImportFolder != null) && !importStatus.isNullOrBlank()) {
                    Text(
                        text = importStatus,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                        modifier = Modifier
                            .padding(top = 6.dp)
                            .testTag("import_status_text"),
                    )
                }
            }

            if (showStorageSettings) {
                StorageSettingsDialog(
                    locations = storageLocations,
                    onDismiss = { showStorageSettings = false },
                )
            }

            if (showServiceDesk) {
                ServiceDeskDialog(
                    books = effectiveBooks,
                    notes = notes,
                    categories = resolvedCategories,
                    debounceMillis = debounceMillis,
                    onDismiss = { showServiceDesk = false },
                    onBookSelected = { book ->
                        showServiceDesk = false
                        android.util.Log.i(
                            "VplibScene",
                            "service desk result navigate shelf=${book.shelfId} book=${book.id} title=${book.title}",
                        )
                        navigator?.navigateToShelf(book.shelfId, book.id)
                        android.util.Log.i(
                            "VplibScene",
                            "category region highlight shelf=${book.categoryId}",
                        )
                        changeShelfCategory(book.categoryId)
                        highlightedBookId = book.id
                        android.util.Log.i(
                            "VplibScene",
                            "spine highlight book=${book.id} shelf=${book.shelfId}",
                        )
                    },
                )
            }

            if (showPinnedShelf) {
                PinnedShelfSheet(
                    books = effectiveBooks,
                    onDismiss = { showPinnedShelf = false },
                    onBookSelected = { book ->
                        showPinnedShelf = false
                        navigateToBook(book)
                    },
                    onStartReading = { book ->
                        showPinnedShelf = false
                        selectedBookId = null
                        readerOpener?.openBookInReader(book.id)
                    },
                )
            }

            if (showReadingArea) {
                ReadingAreaSheet(
                    books = effectiveBooks,
                    onDismiss = { showReadingArea = false },
                    onBookSelected = { book ->
                        showReadingArea = false
                        navigateToBook(book)
                    },
                    onStartReading = { book ->
                        showReadingArea = false
                        selectedBookId = null
                        readerOpener?.openBookInReader(book.id)
                    },
                )
            }
        } else {
            Box(modifier = Modifier.fillMaxSize()) {
                L2ShelfScreen(
                    books = effectiveBooks,
                    categories = resolvedCategories,
                    categoryId = shelfCategoryId ?: 1,
                    onBack = { changeShelfCategory(null) },
                    onSelectCategory = { changeShelfCategory(it) },
                    onBookClick = { book -> selectedBookId = book.id },
                    onImportFiles = { launchImportPicker() },
                    onImportFolder = if (onImportFolder != null) {
                        { launchImportFolderPicker() }
                    } else {
                        null
                    },
                    importStatus = importStatus,
                    isImporting = isImporting,
                    highlightedBookId = highlightedBookId,
                    onBookSlotChanged = { book, slot -> applyShelfSlot(book, slot) },
                    modifier = Modifier.fillMaxSize(),
                )
                CategoryIndexEntryCard(
                    bookCount = effectiveBooks.size,
                    onClick = { showCategoryIndex = true },
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .padding(end = 16.dp, bottom = 86.dp),
                )
            }
        }

        if (showCategoryIndex) {
            CategoryIndexSheet(
                categories = resolvedCategories,
                books = effectiveBooks,
                onDismiss = { showCategoryIndex = false },
                onBookSelected = { book ->
                    showCategoryIndex = false
                    navigateToBook(book)
                },
                onCategorySelected = { categoryId ->
                    if (categoryId != null) {
                        android.util.Log.i(
                            "VplibScene",
                            "category region highlight shelf=$categoryId",
                        )
                    } else {
                        android.util.Log.i(
                            "VplibScene",
                            "category region highlight cleared",
                        )
                    }
                },
            )
        }

        if (selectedBook != null) {
            BookDetailBottomSheet(
                book = selectedBook,
                categories = resolvedCategories,
                onDismiss = { selectedBookId = null },
                onStartReading = { book ->
                    readerOpener?.openBookInReader(book.id)
                    selectedBookId = null
                },
                onTogglePinned = { pinned -> applyPin(selectedBook, pinned) },
                onChangeCategory = { categoryId -> applyCategory(selectedBook, categoryId) },
            )
        }
    }
}

/** Maps the stable scene shelf group id (100..120) back to its category id (1..21). */
fun categoryIdFromSceneShelfId(shelfId: ULong): Int? {
    val value = shelfId.toInt()
    return if (value in 100..120) value - 99 else null
}

@Composable
private fun PinnedShelfBar(
    pinnedBooks: List<LibraryBook>,
    onBookClick: (LibraryBook) -> Unit,
    onOpen: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        modifier = modifier
            .clip(RoundedCornerShape(16.dp))
            .clickable(onClick = onOpen)
            .testTag("pinned_shelf"),
        shape = RoundedCornerShape(16.dp),
        tonalElevation = 4.dp,
        shadowElevation = 4.dp,
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = "常用书架",
                style = MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.SemiBold,
            )
            Text(
                text = "${pinnedBooks.size} 本",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.testTag("pinned_shelf_count"),
            )
            if (pinnedBooks.isEmpty()) {
                Text(
                    text = "暂无置顶图书",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.testTag("pinned_shelf_empty"),
                )
            } else {
                pinnedBooks.take(2).forEach { book ->
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier
                            .clip(RoundedCornerShape(8.dp))
                            .clickable { onBookClick(book) }
                            .padding(horizontal = 4.dp, vertical = 2.dp)
                            .testTag("pinned_book_${book.id}"),
                    ) {
                        Text(
                            text = book.title,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.widthIn(max = 120.dp),
                            maxLines = 1,
                        )
                        if (book.hasSpineRibbon) {
                            Spacer(modifier = Modifier.width(4.dp))
                            Text(
                                text = if (book.isFinished) "金书签" else "红书签",
                                style = MaterialTheme.typography.labelSmall,
                                color = if (book.isFinished) {
                                    Color(0xFFF59E0B)
                                } else {
                                    Color(0xFFB91C1C)
                                },
                                maxLines = 1,
                                modifier = Modifier.testTag("pinned_ribbon_${book.id}"),
                            )
                        }
                    }
                }
                if (pinnedBooks.size > 2) {
                    Text(
                        text = "等 ${pinnedBooks.size} 本",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.testTag("pinned_shelf_overflow"),
                    )
                }
            }
        }
    }
}

@Composable
private fun CategoryIndexEntryCard(
    bookCount: Int,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        modifier = modifier
            .clip(RoundedCornerShape(16.dp))
            .clickable(onClick = onClick)
            .testTag("category_index_button"),
        shape = RoundedCornerShape(16.dp),
        tonalElevation = 4.dp,
        shadowElevation = 4.dp,
    ) {
        Column(modifier = Modifier.padding(horizontal = 14.dp, vertical = 9.dp)) {
            Text(
                text = "图书分类索引",
                style = MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.SemiBold,
            )
            Text(
                text = "21 类 · ${bookCount} 本藏书",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.testTag("category_index_card_count"),
            )
        }
    }
}

@Composable
private fun NearbyDevicesBadge(
    onlineCount: Int,
    onClick: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val clickModifier = if (onClick != null) {
        Modifier.clickable(onClick = onClick)
    } else {
        Modifier
    }
    Surface(
        modifier = modifier
            .clip(RoundedCornerShape(16.dp))
            .then(clickModifier)
            .testTag("nearby_devices_badge"),
        shape = RoundedCornerShape(16.dp),
        tonalElevation = 4.dp,
        shadowElevation = 4.dp,
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                text = "附近设备",
                style = MaterialTheme.typography.labelMedium,
                fontWeight = FontWeight.SemiBold,
            )
            Text(
                text = "$onlineCount 台在线",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun SyncEntryCard(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        modifier = modifier
            .clip(RoundedCornerShape(16.dp))
            .clickable(onClick = onClick)
            .testTag("sync_entry_button"),
        shape = RoundedCornerShape(16.dp),
        tonalElevation = 4.dp,
        shadowElevation = 4.dp,
    ) {
        Column(modifier = Modifier.padding(horizontal = 14.dp, vertical = 9.dp)) {
            Text(
                text = "设备同步",
                style = MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.SemiBold,
            )
            Text(
                text = "局域网配对 · 增量同步",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

const val LANDMARK_SERVICE_DESK: String = "service_desk"
const val LANDMARK_CATEGORY_INDEX: String = "category_index"
const val LANDMARK_PINNED_RING: String = "pinned_ring"
const val LANDMARK_READING_AREA: String = "reading_area"
const val LANDMARK_ENTRANCE: String = "entrance"
