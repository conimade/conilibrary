package com.vplib.data.parser

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.test.core.app.ApplicationProvider
import com.vplib.data.db.AppDatabase
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.nio.charset.Charset
import java.util.Base64
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class BookImporterTest {
    @get:Rule
    val tempFolder = TemporaryFolder()

    private lateinit var context: Context
    private lateinit var database: AppDatabase
    private lateinit var classifier: CategoryClassifier
    private lateinit var importer: BookImporter

    @Before
    fun setUp() {
        context = ApplicationProvider.getApplicationContext()
        database = AppDatabase.buildInMemory(context)
        classifier = CategoryClassifier.fromAssets(context)
        importer = BookImporter(
            context = context,
            database = database,
            classifier = classifier,
            deviceId = "test-device",
            coverDirectory = File(tempFolder.root, "covers"),
            clock = { 1_700_000_000_000L },
        )
    }

    @After
    fun tearDown() {
        database.close()
    }

    @Test
    fun singleBatchExtractsMetadataCoverSpineAndClassification() {
        val epub = File(tempFolder.root, "novel.epub")
        val pdf = File(tempFolder.root, "python.pdf")
        val txt = File(tempFolder.root, "recipes.txt")
        writeEpub(
            file = epub,
            title = "长篇小说测试",
            author = "测试作者",
            publisher = "测试出版社",
            isbn = "9781234567890",
            xhtmlRepeats = 150,
        )
        writePdf(
            file = pdf,
            title = "Python编程：入门测试",
            author = "Jane Doe",
            pages = 3,
        )
        writeTxt(
            file = txt,
            title = "家常菜谱测试",
            author = "王小明",
            charset = Charset.forName("GB18030"),
            bodyRepeats = 300,
        )

        val report = runBlocking {
            importer.importFiles(listOf(epub, pdf, txt))
        }

        assertEquals(3, report.imported.size)
        assertEquals(0, report.failed.size)
        assertEquals(0, report.skipped.size)

        val byFormat = report.imported.associateBy { it.format }
        val importedEpub = byFormat.getValue("EPUB")
        assertEquals("长篇小说测试", importedEpub.title)
        assertEquals("测试作者", importedEpub.author)
        assertEquals(5, importedEpub.pageCount)
        assertEquals(1, importedEpub.categoryId)
        assertEquals("A", importedEpub.zone)
        assertEquals("#D97706", importedEpub.categoryColorHex)
        assertNotNull("EPUB cover should be extracted", importedEpub.coverPath)
        val coverFile = File(importedEpub.coverPath!!)
        assertTrue("cover thumbnail must exist", coverFile.isFile)
        assertTrue("cover thumbnail must not be empty", coverFile.length() > 0)
        assertFalse("no temp file should remain", File(coverFile.parentFile, coverFile.name + ".tmp").exists())
        assertTrue(importedEpub.contentHash.matches(Regex("[0-9a-f]{64}")))
        assertTrue(importedEpub.spineWidthMm in 18..55)
        assertTrue(importedEpub.spineHeightMm in 180..240)

        val importedPdf = byFormat.getValue("PDF")
        assertEquals("Python编程：入门测试", importedPdf.title)
        assertEquals("Jane Doe", importedPdf.author)
        assertEquals(3, importedPdf.pageCount)
        assertEquals(13, importedPdf.categoryId)
        assertEquals("D", importedPdf.zone)
        assertEquals("#7C3AED", importedPdf.categoryColorHex)
        assertNull(importedPdf.coverPath)
        assertTrue(importedPdf.spineWidthMm in 18..55)

        val importedTxt = byFormat.getValue("TXT")
        assertEquals("家常菜谱测试", importedTxt.title)
        assertEquals("王小明", importedTxt.author)
        assertEquals(20, importedTxt.categoryId)
        assertEquals("E", importedTxt.zone)
        assertEquals("#DB2777", importedTxt.categoryColorHex)
        assertTrue(importedTxt.pageCount >= 4)
        assertTrue(importedTxt.spineWidthMm in 18..55)

        val active = database.bookDao().getActiveBooks()
        assertEquals(3, active.size)
        assertEquals(3, database.syncLogDao().getAll().size)
        active.forEach { book ->
            assertEquals("test-device", book.sourceDevice)
            assertFalse(book.isDeleted)
            assertTrue(book.contentHash.length == 64)
        }
        val savedEpub = active.first { it.contentHash == importedEpub.contentHash }
        assertEquals(importedEpub.categoryId, savedEpub.categoryId)
        assertEquals(importedEpub.coverPath, savedEpub.coverPath)
    }

    @Test
    fun fiftyMixedBooksImportOnBackgroundThreadsAndDuplicatesAreSkipped() {
        val files = ArrayList<File>(50)
        for (index in 0 until 50) {
            val prefix = "batch_${index.toString().padStart(2, '0')}"
            val file = when (index % 3) {
                0 -> File(tempFolder.root, "$prefix.epub").also {
                    writeEpub(
                        file = it,
                        title = "批量测试书 $index 长篇小说",
                        author = "批量作者 $index",
                        publisher = "批量出版社",
                        isbn = "978000000%04d".format(index),
                        xhtmlRepeats = 20 + index,
                    )
                }
                1 -> File(tempFolder.root, "$prefix.pdf").also {
                    writePdf(
                        file = it,
                        title = "批量 PDF $index 长篇小说",
                        author = "PDF Author $index",
                        pages = 1 + (index % 7),
                    )
                }
                else -> File(tempFolder.root, "$prefix.txt").also {
                    writeTxt(
                        file = it,
                        title = "批量 TXT $index 长篇小说",
                        author = "TXT 作者 $index",
                        charset = if (index % 2 == 0) Charsets.UTF_8 else Charset.forName("GB18030"),
                        bodyRepeats = 30 + index,
                    )
                }
            }
            files.add(file)
        }

        val testThreadName = Thread.currentThread().name
        val openThreads = java.util.Collections.synchronizedList(ArrayList<String>())
        val sources = files.map { file ->
            BookSource(
                displayName = file.name,
                sizeBytes = file.length(),
                openStream = StreamOpener {
                    openThreads.add(Thread.currentThread().name)
                    FileInputStream(file)
                },
            )
        }

        val firstReport = runBlocking { importer.importSources(sources) }

        assertEquals(50, firstReport.imported.size)
        assertEquals(0, firstReport.failed.size)
        assertEquals(0, firstReport.skipped.size)
        assertEquals(17, firstReport.imported.count { it.format == "EPUB" })
        assertEquals(17, firstReport.imported.count { it.format == "PDF" })
        assertEquals(16, firstReport.imported.count { it.format == "TXT" })
        assertTrue(firstReport.durationMs >= 0L)
        assertTrue(openThreads.isNotEmpty())
        assertTrue(
            "Import streams must not run on the calling thread: $openThreads",
            openThreads.none { it == testThreadName || it.equals("main", ignoreCase = true) },
        )
        assertTrue(
            "Import should run on a coroutine IO worker: $openThreads",
            openThreads.any { it.contains("DefaultDispatcher-worker") },
        )

        val active = database.bookDao().getActiveBooks()
        assertEquals(50, active.size)
        assertEquals(50, database.syncLogDao().getAll().size)

        val slots = firstReport.imported.map { it.shelfSlot }
        assertEquals(listOf(0, 1, 2), slots.map { it.slotIndex }.distinct().sorted())
        assertTrue(firstReport.imported.all { it.categoryId == 1 })
        assertEquals(50, slots.count { it.shelfGroupIndex == 0 })
        assertEquals(20, slots.count { it.slotIndex == 0 })
        assertEquals(20, slots.count { it.slotIndex == 1 })
        assertEquals(10, slots.count { it.slotIndex == 2 })
        assertTrue(slots.all { it.column in 0 until 15 && it.tier in 0 until 15 })
        assertTrue(firstReport.imported.all { it.spineWidthMm in 18..55 })

        val secondReport = runBlocking { importer.importFiles(files) }
        assertEquals(0, secondReport.imported.size)
        assertEquals(0, secondReport.failed.size)
        assertEquals(50, secondReport.skipped.size)
        assertEquals(50, secondReport.duplicateCount)
        assertEquals(0, secondReport.unsupportedCount)
        assertEquals(50, database.bookDao().getActiveBooks().size)
        assertEquals(50, database.syncLogDao().getAll().size)
    }

    @Test
    fun duplicateContentUnsupportedFilesAndBrokenFilesAreIsolated() {
        val valid = File(tempFolder.root, "origin.txt")
        val copy = File(tempFolder.root, "renamed_copy.txt")
        val unsupported = File(tempFolder.root, "notes.bin")
        val brokenEpub = File(tempFolder.root, "broken.epub")
        writeTxt(valid, title = "重复内容书", author = "同一作者", charset = Charsets.UTF_8, bodyRepeats = 40)
        copy.writeBytes(valid.readBytes())
        unsupported.writeText("not a book", Charsets.UTF_8)
        brokenEpub.writeText("this is not a zip archive", Charsets.UTF_8)

        val report = runBlocking {
            importer.importFiles(listOf(valid, copy, unsupported, brokenEpub))
        }

        assertEquals(1, report.imported.size)
        assertEquals("origin.txt", report.imported.single().sourceName)
        assertEquals(1, report.duplicateCount)
        assertEquals(1, report.unsupportedCount)
        assertEquals(1, report.failed.size)
        assertEquals("broken.epub", report.failed.single().sourceName)
        assertEquals(1, database.bookDao().getActiveBooks().size)

        // The failed file hash must not poison later retries once fixed.
        writeEpub(brokenEpub, title = "修复后的书", author = "修复作者", xhtmlRepeats = 10)
        val retry = runBlocking { importer.importFiles(listOf(brokenEpub)) }
        assertEquals(1, retry.imported.size)
        assertEquals(0, retry.failed.size)
        assertEquals(2, database.bookDao().getActiveBooks().size)
    }

    @Test
    fun softDeletedBookContentStillCountsAsDuplicateOnReimport() {
        val valid = File(tempFolder.root, "tombstoned.txt")
        writeTxt(valid, title = "已删除的书", author = "作者", charset = Charsets.UTF_8, bodyRepeats = 40)
        val first = runBlocking { importer.importFiles(listOf(valid)) }
        assertEquals(1, first.imported.size)
        val bookId = first.imported.single().bookId
        val now = 1_700_000_100_000L
        assertTrue(database.bookDao().softDelete(bookId, "test-device", now))
        assertEquals(0, database.bookDao().getActiveBooks().size)

        val second = runBlocking { importer.importFiles(listOf(valid)) }
        assertEquals(0, second.imported.size)
        assertEquals(1, second.duplicateCount)
        assertEquals(1, database.bookDao().getAllIncludingDeleted().size)
    }

    @Test
    fun safIntentsAndUriExtractionCoverSingleMultiAndFolderPickers() {
        val filesIntent = BookImporter.createImportFilesIntent()
        assertEquals(Intent.ACTION_OPEN_DOCUMENT, filesIntent.action)
        assertEquals("*/*", filesIntent.type)
        assertTrue(filesIntent.getBooleanExtra(Intent.EXTRA_ALLOW_MULTIPLE, false))
        assertTrue(filesIntent.hasCategory(Intent.CATEGORY_OPENABLE))
        val mimeTypes = filesIntent.getStringArrayExtra(Intent.EXTRA_MIME_TYPES)
        assertNotNull(mimeTypes)
        assertTrue(mimeTypes!!.contains("application/epub+zip"))
        assertTrue(mimeTypes.contains("application/pdf"))
        assertTrue(mimeTypes.contains("text/plain"))
        assertTrue(filesIntent.flags and Intent.FLAG_GRANT_READ_URI_PERMISSION != 0)

        val folderIntent = BookImporter.createImportFolderIntent()
        assertEquals(Intent.ACTION_OPEN_DOCUMENT_TREE, folderIntent.action)
        assertTrue(folderIntent.flags and Intent.FLAG_GRANT_READ_URI_PERMISSION != 0)
        assertTrue(folderIntent.flags and Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION != 0)

        val single = Intent().setData(Uri.parse("content://docs/ebook.epub"))
        assertEquals(
            listOf(Uri.parse("content://docs/ebook.epub")),
            BookImporter.extractUris(single),
        )

        val multi = Intent().apply {
            clipData = android.content.ClipData.newRawUri(
                "books",
                Uri.parse("content://docs/a.epub"),
            ).apply {
                addItem(android.content.ClipData.Item(Uri.parse("content://docs/b.pdf")))
            }
            data = Uri.parse("content://docs/c.txt")
        }
        val extracted = BookImporter.extractUris(multi)
        assertEquals(3, extracted.size)
        assertEquals(
            setOf(
                Uri.parse("content://docs/a.epub"),
                Uri.parse("content://docs/b.pdf"),
                Uri.parse("content://docs/c.txt"),
            ),
            extracted.toSet(),
        )
        assertTrue(BookImporter.extractUris(null).isEmpty())
    }

    @Test
    fun safTreeResolverRecursivelyScansOnlySupportedEbooks() {
        val treeUri = android.provider.DocumentsContract.buildTreeDocumentUri(
            "com.vplib.test.docs",
            "root",
        )
        val dirMime = android.provider.DocumentsContract.Document.MIME_TYPE_DIR
        val children = mapOf(
            "root" to listOf(
                Triple("dir1", "小说目录", dirMime),
                Triple("doc1", "top.txt", "text/plain"),
                Triple("skip1", "cover.png", "image/png"),
            ),
            "dir1" to listOf(
                Triple("dir2", "sub", dirMime),
                Triple("doc2", "nested.pdf", "application/pdf"),
                Triple("doc3", "nested.epub", "application/epub+zip"),
                Triple("root", "回环目录", dirMime),
            ),
            "dir2" to listOf(
                Triple("doc4", "deep.txt", "text/plain"),
                Triple("skip2", "archive.zip", "application/zip"),
            ),
        )

        val uris = resolveTreeDocumentUris(treeUri) { uri, projection ->
            val segments = uri.pathSegments
            val docIndex = segments.indexOf("document")
            val parentId = if (docIndex >= 0 && docIndex + 1 < segments.size) {
                segments[docIndex + 1]
            } else {
                "root"
            }
            android.database.MatrixCursor(projection).apply {
                children[parentId].orEmpty().forEach { (id, name, mime) ->
                    addRow(arrayOf(id, name, mime))
                }
            }
        }

        val documentIds = uris.map { android.provider.DocumentsContract.getDocumentId(it) }
        assertEquals(listOf("doc4", "doc3", "doc2", "doc1"), documentIds)
        assertTrue(uris.all { it.authority == "com.vplib.test.docs" })

        val scanProgress = ArrayList<Pair<Int, Int>>()
        val streamed = resolveTreeDocumentUris(
            treeUri = treeUri,
            onProgress = { dirs, found -> scanProgress.add(dirs to found) },
            query = { uri, projection ->
                val segments = uri.pathSegments
                val docIndex = segments.indexOf("document")
                val parentId = if (docIndex >= 0 && docIndex + 1 < segments.size) {
                    segments[docIndex + 1]
                } else {
                    "root"
                }
                android.database.MatrixCursor(projection).apply {
                    children[parentId].orEmpty().forEach { (id, name, mime) ->
                        addRow(arrayOf(id, name, mime))
                    }
                }
            },
        )
        assertEquals(documentIds, streamed.map { android.provider.DocumentsContract.getDocumentId(it) })
        assertEquals(0 to 0, scanProgress.first())
        assertEquals(3 to 4, scanProgress.last())
        assertTrue("scan progress must stream intermediate heartbeats", scanProgress.size > 2)
        assertEquals("final heartbeat only once", 1, scanProgress.count { it == (3 to 4) })
        for ((previous, next) in scanProgress.zipWithNext()) {
            assertTrue(next.first >= previous.first && next.second >= previous.second)
        }
    }

    @Test
    fun batchImportStreamsPerFileProgressAndFinalCounts() {
        val valid = File(tempFolder.root, "stream_origin.txt")
        val copy = File(tempFolder.root, "stream_copy.txt")
        val unsupported = File(tempFolder.root, "stream_notes.bin")
        writeTxt(valid, title = "流式导入测试书", author = "作者", charset = Charsets.UTF_8, bodyRepeats = 40)
        copy.writeBytes(valid.readBytes())
        unsupported.writeText("not a book", Charsets.UTF_8)

        val events = ArrayList<ImportProgress>()
        val report = runBlocking {
            importer.importFiles(listOf(valid, copy, unsupported)) { events.add(it) }
        }
        assertEquals(1, report.imported.size)
        assertEquals(2, report.skipped.size)

        val importing = events.filterIsInstance<ImportProgress.Importing>()
        assertEquals(ImportProgress.Importing(0, 3, "stream_origin.txt", 0, 0, 0), importing.first())
        assertEquals(
            listOf("stream_origin.txt", "stream_copy.txt", "stream_notes.bin"),
            importing.mapNotNull { it.currentName },
        )
        val finalEvent = importing.last()
        assertEquals(3, finalEvent.processed)
        assertEquals(3, finalEvent.total)
        assertNull(finalEvent.currentName)
        assertEquals(1, finalEvent.imported)
        assertEquals(2, finalEvent.skipped)
        assertEquals(0, finalEvent.failed)
        for ((previous, next) in importing.zipWithNext()) {
            assertTrue(next.processed >= previous.processed)
        }
    }

    @Test
    fun txtParserHandlesGbkUtf8BomAndFallbackTitle() {
        val parser = TxtMetaParser()
        val gbkBytes = ("书名：TXT 测试书籍\n作者：王小明\n" + "这是正文内容。".repeat(120))
            .toByteArray(Charset.forName("GB18030"))
        val gbkMeta = parser.parse(StreamOpener { gbkBytes.inputStream() }, "fallback")
        assertEquals("TXT 测试书籍", gbkMeta.title)
        assertEquals("王小明", gbkMeta.author)
        assertEquals("zh", gbkMeta.language)
        assertEquals("TXT", gbkMeta.format)
        assertTrue(gbkMeta.pageCount >= 2)

        val bomBytes = byteArrayOf(0xEF.toByte(), 0xBB.toByte(), 0xBF.toByte()) +
            "书名：BOM 书名\n作者：BOM 作者\n正文".toByteArray(Charsets.UTF_8)
        val bomMeta = parser.parse(StreamOpener { bomBytes.inputStream() }, "fallback")
        assertEquals("BOM 书名", bomMeta.title)
        assertEquals("BOM 作者", bomMeta.author)

        val plainBytes = "Just a plain English text.".toByteArray(Charsets.UTF_8)
        val fallbackMeta = parser.parse(StreamOpener { plainBytes.inputStream() }, "fallback")
        assertEquals("fallback", fallbackMeta.title)
        assertEquals("en", fallbackMeta.language)
    }

    @Test
    fun pdfParserHandlesUtf16HexTitleAndDoesNotCountPagesNode() {
        val parser = PdfMetaParser()
        val utf16Hex = "FEFF" + "PDF测试书".toByteArray(Charsets.UTF_16BE)
            .joinToString("") { "%02X".format(it.toInt() and 0xFF) }
        val pdf = """
            %PDF-1.7
            << /Type /Pages /Count 3 /Kids [3 0 R 4 0 R 5 0 R] >>
            << /Type /Page /Parent 2 0 R >>
            << /Type /Page /Parent 2 0 R >>
            << /Type /Page /Parent 2 0 R >>
            << /Title <$utf16Hex> /Author (Li\ Lei) /Lang (zh-CN) >>
        """.trimIndent()
        val meta = parser.parse(pdf.toByteArray(Charsets.UTF_8).inputStream(), "fallback")
        assertEquals("PDF测试书", meta.title)
        assertEquals("Li Lei", meta.author)
        assertEquals("zh-CN", meta.language)
        assertEquals(3, meta.pageCount)
        assertEquals("PDF", meta.format)

        val missingTitle = parser.parse("%PDF-1.4\n/Type /Page\n".toByteArray().inputStream(), "fallback")
        assertEquals("fallback", missingTitle.title)
        assertEquals(1, missingTitle.pageCount)
    }

    @Test
    fun spineSizingStaysWithinVisualContractAndSlotAllocatorExpands() {
        assertEquals(18, SpineSizing.widthMm(1, 1024L))
        assertEquals(55, SpineSizing.widthMm(2000, 128L * 1024 * 1024))
        val mid = SpineSizing.widthMm(400, 8L * 1024 * 1024)
        assertTrue("mid spine width=$mid", mid in 19..54)
        for (pages in listOf(1, 10, 100, 500, 1000)) {
            for (size in listOf(0L, 10_000L, 5_000_000L, 500_000_000L)) {
                assertTrue(SpineSizing.widthMm(pages, size) in 18..55)
                assertTrue(SpineSizing.heightMm("abcdef0123456789", pages) in 180..240)
            }
        }

        val lastOrdinalOfGroup = ShelfSlotAllocator.SLOTS_PER_GROUP * ShelfSlotAllocator.BOOKS_PER_CELL - 1
        val allocator = ShelfSlotAllocator(mapOf(1 to 0, 13 to lastOrdinalOfGroup))
        val first = allocator.allocate(1)
        assertEquals(0, first.slotIndex)
        assertEquals(0, first.shelfGroupIndex)
        assertEquals(0, first.column)
        assertEquals(0, first.tier)
        val overflow = allocator.allocate(13)
        assertEquals(224, overflow.slotIndex)
        assertEquals(0, overflow.shelfGroupIndex)
        assertEquals(14, overflow.column)
        assertEquals(14, overflow.tier)
        val nextShelf = allocator.allocate(13)
        assertEquals(0, nextShelf.slotIndex)
        assertEquals(1, nextShelf.shelfGroupIndex)
        assertEquals(0, nextShelf.column)
        assertEquals(0, nextShelf.tier)
        assertEquals(1, allocator.nextOrdinal(1))
        assertEquals(lastOrdinalOfGroup + 2, allocator.nextOrdinal(13))
    }

    @Test
    fun formatDetectionHelpersCoverAllFormats() {
        assertEquals(EbookFormat.EPUB, EbookFormat.detect("Book.EPUB"))
        assertEquals(EbookFormat.PDF, EbookFormat.detect("book.pdf"))
        assertEquals(EbookFormat.TXT, EbookFormat.detect("book.TXT"))
        assertEquals(EbookFormat.EPUB, EbookFormat.detect("download", "application/epub+zip"))
        assertEquals(EbookFormat.PDF, EbookFormat.detect("download", "application/pdf"))
        assertEquals(EbookFormat.TXT, EbookFormat.detect("download", "text/plain; charset=utf-8"))
        assertNull(EbookFormat.detect("notes.bin", "application/octet-stream"))
    }

    private fun writeEpub(
        file: File,
        title: String,
        author: String,
        publisher: String = "测试出版社",
        isbn: String = "9780000000000",
        xhtmlRepeats: Int = 300,
    ) {
        val containerXml = """
            <?xml version="1.0" encoding="UTF-8"?>
            <container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
              <rootfiles>
                <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
              </rootfiles>
            </container>
        """.trimIndent()
        val opf = """
            <?xml version="1.0" encoding="UTF-8"?>
            <package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="book-id">
              <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
                <dc:identifier id="book-id">$isbn</dc:identifier>
                <dc:title>$title</dc:title>
                <dc:creator>$author</dc:creator>
                <dc:publisher>$publisher</dc:publisher>
                <dc:language>zh-CN</dc:language>
                <dc:description>这是一段测试简介。</dc:description>
                <meta property="dcterms:modified">2026-01-01T00:00:00Z</meta>
              </metadata>
              <manifest>
                <item id="cover" href="images/cover.png" media-type="image/png" properties="cover-image"/>
                <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
                <item id="c1" href="text/chapter1.xhtml" media-type="application/xhtml+xml"/>
                <item id="c2" href="text/chapter2.xhtml" media-type="application/xhtml+xml"/>
              </manifest>
              <spine>
                <itemref idref="nav" linear="no"/>
                <itemref idref="c1"/>
                <itemref idref="c2"/>
              </spine>
            </package>
        """.trimIndent()
        val chapter = """
            <?xml version="1.0" encoding="UTF-8"?>
            <html xmlns="http://www.w3.org/1999/xhtml">
              <head><title>Chapter</title><style>p { color: red; }</style></head>
              <body><p>${"这是正文内容。".repeat(xhtmlRepeats)}</p></body>
            </html>
        """.trimIndent()

        ZipOutputStream(FileOutputStream(file)).use { zip ->
            fun put(name: String, bytes: ByteArray) {
                zip.putNextEntry(ZipEntry(name))
                zip.write(bytes)
                zip.closeEntry()
            }
            put("mimetype", "application/epub+zip".toByteArray(Charsets.US_ASCII))
            put("META-INF/container.xml", containerXml.toByteArray(Charsets.UTF_8))
            put("OEBPS/content.opf", opf.toByteArray(Charsets.UTF_8))
            put("OEBPS/images/cover.png", Base64.getDecoder().decode(TINY_PNG_BASE64))
            put("OEBPS/nav.xhtml", "<html><body><p>目录</p></body></html>".toByteArray(Charsets.UTF_8))
            put("OEBPS/text/chapter1.xhtml", chapter.toByteArray(Charsets.UTF_8))
            put("OEBPS/text/chapter2.xhtml", chapter.toByteArray(Charsets.UTF_8))
        }
    }

    private fun writePdf(file: File, title: String, author: String, pages: Int) {
        val builder = StringBuilder()
        builder.append("%PDF-1.7\n")
        builder.append("1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n")
        builder.append("2 0 obj << /Type /Pages /Count $pages >> endobj\n")
        repeat(pages) { index ->
            builder.append("<< /Type /Page /Parent 2 0 R /Contents ${index + 3} 0 R >>\n")
        }
        builder.append(
            "<< /Title ($title) /Author ($author) /Subject (测试简介) /Lang (zh-CN) >>\n",
        )
        builder.append("%%EOF\n")
        file.writeBytes(builder.toString().toByteArray(Charsets.UTF_8))
    }

    private fun writeTxt(
        file: File,
        title: String,
        author: String,
        charset: Charset,
        bodyRepeats: Int,
    ) {
        val text = "书名：$title\n作者：$author\n" + "这是正文内容。".repeat(bodyRepeats)
        file.writeBytes(text.toByteArray(charset))
    }

    companion object {
        // Valid 1x1 transparent PNG.
        private const val TINY_PNG_BASE64 =
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg=="
    }
}
