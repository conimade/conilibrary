package com.vplib

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.database.ContentObserver
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import com.vplib.ui.reader.ConiLibraryTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.core.content.FileProvider
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.lifecycleScope
import com.vplib.data.db.AppDatabase
import com.vplib.data.db.BookEntity
import com.vplib.data.parser.BookContentStore
import com.vplib.data.parser.BookImporter
import com.vplib.ipc.ReadingSyncContract
import com.vplib.ui.library3d.LibraryEventBus
import com.vplib.ui.library3d.LibraryViewModel
import com.vplib.ui.library3d.LibraryViewModelHost
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.vplib.VplibRuntime

class MainActivity : ComponentActivity() {
    private var viewModel: LibraryViewModel? = null
    private var hostReady by mutableStateOf(false)
    private var startupError by mutableStateOf<String?>(null)
    private var fallbackRequest by mutableStateOf<ReaderFallback?>(null)
    private var progressObserver: ContentObserver? = null

    internal data class ReaderFallback(val bookId: Long, val title: String, val file: File?)

    private data class PreparedDependencies(
        val database: AppDatabase,
        val eventBus: com.vplib.ui.library3d.LibraryEventBus,
        val contentStore: BookContentStore,
        val runtime: VplibRuntime?,
        val viewModel: LibraryViewModel,
    )

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Draw the warm library backdrop immediately; leave the first frame
        // unblocked while the native runtime, database and importer initialize
        // on a background thread.
        setContent {
            ConiLibraryTheme {
                Surface(
                    modifier = Modifier.fillMaxSize(),
                    color = Color(0xFF24160D),
                ) {
                    Box(modifier = Modifier.fillMaxSize()) {
                        val vm = viewModel
                        if (hostReady && vm != null) {
                            val database = sharedDatabase(applicationContext)
                            val contentStore = sharedContentStore(applicationContext)
                            LibraryViewModelHost(
                                viewModel = vm,
                                eventBus = sharedEventBus(),
                                modifier = Modifier.fillMaxSize(),
                                noteDao = database.noteDao(),
                                runtime = vm.runtime,
                                readerLauncher = { bookId ->
                                    launchConiReader(bookId, database, contentStore)
                                },
                            )
                        } else if (startupError != null) {
                            Box(
                                modifier = Modifier.fillMaxSize(),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(text = "图书馆启动失败：${startupError ?: ""}")
                            }
                        } else {
                            Box(
                                modifier = Modifier.fillMaxSize(),
                                contentAlignment = Alignment.Center,
                            ) {
                                CircularProgressIndicator(color = Color(0xFFE8C98F))
                            }
                        }
                        fallbackRequest?.let { request ->
                            ReaderFallbackDialog(
                                request = request,
                                onDismiss = { fallbackRequest = null },
                                onOpenWithSystem = {
                                    openWithSystemApp(request)
                                    fallbackRequest = null
                                },
                            )
                        }
                    }
                }
            }
        }
        lifecycleScope.launch {
            val result = runCatching {
                withContext(Dispatchers.IO) {
                    val database = sharedDatabase(applicationContext)
                    val eventBus = sharedEventBus()
                    val contentStore = sharedContentStore(applicationContext)
                    RendererFontBootstrap.ensureSpineFont(applicationContext)
                    val importer = sharedImporter(applicationContext, database)
                    val runtime = sharedRuntime(applicationContext, eventBus)
                    PreparedDependencies(
                        database = database,
                        eventBus = eventBus,
                        contentStore = contentStore,
                        runtime = runtime,
                        viewModel = LibraryViewModel(
                            database = database,
                            runtime = runtime,
                            eventBus = eventBus,
                            bookImporter = importer,
                            contentStore = contentStore,
                            readerCacheDir = File(applicationContext.cacheDir, "reader"),
                        ),
                    )
                }
            }
            result.fold(
                onSuccess = { prepared ->
                    viewModel = prepared.viewModel
                    hostReady = true
                    registerProgressObserver()
                },
                onFailure = { error ->
                    Log.e("MainActivity", "library startup failed", error)
                    startupError = error.message ?: error.javaClass.simpleName
                },
            )
        }
    }

    override fun onStop() {
        super.onStop()
        progressObserver?.let { observer ->
            contentResolver.unregisterContentObserver(observer)
            progressObserver = null
        }
    }

    override fun onRestart() {
        super.onRestart()
        registerProgressObserver()
    }

    private fun registerProgressObserver() {
        if (progressObserver != null) return
        val observer = object : ContentObserver(Handler(Looper.getMainLooper())) {
            override fun onChange(selfChange: Boolean, uri: Uri?) {
                super.onChange(selfChange, uri)
                val current = viewModel ?: return
                val bookId = uri?.lastPathSegment?.toULongOrNull()
                if (bookId != null) {
                    current.applySyncResult(listOf(bookId))
                } else {
                    current.refresh()
                }
            }
        }
        runCatching {
            contentResolver.registerContentObserver(
                ReadingSyncContract.READING_PROGRESS_URI,
                true,
                observer,
            )
            progressObserver = observer
        }.onFailure { error ->
            Log.w("MainActivity", "progress observer registration failed: ${error.message}")
        }
    }

    /**
     * T-V2-14: launches ConiReader with a FileProvider Uri carrying temporary
     * read permission. On ActivityNotFoundException a fallback dialog offers
     * the system chooser instead of crashing.
     */
    private fun launchConiReader(
        bookId: ULong,
        database: AppDatabase,
        contentStore: BookContentStore,
    ): Boolean {
        // Room forbids main-thread queries; resolve the book off the UI thread
        // before building the ConiReader intent.
        lifecycleScope.launch {
            val entity = withContext(Dispatchers.IO) {
                database.bookDao().getById(bookId.toLong())
            }
            if (entity == null) {
                viewModel?.openBookInReader(bookId)
                return@launch
            }
            startConiReader(entity, contentStore)
        }
        return true
    }

    private fun startConiReader(
        entity: BookEntity,
        contentStore: BookContentStore,
    ) {
        val bookId = entity.bookId.toULong()
        val file = contentStore.locate(entity.contentHash)
        val intent = Intent(ReadingSyncContract.ACTION_OPEN_BOOK)
            .setClassName(
                ReadingSyncContract.READER_PACKAGE,
                ReadingSyncContract.READER_ACTIVITY,
            )
            .putExtra(ReadingSyncContract.EXTRA_BOOK_ID, bookId.toLong())
            .putExtra(ReadingSyncContract.EXTRA_PROGRESS, entity.progress)
            .putExtra(ReadingSyncContract.EXTRA_TITLE, entity.title)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        if (file != null && file.isFile) {
            runCatching {
                val uri = FileProvider.getUriForFile(
                    applicationContext,
                    ReadingSyncContract.FILE_PROVIDER_AUTHORITY,
                    file,
                )
                // ACTION_OPEN_BOOK's intent-filter only declares the content/file
                // scheme (no MIME type). Both setType() and a raw clipData would
                // supply an implicit MIME type (text/uri-list), which makes the
                // explicit package intent unresolvable. FLAG_GRANT_READ_URI_PERMISSION
                // already grants read access to intent.data, so no clipData is needed.
                intent.data = uri
            }.onFailure { error ->
                Log.w("MainActivity", "FileProvider uri failed: ${error.message}")
            }
        }
        try {
            startActivity(intent)
        } catch (missing: ActivityNotFoundException) {
            Log.w("MainActivity", "ConiReader not found: ${missing.message} intent=$intent")
            fallbackRequest = ReaderFallback(entity.bookId, entity.title, file)
        } catch (error: Throwable) {
            Log.w("MainActivity", "ConiReader launch failed: ${error.message}")
            fallbackRequest = ReaderFallback(entity.bookId, entity.title, file)
        }
    }

    private fun openWithSystemApp(request: ReaderFallback) {
        val file = request.file
        if (file == null || !file.isFile) {
            Toast.makeText(this, "找不到正文文件，请重新导入", Toast.LENGTH_SHORT).show()
            return
        }
        runCatching {
            val uri = FileProvider.getUriForFile(
                applicationContext,
                ReadingSyncContract.FILE_PROVIDER_AUTHORITY,
                file,
            )
            val view = Intent(Intent.ACTION_VIEW)
                .setDataAndType(uri, mimeTypeForFile(file))
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            view.clipData = ClipData.newRawUri("book", uri)
            startActivity(Intent.createChooser(view, "用其他应用打开"))
        }.onFailure { error ->
            Log.w("MainActivity", "system open failed: ${error.message}")
        }
    }

    private fun mimeTypeForFile(file: File): String = when (file.extension.lowercase()) {
        "txt" -> "text/plain"
        "epub" -> "application/epub+zip"
        "pdf" -> "application/pdf"
        else -> "*/*"
    }

    companion object {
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

        /**
         * Loads the UniFFI runtime from the library-flavoured native library
         * that hosts both scene and JNI surface bridges.
         */
        @Synchronized
        private fun sharedRuntime(context: Context, eventBus: LibraryEventBus): VplibRuntime? {
            runtimeInstance?.let { return it }
            val loaded = runCatching {
                System.loadLibrary("vplib_library")
                System.setProperty(
                    "uniffi.component.vplib.libraryOverride",
                    "vplib_library",
                )
                VplibRuntime().also { runtime ->
                    runtimeCallbackHandle = runtime.registerEventCallback(eventBus.asRustCallback())
                    val dbPath = context.applicationContext
                        .getDatabasePath(AppDatabase.DATABASE_NAME).absolutePath
                    val attached = runCatching { runtime.attachDatabase(dbPath) }.getOrDefault(false)
                    Log.i(
                        "VplibRuntime",
                        "initialized api_version=${runtime.apiVersion()} callback=$runtimeCallbackHandle appearance_db=$attached",
                    )
                }
            }.onFailure { error ->
                Log.e("VplibRuntime", "failed to initialize UniFFI runtime: ${error.message}", error)
            }.getOrNull()
            runtimeInstance = loaded
            return loaded
        }

        private fun sharedContentStore(context: Context): BookContentStore =
            contentStoreInstance ?: synchronized(this) {
                contentStoreInstance ?: BookContentStore(File(context.filesDir, "books")).also {
                    contentStoreInstance = it
                }
            }

        private fun sharedImporter(context: Context, database: AppDatabase): BookImporter =
            importerInstance ?: synchronized(this) {
                importerInstance ?: BookImporter(
                    context.applicationContext,
                    database,
                    classifierRuntimeProvider = { sharedRuntime(context, sharedEventBus()) },
                ).also {
                    importerInstance = it
                }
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
    }
}

@Composable
private fun ReaderFallbackDialog(
    request: MainActivity.ReaderFallback,
    onDismiss: () -> Unit,
    onOpenWithSystem: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("未安装 ConiReader") },
        text = {
            Text("未找到 ConiReader 纯阅读器。请安装 ConiReader 以继续阅读《${request.title}》，或改用系统默认应用打开。")
        },
        confirmButton = {
            TextButton(onClick = onOpenWithSystem) { Text("用其他应用打开") }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("取消") }
        },
    )
}
