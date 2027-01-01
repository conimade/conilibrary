package com.conimade.conireader

import android.app.Activity
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.util.Log
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.CircularProgressIndicator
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
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.lifecycleScope
import com.vplib.data.db.AppDatabase
import com.vplib.data.db.BookEntity
import com.vplib.data.parser.BookContentStore
import com.vplib.data.parser.BookImporter
import com.vplib.ipc.ReadingSyncContract
import com.vplib.ui.library3d.LibraryEventBus
import com.vplib.ui.library3d.LibraryUiEvent
import com.vplib.ui.library3d.LibraryViewModel
import com.vplib.ui.library3d.LibraryViewModelState
import com.vplib.ui.library3d.normalizeReadingProgress
import com.vplib.ui.reader.ConiLibraryTheme
import com.vplib.ui.reader.ReaderContentScreen
import java.io.File
import java.io.IOException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import uniffi.vplib.VplibRuntime

/**
 * ConiReader V2.0 standalone entry point.
 *
 * Accepts either a launcher tap (shows recent books), an explicit
 * `com.conimade.conireader.ACTION_OPEN_BOOK` Intent with a FileProvider Uri +
 * `book_id`, or a system `ACTION_VIEW` Intent.
 */
class ReaderActivity : ComponentActivity() {
    private var viewModel: LibraryViewModel? = null
    private var eventBus: LibraryEventBus? = null
    private var initialBookId by mutableStateOf<ULong?>(null)
    private var hostReady by mutableStateOf(false)
    private var startupError by mutableStateOf<String?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Draw the parchment root immediately; all heavy startup work (native
        // runtime load, Room creation, shared-book copy) runs off the main
        // thread so the first frame is never blocked and there is no white flash.
        setContent {
            ConiLibraryTheme {
                Surface(
                    modifier = Modifier.fillMaxSize(),
                    color = Color(0xFFF3E7D3),
                ) {
                    val vm = viewModel
                    val bus = eventBus
                    if (hostReady && vm != null && bus != null) {
                        ReaderOnlyHost(
                            viewModel = vm,
                            eventBus = bus,
                            initialBookId = initialBookId,
                            onProgressChanged = { state -> pushProgress(state) },
                        )
                    } else if (startupError != null) {
                        Column(
                            modifier = Modifier.fillMaxSize().padding(24.dp),
                            verticalArrangement = Arrangement.Center,
                            horizontalAlignment = Alignment.CenterHorizontally,
                        ) {
                            Text(text = "阅读器启动失败", style = MaterialTheme.typography.titleMedium)
                            Spacer(Modifier.height(8.dp))
                            Text(text = startupError ?: "", style = MaterialTheme.typography.bodySmall)
                        }
                    } else {
                        Box(
                            modifier = Modifier.fillMaxSize(),
                            contentAlignment = Alignment.Center,
                        ) {
                            CircularProgressIndicator(color = Color(0xFF7A5230))
                        }
                    }
                }
            }
        }
        lifecycleScope.launch {
            val result = runCatching {
                withContext(Dispatchers.IO) {
                    val database = sharedDatabase(applicationContext)
                    val bus = sharedEventBus()
                    val contentStore = sharedContentStore(applicationContext)
                    val runtime = sharedRuntime(applicationContext, bus)
                    val importer = sharedImporter(applicationContext, database, runtime)
                    val bookId = prepareSharedBook(intent, database, contentStore, importer)
                    PreparedDependencies(database, bus, contentStore, runtime, importer, bookId)
                }
            }
            result.fold(
                onSuccess = { prepared ->
                    runCatching {
                        val factory = object : ViewModelProvider.Factory {
                            @Suppress("UNCHECKED_CAST")
                            override fun <T : ViewModel> create(modelClass: Class<T>): T {
                                require(modelClass.isAssignableFrom(LibraryViewModel::class.java)) {
                                    "Unknown ViewModel class: ${modelClass.name}"
                                }
                                return LibraryViewModel(
                                    database = prepared.database,
                                    runtime = prepared.runtime,
                                    eventBus = prepared.eventBus,
                                    bookImporter = prepared.importer,
                                    contentStore = prepared.contentStore,
                                    readerCacheDir = File(applicationContext.cacheDir, "reader"),
                                ) as T
                            }
                        }
                        eventBus = prepared.eventBus
                        initialBookId = prepared.initialBookId
                        viewModel = ViewModelProvider(this@ReaderActivity, factory)[LibraryViewModel::class.java]
                        hostReady = true
                    }.onFailure { error ->
                        Log.e("ConiReader", "reader host setup failed", error)
                        startupError = error.message ?: error.javaClass.simpleName
                    }
                },
                onFailure = { error ->
                    Log.e("ConiReader", "reader startup failed", error)
                    startupError = error.message ?: error.javaClass.simpleName
                },
            )
        }
    }

    private data class PreparedDependencies(
        val database: AppDatabase,
        val eventBus: LibraryEventBus,
        val contentStore: BookContentStore,
        val runtime: VplibRuntime?,
        val importer: BookImporter,
        val initialBookId: ULong?,
    )

    override fun onStop() {
        super.onStop()
        viewModel?.state?.value?.let { pushProgress(it) }
    }

    /**
     * T-V2-15: writes the current reading state to ConiLibrary's
     * signature-protected ContentProvider. Failures (library not installed,
     * mismatched signature) are logged and ignored.
     */
    private fun pushProgress(state: LibraryViewModelState) {
        val session = state.readerSession ?: return
        val values = ContentValues().apply {
            put(ReadingSyncContract.COLUMN_BOOK_ID, session.bookId.toLong())
            put(ReadingSyncContract.COLUMN_PROGRESS, normalizeReadingProgress(session.progress))
            put(ReadingSyncContract.COLUMN_CHAPTER_INDEX, session.chapterIndex)
            put(ReadingSyncContract.COLUMN_CHAR_OFFSET, session.charOffset)
            put(ReadingSyncContract.COLUMN_STATUS, session.status)
        }
        runCatching {
            contentResolver.update(ReadingSyncContract.READING_PROGRESS_URI, values, null, null)
        }.onFailure { error ->
            Log.w("ConiReader", "progress sync skipped: ${error.message}")
        }
    }

    /**
     * T-V2-14: when launched from ConiLibrary with a FileProvider Uri, copies
     * the shared book into ConiReader's own content store and registers the
     * same book_id so progress can be written back.
     */
    private suspend fun prepareSharedBook(
        intent: Intent?,
        database: AppDatabase,
        contentStore: BookContentStore,
        importer: BookImporter,
    ): ULong? {
        if (intent == null) return null
        val bookId = extractBookId(intent)
        val uri = intent.data
        if (bookId == null) {
            // Opened directly from Android's document/file manager via
            // ACTION_VIEW: import the external URI into ConiReader's own
            // content store + database, then open the resulting book.
            if (uri == null) return null
            val action = intent.action
            if (action != Intent.ACTION_VIEW && action != ACTION_OPEN_BOOK) return null
            return runCatching {
                val report = importer.importUris(listOf(uri), takePersistablePermission = false)
                report.imported.firstOrNull()?.bookId?.toULong()
                    ?: report.skipped.firstNotNullOfOrNull { skipped ->
                        val hash = skipped.contentHash ?: return@firstNotNullOfOrNull null
                        database.bookDao().getAllIncludingDeleted()
                            .firstOrNull { it.contentHash == hash && !it.isDeleted }
                            ?.bookId
                            ?.toULong()
                    }
            }.onFailure { error ->
                Log.w("ConiReader", "import external book failed: ${error.message}")
            }.getOrNull()
        }
        val sharedProgress = intent.getDoubleExtra(ReadingSyncContract.EXTRA_PROGRESS, -1.0)
            .takeIf { it >= 0.0 }
            ?.let { normalizeReadingProgress(it) }
        val sharedTitle = intent.getStringExtra(ReadingSyncContract.EXTRA_TITLE)
            ?.takeIf { it.isNotBlank() }
        runCatching {
            runBlocking(Dispatchers.IO) {
                val existing = database.bookDao().getById(bookId.toLong())
                val now = System.currentTimeMillis()
                if (existing == null && uri != null) {
                    val extension = extensionFor(uri, intent)
                    val hash = "shared${bookId}"
                    contentStore.save(hash, extension) {
                        contentResolver.openInputStream(uri)
                            ?: throw IOException("无法读取共享书籍 Uri: $uri")
                    }
                    database.bookDao().insert(
                        BookEntity(
                            bookId = bookId.toLong(),
                            title = sharedTitle ?: "共享书籍 $bookId",
                            categoryId = 1,
                            progress = sharedProgress ?: 0.0,
                            status = "READING",
                            contentHash = hash,
                            importedAt = now,
                            updatedAt = now,
                        ),
                        LibraryViewModel.DEFAULT_LOCAL_DEVICE_ID,
                        now,
                    )
                } else if (existing != null && sharedProgress != null) {
                    database.bookDao().update(
                        existing.copy(progress = sharedProgress),
                        LibraryViewModel.DEFAULT_LOCAL_DEVICE_ID,
                        now,
                    )
                }
            }
        }.onFailure { error ->
            Log.w("ConiReader", "prepare shared book failed: ${error.message}")
        }
        return bookId
    }

    private fun extractBookId(intent: Intent): ULong? {
        if (intent.hasExtra(ReadingSyncContract.EXTRA_BOOK_ID)) {
            val raw = intent.extras?.get(ReadingSyncContract.EXTRA_BOOK_ID)
            val id = when (raw) {
                is Long -> raw.toULong()
                is Int -> raw.toULong()
                is String -> raw.toULongOrNull()
                else -> null
            }
            if (id != null && id != 0uL) return id
        }
        val uri = intent.data ?: return null
        val path = uri.lastPathSegment ?: return null
        val database = sharedDatabase(applicationContext)
        val books = runCatching {
            runBlocking { database.bookDao().getActiveBooks() }
        }.getOrDefault(emptyList())
        return books.firstOrNull { it.contentHash == path || it.title == path }?.bookId?.toULong()
    }

    private fun extensionFor(uri: Uri, intent: Intent): String {
        val mime = intent.type ?: contentResolver.getType(uri)
        return when {
            mime?.contains("epub", ignoreCase = true) == true -> "epub"
            mime?.startsWith("text/", ignoreCase = true) == true -> "txt"
            mime?.contains("pdf", ignoreCase = true) == true -> "pdf"
            else -> uri.lastPathSegment?.substringAfterLast('.', "epub")
                ?.takeIf { it.length in 1..8 } ?: "epub"
        }
    }

    companion object {
        const val ACTION_OPEN_BOOK = ReadingSyncContract.ACTION_OPEN_BOOK
        const val EXTRA_BOOK_ID = ReadingSyncContract.EXTRA_BOOK_ID
        const val EXTRA_PROGRESS = ReadingSyncContract.EXTRA_PROGRESS

        @Volatile
        private var databaseInstance: AppDatabase? = null

        @Volatile
        private var eventBusInstance: LibraryEventBus? = null

        @Volatile
        private var contentStoreInstance: BookContentStore? = null

        @Volatile
        private var importerInstance: BookImporter? = null

        @Volatile
        private var runtimeInstance: VplibRuntime? = null

        @Volatile
        private var runtimeCallbackHandle: ULong? = null

        @Synchronized
        private fun sharedRuntime(context: Context, eventBus: LibraryEventBus): VplibRuntime? {
            runtimeInstance?.let { return it }
            val loaded = runCatching {
                System.loadLibrary("vplib_reader")
                System.setProperty("uniffi.component.vplib.libraryOverride", "vplib_reader")
                VplibRuntime().also { runtime ->
                    runtimeCallbackHandle = runtime.registerEventCallback(eventBus.asRustCallback())
                    val dbPath = context.applicationContext
                        .getDatabasePath(AppDatabase.DATABASE_NAME).absolutePath
                    val attached = runCatching { runtime.attachDatabase(dbPath) }.getOrDefault(false)
                    Log.i(
                        "VplibRuntime",
                        "ConiReader initialized api_version=${runtime.apiVersion()} callback=$runtimeCallbackHandle appearance_db=$attached",
                    )
                }
            }.onFailure { error ->
                Log.e("VplibRuntime", "failed to initialize UniFFI runtime: ${error.message}", error)
            }.getOrNull()
            runtimeInstance = loaded
            return loaded
        }

        private fun sharedDatabase(context: Context): AppDatabase =
            databaseInstance ?: synchronized(this) {
                databaseInstance ?: AppDatabase.build(context.applicationContext).also {
                    databaseInstance = it
                }
            }

        private fun sharedEventBus(): LibraryEventBus =
            eventBusInstance ?: synchronized(this) {
                eventBusInstance ?: LibraryEventBus().also { eventBusInstance = it }
            }

        private fun sharedContentStore(context: Context): BookContentStore =
            contentStoreInstance ?: synchronized(this) {
                contentStoreInstance ?: BookContentStore(File(context.filesDir, "books")).also {
                    contentStoreInstance = it
                }
            }

        private fun sharedImporter(
            context: Context,
            database: AppDatabase,
            runtime: VplibRuntime?,
        ): BookImporter =
            importerInstance ?: synchronized(this) {
                importerInstance ?: BookImporter(
                    context.applicationContext,
                    database,
                    classifierRuntimeProvider = { runtime },
                ).also { importerInstance = it }
            }
    }
}

/** Reader-only host: shows recent books or the full-screen reading view. */
@Composable
private fun ReaderOnlyHost(
    viewModel: LibraryViewModel,
    eventBus: LibraryEventBus,
    initialBookId: ULong?,
    onProgressChanged: (LibraryViewModelState) -> Unit,
) {
    val state by viewModel.state.collectAsState()
    val filePicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            val uris = BookImporter.extractUris(result.data)
            if (uris.isNotEmpty()) viewModel.importAndOpenBooks(uris)
        }
    }
    val folderPicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            result.data?.data?.let { treeUri -> viewModel.importFolderAndOpenBooks(treeUri) }
        }
    }
    val pickLocalBook: () -> Unit = remember(filePicker) {
        { filePicker.launch(BookImporter.createImportFilesIntent()) }
    }
    val pickLocalFolder: () -> Unit = remember(folderPicker) {
        { folderPicker.launch(BookImporter.createImportFolderIntent()) }
    }
    LaunchedEffect(viewModel) { viewModel.refreshNow() }
    // Open the requested book immediately instead of waiting for the full
    // library refresh; the reader shows its parchment loading state right away.
    LaunchedEffect(initialBookId) {
        val target = initialBookId?.takeIf { it != 0uL }
        if (target != null && viewModel.state.value.readerSession == null) {
            viewModel.openBookInReader(target)
        }
    }
    val session = state.readerSession
    // T-V2-15: debounce progress updates before writing to ConiLibrary.
    LaunchedEffect(
        session?.bookId,
        session?.progress,
        session?.chapterIndex,
        session?.charOffset,
        session?.status,
    ) {
        if (session != null) {
            delay(700)
            onProgressChanged(state)
        }
    }
    if (session != null) {
        BackHandler { viewModel.exitReader() }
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
            onTextSelected = { selection -> eventBus.emit(LibraryUiEvent.TextSelected(selection)) },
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
            runtime = viewModel.runtime,
        )
    } else {
        val recent = remember(state.books) {
            state.books
                .filter {
                    it.status == "READING" || it.status == "FINISHED" || it.progress > 0.0
                }
                .sortedWith(
                    compareByDescending<com.vplib.ui.library3d.LibraryBook> { it.updatedAt }
                        .thenByDescending { it.id },
                )
                .take(20)
        }
        Column(modifier = Modifier.fillMaxSize().padding(16.dp)) {
            Text(text = "ConiReader 最近阅读", style = MaterialTheme.typography.headlineSmall)
            Spacer(Modifier.height(12.dp))
            if (recent.isEmpty()) {
                Text(
                    text = "暂无最近阅读记录",
                    style = MaterialTheme.typography.bodyMedium,
                )
                Spacer(Modifier.height(12.dp))
                TextButton(
                    onClick = pickLocalBook,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(text = "请直接点开一本书进行阅读（可多选）")
                }
                TextButton(
                    onClick = pickLocalFolder,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(text = "导入图书文件夹并阅读")
                }
            } else {
                Text(
                    text = "最近阅读（最多 20 本）",
                    style = MaterialTheme.typography.labelMedium,
                )
                Spacer(Modifier.height(4.dp))
                LazyColumn(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    items(recent, key = { it.id.toString() }) { book ->
                        TextButton(
                            onClick = { viewModel.openBookInReader(book.id) },
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Column(horizontalAlignment = Alignment.Start) {
                                Text(text = book.title, style = MaterialTheme.typography.bodyLarge)
                                Text(
                                    text = "${(book.progress.coerceIn(0.0, 1.0) * 100).toInt()}% · ${book.status}",
                                    style = MaterialTheme.typography.labelSmall,
                                )
                            }
                        }
                    }
                }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    TextButton(
                        onClick = pickLocalBook,
                        modifier = Modifier.weight(1f),
                    ) {
                        Text(text = "打开本地电子书…（可多选）")
                    }
                    TextButton(
                        onClick = pickLocalFolder,
                        modifier = Modifier.weight(1f),
                    ) {
                        Text(text = "导入图书文件夹…")
                    }
                }
            }
        }
    }
}
