package com.vplib.data.parser

import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.database.Cursor
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.provider.Settings
import android.util.Log
import com.vplib.data.db.AppDatabase
import com.vplib.data.db.BookEntity
import com.vplib.util.AtomicFileWriter
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.io.BufferedInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileInputStream
import java.io.IOException
import java.io.InputStream
import java.util.Locale
import kotlin.math.ln
import kotlin.math.roundToInt
import uniffi.vplib.BookClassificationInputDto
import uniffi.vplib.VplibRuntime
import uniffi.vplib.VplibRuntimeInterface

/** Supported ebook formats for bulk import. */
enum class EbookFormat(val extension: String) {
    EPUB("epub"),
    PDF("pdf"),
    TXT("txt");

    companion object {
        fun detect(displayName: String, mimeType: String? = null): EbookFormat? {
            val dot = displayName.lastIndexOf('.')
            val extension = if (dot >= 0 && dot < displayName.length - 1) {
                displayName.substring(dot + 1).lowercase(Locale.ROOT)
            } else {
                ""
            }
            when (extension) {
                "epub" -> return EPUB
                "pdf" -> return PDF
                "txt", "text" -> return TXT
            }
            val mime = mimeType?.lowercase(Locale.ROOT).orEmpty()
            return when {
                mime == "application/epub+zip" -> EPUB
                mime == "application/pdf" -> PDF
                mime.startsWith("text/plain") -> TXT
                else -> null
            }
        }
    }
}

/** Read-only import source with a re-openable stream (SAF URI or local file). */
data class BookSource(
    val displayName: String,
    val sizeBytes: Long = -1L,
    val mimeType: String? = null,
    val openStream: StreamOpener,
)

/** 0-based slot assignment matching the L2 15-column x 15-tier shelf bay (20 books per cell). */
data class ShelfSlot(
    val categoryId: Int,
    val slotIndex: Int,
    val shelfGroupIndex: Int,
    val column: Int,
    val tier: Int,
)

/** Successful import record including extracted metadata and placement info. */
data class ImportedBook(
    val bookId: Long,
    val title: String,
    val author: String,
    val format: String,
    val contentHash: String,
    val pageCount: Int,
    val spineWidthMm: Int,
    val spineHeightMm: Int,
    val categoryId: Int,
    val zone: String,
    val categoryColorHex: String,
    val coverPath: String?,
    val shelfSlot: ShelfSlot,
    val sourceName: String,
)

data class SkippedImport(
    val sourceName: String,
    val contentHash: String?,
    val reason: String,
)

data class FailedImport(
    val sourceName: String,
    val message: String,
)

/** Result of one batch import. Single-file failures never abort the batch. */
data class ImportReport(
    val imported: List<ImportedBook>,
    val skipped: List<SkippedImport>,
    val failed: List<FailedImport>,
    val durationMs: Long,
) {
    val duplicateCount: Int get() = skipped.count { it.reason == BookImporter.REASON_DUPLICATE }
    val unsupportedCount: Int get() = skipped.count { it.reason == BookImporter.REASON_UNSUPPORTED }
}

/**
 * Live progress emitted while scanning a SAF folder tree or importing a
 * source batch. Callbacks always run on the importer's IO dispatcher; the
 * final [Importing] event before [BookImporter.importTree] returns carries the
 * complete processed/total counts.
 */
sealed interface ImportProgress {
    /** Directory traversal heartbeat: folders visited and ebook candidates found. */
    data class Scanning(
        val scannedDirectories: Int,
        val foundCandidates: Int,
    ) : ImportProgress

    /** Per-file import heartbeat; [currentName] is null on the final event. */
    data class Importing(
        val processed: Int,
        val total: Int,
        val currentName: String?,
        val imported: Int,
        val skipped: Int,
        val failed: Int,
    ) : ImportProgress
}

/** Deterministic spine size mapping, clamped to the 18..55 mm visual contract. */
object SpineSizing {
    const val MIN_WIDTH_MM: Int = 18
    const val MAX_WIDTH_MM: Int = 55
    const val MIN_HEIGHT_MM: Int = 180
    const val MAX_HEIGHT_MM: Int = 240

    fun widthMm(pageCount: Int, fileSizeBytes: Long): Int {
        val pages = pageCount.coerceIn(1, MAX_PAGE_REFERENCE)
        val pagesFactor = (pages - 1).toDouble() / (MAX_PAGE_REFERENCE - 1).toDouble()
        val sizeFactor = if (fileSizeBytes > 0L) {
            (ln(1.0 + fileSizeBytes / (1024.0 * 1024.0)) / ln(1.0 + SIZE_REFERENCE_MB))
                .coerceIn(0.0, 1.0)
        } else {
            0.0
        }
        val factor = (pagesFactor * 0.7 + sizeFactor * 0.3).coerceIn(0.0, 1.0)
        val width = MIN_WIDTH_MM + (factor * (MAX_WIDTH_MM - MIN_WIDTH_MM)).roundToInt()
        return width.coerceIn(MIN_WIDTH_MM, MAX_WIDTH_MM)
    }

    fun heightMm(contentHash: String, pageCount: Int): Int {
        val firstByte = contentHash.take(2).toIntOrNull(16) ?: 0
        val base = 190 + (firstByte % 5) * 7
        val pageBonus = if (pageCount >= 500) 6 else 0
        return (base + pageBonus).coerceIn(MIN_HEIGHT_MM, MAX_HEIGHT_MM)
    }

    private const val MAX_PAGE_REFERENCE = 800
    private const val SIZE_REFERENCE_MB = 64.0
}

/** Allocates dense next-free slots per category using the 15 x 15 L2 grid. */
class ShelfSlotAllocator(initialCounts: Map<Int, Int> = emptyMap()) {
    private val counts = HashMap<Int, Int>(initialCounts)

    @Synchronized
    fun allocate(categoryId: Int): ShelfSlot {
        val ordinal = counts[categoryId] ?: 0
        counts[categoryId] = ordinal + 1
        val cellOrdinal = ordinal / BOOKS_PER_CELL
        val group = cellOrdinal / SLOTS_PER_GROUP
        val cell = cellOrdinal % SLOTS_PER_GROUP
        return ShelfSlot(
            categoryId = categoryId,
            slotIndex = cell,
            shelfGroupIndex = group,
            column = cell % COLUMNS,
            tier = cell / COLUMNS,
        )
    }

    @Synchronized
    fun nextOrdinal(categoryId: Int): Int = counts[categoryId] ?: 0

    companion object {
        const val COLUMNS = 15
        const val TIERS = 15
        const val BOOKS_PER_CELL = 20
        const val SLOTS_PER_GROUP = COLUMNS * TIERS
    }
}

/** Atomically writes cover thumbnails beneath the app-private covers directory. */
class CoverStore(private val directory: File) {
    fun saveThumbnail(contentHash: String, imageBytes: ByteArray): String? {
        if (imageBytes.isEmpty()) return null
        return try {
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeByteArray(imageBytes, 0, imageBytes.size, bounds)
            if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null

            var sampleSize = 1
            while (bounds.outWidth / (sampleSize * 2) >= THUMB_MAX_WIDTH &&
                bounds.outHeight / (sampleSize * 2) >= THUMB_MAX_HEIGHT
            ) {
                sampleSize *= 2
            }
            val decoded = BitmapFactory.decodeByteArray(
                imageBytes,
                0,
                imageBytes.size,
                BitmapFactory.Options().apply { inSampleSize = sampleSize },
            ) ?: return null
            try {
                val scale = minOf(
                    THUMB_MAX_WIDTH.toFloat() / decoded.width,
                    THUMB_MAX_HEIGHT.toFloat() / decoded.height,
                    1f,
                )
                val targetWidth = maxOf(1, (decoded.width * scale).roundToInt())
                val targetHeight = maxOf(1, (decoded.height * scale).roundToInt())
                val scaled = if (targetWidth == decoded.width && targetHeight == decoded.height) {
                    decoded
                } else {
                    Bitmap.createScaledBitmap(decoded, targetWidth, targetHeight, true)
                }
                try {
                    val out = ByteArrayOutputStream()
                    if (!scaled.compress(Bitmap.CompressFormat.JPEG, 82, out) || out.size() == 0) {
                        return null
                    }
                    val safeName = contentHash.filter { it.isLetterOrDigit() }.take(64)
                        .ifEmpty { "cover" }
                    val target = File(directory, safeName + ".jpg")
                    AtomicFileWriter.write(target, out.toByteArray())
                    target.absolutePath
                } finally {
                    if (scaled !== decoded) scaled.recycle()
                }
            } finally {
                decoded.recycle()
            }
        } catch (_: Throwable) {
            null
        }
    }

    companion object {
        const val THUMB_MAX_WIDTH = 240
        const val THUMB_MAX_HEIGHT = 320
    }
}

/**
 * Bulk ebook importer.
 *
 * SAF entry points accept single files, multiple files and recursively scanned
 * folder trees. All hashing, parsing, thumbnail generation and database writes
 * run on the injected IO dispatcher, never on the UI thread. Each file is
 * parsed only after its streamed BLAKE3 hash is found not to exist, so repeated
 * imports are skipped automatically without touching user files.
 */
class BookImporter(
    context: Context,
    private val database: AppDatabase,
    private val classifier: CategoryClassifier = CategoryClassifier.fromAssets(context),
    private val deviceId: String = defaultDeviceId(context),
    private val coverDirectory: File = File(context.applicationContext.filesDir, "covers"),
    private val contentDirectory: File = File(context.applicationContext.filesDir, "books"),
    private val clock: () -> Long = System::currentTimeMillis,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val modelAssetStore: ClassifierModelAssetStore = ClassifierModelAssetStore(context.applicationContext),
    private val classifierRuntimeProvider: () -> VplibRuntimeInterface? = { null },
) {
    private val appContext = context.applicationContext
    private val coverStore = CoverStore(coverDirectory)
    private val contentStore = BookContentStore(contentDirectory)
    private val epubParser = EpubMetaParser()
    private val pdfParser = PdfMetaParser()
    private val txtParser = TxtMetaParser()

    /** Imports selected SAF URIs (single or multiple documents). */
    suspend fun importUris(
        uris: List<Uri>,
        takePersistablePermission: Boolean = true,
        onProgress: ((ImportProgress) -> Unit)? = null,
    ): ImportReport = withContext(ioDispatcher) {
        val resolver = appContext.contentResolver
        val sources = ArrayList<BookSource>(uris.size)
        for (uri in uris) {
            if (takePersistablePermission) {
                try {
                    resolver.takePersistableUriPermission(
                        uri,
                        Intent.FLAG_GRANT_READ_URI_PERMISSION,
                    )
                } catch (_: SecurityException) {
                    // Non-persistable grants still work for the current process.
                }
            }
            sources.add(uriToSource(resolver, uri))
        }
        importSourcesLocked(sources, onProgress)
    }

    /** Recursively scans a SAF folder tree and imports supported ebook files. */
    suspend fun importTree(
        treeUri: Uri,
        onProgress: ((ImportProgress) -> Unit)? = null,
    ): ImportReport = withContext(ioDispatcher) {
        val resolver = appContext.contentResolver
        try {
            resolver.takePersistableUriPermission(
                treeUri,
                Intent.FLAG_GRANT_READ_URI_PERMISSION,
            )
        } catch (_: SecurityException) {
        }
        val uris = collectTreeUris(resolver, treeUri) { scannedDirectories, foundCandidates ->
            onProgress?.invoke(
                ImportProgress.Scanning(
                    scannedDirectories = scannedDirectories,
                    foundCandidates = foundCandidates,
                ),
            )
        }
        val sources = uris.map { uriToSource(resolver, it) }
        importSourcesLocked(sources, onProgress)
    }

    /** Convenience import for local files (also used by JVM/Robolectric tests). */
    suspend fun importFiles(
        files: List<File>,
        onProgress: ((ImportProgress) -> Unit)? = null,
    ): ImportReport = withContext(ioDispatcher) {
        importSourcesLocked(files.map { fileToSource(it) }, onProgress)
    }

    /** Generic source-list import on the IO dispatcher. */
    suspend fun importSources(
        sources: List<BookSource>,
        onProgress: ((ImportProgress) -> Unit)? = null,
    ): ImportReport =
        withContext(ioDispatcher) {
            importSourcesLocked(sources, onProgress)
        }

    private suspend fun importSourcesLocked(
        sources: List<BookSource>,
        onProgress: ((ImportProgress) -> Unit)? = null,
    ): ImportReport =
        IMPORT_MUTEX.withLock {
            val startedNanos = System.nanoTime()
            // T53: release/validate the local model directory once on the IO
            // worker before any rule/semantic classification. Failures degrade
            // to rules and never abort the import batch.
            val modelDirectory = modelAssetStore.prepareModelDirectory()
            val classifierRuntime = if (modelDirectory != null) resolveClassifierRuntime() else null
            val dao = database.bookDao()
            // Include soft-deleted rows so a tombstoned book can never be
            // imported again as a duplicate row; only active rows count toward
            // shelf slot layout.
            val existing = dao.getAllIncludingDeleted()
            val knownHashes = HashSet<String>()
            val categoryCounts = HashMap<Int, Int>()
            val occupiedIds = HashSet<Long>()
            for (book in existing) {
                if (book.contentHash.isNotEmpty()) knownHashes.add(book.contentHash)
                if (!book.isDeleted) {
                    categoryCounts[book.categoryId] = (categoryCounts[book.categoryId] ?: 0) + 1
                }
                occupiedIds.add(book.bookId)
            }
            val slotAllocator = ShelfSlotAllocator(categoryCounts)

            val imported = ArrayList<ImportedBook>()
            val skipped = ArrayList<SkippedImport>()
            val failed = ArrayList<FailedImport>()
            val total = sources.size
            onProgress?.invoke(
                ImportProgress.Importing(
                    processed = 0,
                    total = total,
                    currentName = sources.firstOrNull()?.displayName,
                    imported = 0,
                    skipped = 0,
                    failed = 0,
                ),
            )

            for ((index, source) in sources.withIndex()) {
                if (index > 0) {
                    onProgress?.invoke(
                        ImportProgress.Importing(
                            processed = index,
                            total = total,
                            currentName = source.displayName,
                            imported = imported.size,
                            skipped = skipped.size,
                            failed = failed.size,
                        ),
                    )
                }
                var hashHex: String? = null
                try {
                    val format = EbookFormat.detect(source.displayName, source.mimeType)
                    if (format == null) {
                        skipped.add(
                            SkippedImport(source.displayName, null, REASON_UNSUPPORTED),
                        )
                        continue
                    }

                    val hasher = Blake3Hasher()
                    source.openStream.open().use { input ->
                        val buffer = ByteArray(HASH_BUFFER_BYTES)
                        while (true) {
                            val read = input.read(buffer)
                            if (read < 0) break
                            if (read > 0) hasher.update(buffer, 0, read)
                        }
                    }
                    val digest = hasher.finalizeHash()
                    val contentHash = digest.toHex()
                    hashHex = contentHash

                    if (!knownHashes.add(contentHash)) {
                        skipped.add(
                            SkippedImport(source.displayName, contentHash, REASON_DUPLICATE),
                        )
                        continue
                    }

                    val fallbackTitle = fallbackTitle(source.displayName)
                    val metadata = when (format) {
                        EbookFormat.EPUB -> epubParser.parse(source.openStream, fallbackTitle)
                        EbookFormat.PDF -> source.openStream.open().use {
                            pdfParser.parse(it, fallbackTitle)
                        }
                        EbookFormat.TXT -> txtParser.parse(source.openStream, fallbackTitle)
                    }
                    val title = metadata.title.trim().ifEmpty { fallbackTitle }
                    val author = metadata.author.trim()
                    val classification = classifyMetadata(
                        title = title,
                        author = author,
                        metadata = metadata,
                        modelDirectory = modelDirectory,
                        runtime = classifierRuntime,
                    )
                    val pageCount = metadata.pageCount.coerceAtLeast(1)
                    val widthMm = SpineSizing.widthMm(pageCount, source.sizeBytes)
                    val heightMm = SpineSizing.heightMm(contentHash, pageCount)
                    val coverPath = metadata.coverBytes?.let { bytes ->
                        coverStore.saveThumbnail(contentHash, bytes)
                    }
                    // Copy bytes into app-private storage so the reader does not
                    // depend on the temporary SAF grant after the app restarts.
                    contentStore.save(contentHash, format.extension, source.openStream)

                    val now = clock()
                    var bookId = bookIdFromHash(contentHash)
                    if (occupiedIds.contains(bookId)) {
                        bookId = bookIdFromHash(contentHash, salt = 1)
                    }
                    val book = BookEntity(
                        bookId = bookId,
                        title = title,
                        author = author,
                        categoryId = classification.categoryId,
                        zone = classification.zone,
                        categoryColorHex = classification.colorHex,
                        spineWidthMm = widthMm,
                        spineHeightMm = heightMm,
                        progress = 0.0,
                        chapterIndex = 0,
                        charOffset = 0,
                        status = "UNREAD",
                        isPinned = false,
                        contentHash = contentHash,
                        sourceDevice = deviceId,
                        coverPath = coverPath,
                        importedAt = now,
                        updatedAt = now,
                        isDeleted = false,
                        deletedAt = null,
                        syncVersion = 1L,
                    )
                    if (!dao.insert(book, deviceId, now)) {
                        throw IOException("Book id $bookId already exists")
                    }
                    occupiedIds.add(bookId)
                    val slot = slotAllocator.allocate(classification.categoryId)
                    imported.add(
                        ImportedBook(
                            bookId = bookId,
                            title = title,
                            author = author,
                            format = format.name,
                            contentHash = contentHash,
                            pageCount = pageCount,
                            spineWidthMm = widthMm,
                            spineHeightMm = heightMm,
                            categoryId = classification.categoryId,
                            zone = classification.zone,
                            categoryColorHex = classification.colorHex,
                            coverPath = coverPath,
                            shelfSlot = slot,
                            sourceName = source.displayName,
                        ),
                    )
                } catch (cancel: CancellationException) {
                    throw cancel
                } catch (error: Throwable) {
                    if (hashHex != null) knownHashes.remove(hashHex)
                    failed.add(
                        FailedImport(
                            sourceName = source.displayName,
                            message = error.message ?: error.javaClass.simpleName,
                        ),
                    )
                }
            }

            onProgress?.invoke(
                ImportProgress.Importing(
                    processed = total,
                    total = total,
                    currentName = null,
                    imported = imported.size,
                    skipped = skipped.size,
                    failed = failed.size,
                ),
            )
            val durationMs = ((System.nanoTime() - startedNanos) / 1_000_000L).coerceAtLeast(0L)
            ImportReport(
                imported = imported.toList(),
                skipped = skipped.toList(),
                failed = failed.toList(),
                durationMs = durationMs,
            )
        }

    private fun resolveClassifierRuntime(): VplibRuntimeInterface? {
        return try {
            classifierRuntimeProvider() ?: run {
                val library = System.getProperty("uniffi.component.vplib.libraryOverride")
                if (!library.isNullOrBlank()) VplibRuntime() else null
            }
        } catch (error: Throwable) {
            Log.w(TAG, "UniFFI runtime unavailable; rule-only classification", error)
            null
        }
    }

    private fun classifyMetadata(
        title: String,
        author: String,
        metadata: BookMetadata,
        modelDirectory: File?,
        runtime: VplibRuntimeInterface?,
    ): CategoryClassification {
        val legacy = classifier.classify(
            BookClassificationInput(
                title = title,
                author = author,
                publisher = metadata.publisher,
                description = metadata.description,
            ),
        )
        if (!legacy.isFallback) return legacy
        val directory = modelDirectory ?: return legacy
        val bridge = runtime ?: return legacy
        val result = try {
            bridge.classifyBooksBatch(
                listOf(
                    BookClassificationInputDto(
                        title = title,
                        author = author,
                        publisher = metadata.publisher,
                        description = metadata.description,
                        subject = metadata.subject,
                        toc = metadata.toc,
                        textSample = metadata.textSample,
                    ),
                ),
                directory.absolutePath,
            ).firstOrNull()
        } catch (error: Throwable) {
            Log.w(TAG, "semantic classification failed; using rule fallback", error)
            null
        } ?: return legacy
        if (result.source == "fallback") return legacy
        val mapped = classifier.manualCategory(result.appCategoryId.toInt()) ?: return legacy
        return mapped.copy(
            score = result.confidence,
            matchedSignals = listOf("classifier:${result.source}"),
            isManualOverride = false,
            isFallback = false,
        )
    }

    private fun uriToSource(resolver: ContentResolver, uri: Uri): BookSource {
        var displayName: String? = null
        var size = -1L
        var cursor: Cursor? = null
        try {
            cursor = resolver.query(
                uri,
                arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
                null,
                null,
                null,
            )
            if (cursor != null && cursor.moveToFirst()) {
                val nameIndex = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (nameIndex >= 0 && !cursor.isNull(nameIndex)) {
                    displayName = cursor.getString(nameIndex)
                }
                val sizeIndex = cursor.getColumnIndex(OpenableColumns.SIZE)
                if (sizeIndex >= 0 && !cursor.isNull(sizeIndex)) {
                    size = cursor.getLong(sizeIndex)
                }
            }
        } catch (_: Exception) {
        } finally {
            cursor?.close()
        }
        val fallbackName = uri.lastPathSegment?.substringAfterLast('/')
            ?.takeIf { it.isNotBlank() }
            ?: "document"
        return BookSource(
            displayName = displayName?.takeIf { it.isNotBlank() } ?: fallbackName,
            sizeBytes = size,
            mimeType = try {
                resolver.getType(uri)
            } catch (_: Exception) {
                null
            },
            openStream = StreamOpener {
                resolver.openInputStream(uri)
                    ?: throw IOException("Unable to open input stream for $uri")
            },
        )
    }

    private fun collectTreeUris(
        resolver: ContentResolver,
        treeUri: Uri,
        onProgress: ((scannedDirectories: Int, foundCandidates: Int) -> Unit)? = null,
    ): List<Uri> =
        resolveTreeDocumentUris(
            treeUri = treeUri,
            onProgress = onProgress,
            query = { childrenUri, projection ->
                resolver.query(childrenUri, projection, null, null, null)
            },
        )

    private fun fileToSource(file: File): BookSource = BookSource(
        displayName = file.name,
        sizeBytes = if (file.isFile) file.length() else -1L,
        openStream = StreamOpener {
            if (!file.isFile) throw IOException("File not found: ${file.absolutePath}")
            FileInputStream(file)
        },
    )

    private fun fallbackTitle(displayName: String): String {
        val dot = displayName.lastIndexOf('.')
        val base = if (dot > 0) displayName.substring(0, dot) else displayName
        return base.trim().ifEmpty { "未命名书籍" }
    }

    private fun bookIdFromHash(contentHash: String, salt: Int = 0): Long {
        val prefix = contentHash.take(16).padEnd(16, '0')
        val value = try {
            java.lang.Long.parseUnsignedLong(prefix, 16)
        } catch (_: NumberFormatException) {
            0L
        }
        var id = (value + salt) and Long.MAX_VALUE
        if (id == 0L) id = 1L + salt
        return id
    }

    companion object {
        const val REASON_DUPLICATE = "DUPLICATE"
        const val REASON_UNSUPPORTED = "UNSUPPORTED_FORMAT"
        private const val TAG = "BookImporter"
        private const val HASH_BUFFER_BYTES = 64 * 1024
        private val IMPORT_MUTEX = Mutex()

        /** SAF picker intent for one or multiple ebook files. */
        fun createImportFilesIntent(): Intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
            putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
            putExtra(
                Intent.EXTRA_MIME_TYPES,
                arrayOf(
                    "application/epub+zip",
                    "application/pdf",
                    "text/plain",
                ),
            )
            try {
                putExtra(
                    DocumentsContract.EXTRA_INITIAL_URI,
                    DocumentsContract.buildDocumentUri(
                        "com.android.externalstorage.documents",
                        "primary:Download",
                    ),
                )
            } catch (_: Throwable) {
            }
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION)
        }

        /** SAF picker intent for selecting a folder tree to scan recursively. */
        fun createImportFolderIntent(): Intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).apply {
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION)
        }

        /** Extracts single or multi-select URIs from an activity result intent. */
        fun extractUris(data: Intent?): List<Uri> {
            if (data == null) return emptyList()
            val result = LinkedHashSet<Uri>()
            val clipData = data.clipData
            if (clipData != null) {
                for (index in 0 until clipData.itemCount) {
                    clipData.getItemAt(index).uri?.let { result.add(it) }
                }
            }
            data.data?.let { result.add(it) }
            return result.toList()
        }

        private fun defaultDeviceId(context: Context): String {
            val androidId = try {
                Settings.Secure.getString(
                    context.applicationContext.contentResolver,
                    Settings.Secure.ANDROID_ID,
                )
            } catch (_: Exception) {
                null
            }
            return androidId?.takeIf { it.isNotBlank() } ?: "local-device"
        }
    }
}

/**
 * Recursively walks a SAF document tree, returning supported ebook document
 * URIs sorted by display name. [query] is injectable for in-memory tests.
 */
internal fun resolveTreeDocumentUris(
    treeUri: Uri,
    onProgress: ((scannedDirectories: Int, foundCandidates: Int) -> Unit)? = null,
    query: (Uri, Array<String>) -> Cursor?,
): List<Uri> {
    val rootDocumentId = DocumentsContract.getTreeDocumentId(treeUri)
    val visited = HashSet<String>()
    val found = ArrayList<Pair<String, Uri>>()
    val projection = arrayOf(
        DocumentsContract.Document.COLUMN_DOCUMENT_ID,
        DocumentsContract.Document.COLUMN_DISPLAY_NAME,
        DocumentsContract.Document.COLUMN_MIME_TYPE,
    )
    var scannedDirectories = 0
    var foundCandidates = 0
    var lastReported: Pair<Int, Int>? = null
    fun report() {
        val current = scannedDirectories to foundCandidates
        if (current == lastReported) return
        lastReported = current
        onProgress?.invoke(current.first, current.second)
    }

    // Immediate heartbeat so the UI can switch from a static spinner-like
    // message to live scan counters before the first provider query returns.
    report()

    fun walk(documentId: String) {
        if (!visited.add(documentId)) return
        scannedDirectories += 1
        report()
        val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(
            treeUri,
            documentId,
        )
        var cursor: Cursor? = null
        try {
            cursor = query(childrenUri, projection)
            if (cursor == null) return
            while (cursor.moveToNext()) {
                val childId = cursor.getString(0) ?: continue
                val name = cursor.getString(1) ?: childId
                val mime = cursor.getString(2)
                if (mime == DocumentsContract.Document.MIME_TYPE_DIR) {
                    walk(childId)
                } else if (EbookFormat.detect(name, mime) != null) {
                    found.add(name to DocumentsContract.buildDocumentUriUsingTree(treeUri, childId))
                    foundCandidates += 1
                    report()
                }
            }
        } catch (_: Exception) {
        } finally {
            cursor?.close()
        }
    }

    walk(rootDocumentId)
    found.sortBy { it.first.lowercase(Locale.ROOT) }
    report()
    return found.map { it.second }
}

// ---------------------------------------------------------------------------
// Pure-Kotlin streaming BLAKE3 (default hash, 32-byte output)
// ---------------------------------------------------------------------------

/** One-shot streaming BLAKE3 hasher matching the Rust blake3 crate. */
internal class Blake3Hasher {
    private val chunk = ByteArray(CHUNK_LEN)
    private var chunkLength = 0
    private var chunkCounter = 0L
    private val stack = ArrayList<IntArray>()

    fun update(input: ByteArray, offset: Int = 0, length: Int = input.size - offset) {
        require(offset >= 0 && length >= 0 && offset + length <= input.size) {
            "Invalid update range"
        }
        var cursor = offset
        var remaining = length
        while (remaining > 0) {
            if (chunkLength == CHUNK_LEN) {
                val cv = chunkCv(chunk, CHUNK_LEN, chunkCounter, isRoot = false)
                addChunkChainingValue(cv)
                chunkLength = 0
            }
            val take = minOf(remaining, CHUNK_LEN - chunkLength)
            System.arraycopy(input, cursor, chunk, chunkLength, take)
            chunkLength += take
            cursor += take
            remaining -= take
        }
    }

    fun finalizeHash(): ByteArray {
        val stackCopy = ArrayList(stack)
        if (stackCopy.isEmpty()) {
            val rootCv = chunkCv(chunk, chunkLength, chunkCounter, isRoot = true)
            return cvToBytes(rootCv)
        }
        var cv = chunkCv(chunk, chunkLength, chunkCounter, isRoot = false)
        while (stackCopy.isNotEmpty()) {
            val left = stackCopy.removeAt(stackCopy.size - 1)
            val isRoot = stackCopy.isEmpty()
            cv = parentCv(left, cv, isRoot)
        }
        return cvToBytes(cv)
    }

    fun finalizeHex(): String = finalizeHash().toHex()

    private fun addChunkChainingValue(cv: IntArray) {
        var newCv = cv
        var totalChunks = chunkCounter + 1L
        while ((totalChunks and 1L) == 0L) {
            val left = stack.removeAt(stack.size - 1)
            newCv = parentCv(left, newCv, isRoot = false)
            totalChunks = totalChunks shr 1
        }
        stack.add(newCv)
        chunkCounter += 1L
    }

    companion object {
        private const val CHUNK_LEN = 1024
        private const val BLOCK_LEN = 64
        private const val BLOCK_SIZE = 7
        private const val CHUNK_START = 1
        private const val CHUNK_END = 2
        private const val PARENT = 4
        private const val ROOT = 8

        private val IV = intArrayOf(
            0x6A09E667, 0xBB67AE85u.toInt(), 0x3C6EF372, 0xA54FF53Au.toInt(),
            0x510E527F, 0x9B05688Cu.toInt(), 0x1F83D9AB, 0x5BE0CD19,
        )
        private val MSG_PERMUTATION = intArrayOf(
            2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8,
        )

        private fun chunkCv(
            chunk: ByteArray,
            length: Int,
            chunkCounter: Long,
            isRoot: Boolean,
        ): IntArray {
            var cv = IV.copyOf()
            val blockCount = if (length == 0) 1 else (length + BLOCK_LEN - 1) / BLOCK_LEN
            for (blockIndex in 0 until blockCount) {
                val blockStart = blockIndex * BLOCK_LEN
                val blockLength = minOf(BLOCK_LEN, length - blockStart).coerceAtLeast(0)
                val words = IntArray(16)
                for (wordIndex in 0 until 16) {
                    val base = blockStart + wordIndex * 4
                    if (base >= length || base >= blockStart + blockLength) break
                    var word = 0
                    for (byteOffset in 0 until 4) {
                        val index = base + byteOffset
                        val value = if (index < length && byteOffset < blockLength) {
                            chunk[index].toInt() and 0xFF
                        } else {
                            0
                        }
                        word = word or (value shl (8 * byteOffset))
                    }
                    words[wordIndex] = word
                }
                var flags = 0
                if (blockIndex == 0) flags = flags or CHUNK_START
                if (blockIndex == blockCount - 1) {
                    flags = flags or CHUNK_END
                    if (isRoot) flags = flags or ROOT
                }
                val output = compress(cv, words, chunkCounter, blockLength, flags)
                cv = output.copyOfRange(0, 8)
            }
            return cv
        }

        private fun parentCv(left: IntArray, right: IntArray, isRoot: Boolean): IntArray {
            val block = IntArray(16)
            for (index in 0 until 8) {
                block[index] = left[index]
                block[index + 8] = right[index]
            }
            var flags = PARENT
            if (isRoot) flags = flags or ROOT
            val output = compress(IV, block, 0L, BLOCK_LEN, flags)
            return output.copyOfRange(0, 8)
        }

        private fun compress(
            cv: IntArray,
            blockWords: IntArray,
            counter: Long,
            blockLength: Int,
            flags: Int,
        ): IntArray {
            val state = IntArray(16)
            for (index in 0 until 8) state[index] = cv[index]
            state[8] = IV[0]
            state[9] = IV[1]
            state[10] = IV[2]
            state[11] = IV[3]
            state[12] = (counter and 0xFFFFFFFFL).toInt()
            state[13] = ((counter ushr 32) and 0xFFFFFFFFL).toInt()
            state[14] = blockLength
            state[15] = flags

            val message = blockWords.copyOf()
            for (round in 0 until BLOCK_SIZE) {
                mix(state, 0, 4, 8, 12, message[0], message[1])
                mix(state, 1, 5, 9, 13, message[2], message[3])
                mix(state, 2, 6, 10, 14, message[4], message[5])
                mix(state, 3, 7, 11, 15, message[6], message[7])
                mix(state, 0, 5, 10, 15, message[8], message[9])
                mix(state, 1, 6, 11, 12, message[10], message[11])
                mix(state, 2, 7, 8, 13, message[12], message[13])
                mix(state, 3, 4, 9, 14, message[14], message[15])
                if (round < BLOCK_SIZE - 1) {
                    val permuted = IntArray(16)
                    for (index in 0 until 16) {
                        permuted[index] = message[MSG_PERMUTATION[index]]
                    }
                    System.arraycopy(permuted, 0, message, 0, 16)
                }
            }

            val output = IntArray(16)
            for (index in 0 until 8) {
                output[index] = state[index] xor state[index + 8]
                output[index + 8] = state[index + 8] xor cv[index]
            }
            return output
        }

        private fun mix(
            state: IntArray,
            a: Int,
            b: Int,
            c: Int,
            d: Int,
            mx: Int,
            my: Int,
        ) {
            state[a] = state[a] + state[b] + mx
            state[d] = Integer.rotateRight(state[d] xor state[a], 16)
            state[c] = state[c] + state[d]
            state[b] = Integer.rotateRight(state[b] xor state[c], 12)
            state[a] = state[a] + state[b] + my
            state[d] = Integer.rotateRight(state[d] xor state[a], 8)
            state[c] = state[c] + state[d]
            state[b] = Integer.rotateRight(state[b] xor state[c], 7)
        }

        private fun cvToBytes(cv: IntArray): ByteArray {
            val out = ByteArray(32)
            for (index in 0 until 8) {
                val word = cv[index]
                out[index * 4] = (word and 0xFF).toByte()
                out[index * 4 + 1] = ((word ushr 8) and 0xFF).toByte()
                out[index * 4 + 2] = ((word ushr 16) and 0xFF).toByte()
                out[index * 4 + 3] = ((word ushr 24) and 0xFF).toByte()
            }
            return out
        }
    }
}

internal fun Blake3Hasher.update(bytes: ByteArray): Blake3Hasher = apply {
    update(bytes, 0, bytes.size)
}

internal fun ByteArray.toHex(): String = buildString(size * 2) {
    for (byte in this@toHex) {
        val value = byte.toInt() and 0xFF
        append(HEX_DIGITS[value ushr 4])
        append(HEX_DIGITS[value and 0x0F])
    }
}

private const val HEX_DIGITS = "0123456789abcdef"
