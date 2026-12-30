package com.vplib.data.db

import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.msgpack.core.MessagePack
import org.msgpack.value.Value
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/**
 * Verifies T16 in an in-memory Room database: every insert/update/soft-delete
 * leaves the original row intact (logical delete) and appends one deterministic
 * MessagePack incremental sync_log entry.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AppDatabaseTest {
    private lateinit var db: AppDatabase
    private val localDevice = "local-test-device"

    @Before
    fun setUp() {
        db = AppDatabase.buildInMemory(ApplicationProvider.getApplicationContext())
    }

    @After
    fun tearDown() {
        db.close()
    }

    @Test
    fun bookCrudSoftDeleteAndMessagePackLogs() {
        val books = db.bookDao()
        val logs = db.syncLogDao()
        val original = BookEntity(
            bookId = 42L,
            title = "虚拟3D个人图书馆",
            author = "测试作者",
            categoryId = 13,
            zone = "D",
            categoryColorHex = "#7C3AED",
            spineWidthMm = 28,
            spineHeightMm = 210,
            progress = 42.0,
            chapterIndex = 3,
            charOffset = 1024,
            status = "READING",
            isPinned = true,
            contentHash = "abc123",
            sourceDevice = "seed-device",
            coverPath = null,
            importedAt = 0L,
            updatedAt = 0L,
        )

        assertTrue(books.insert(original, localDevice, 1_000L))
        val inserted = books.getById(42L)
        assertNotNull(inserted)
        assertEquals(1_000L, inserted!!.importedAt)
        assertEquals(1_000L, inserted.updatedAt)
        assertEquals(1L, inserted.syncVersion)
        assertFalse(inserted.isDeleted)
        assertNull(inserted.deletedAt)
        assertEquals(1, logs.count())

        val insertLog = logs.getForEntity(SyncPayloadCodec.ENTITY_BOOK, "42").single()
        assertEquals(SyncPayloadCodec.ENTITY_BOOK, insertLog.entityType)
        assertEquals("42", insertLog.entityId)
        assertEquals(SyncPayloadCodec.OPERATION_UPSERT, insertLog.operation)
        assertEquals(localDevice, insertLog.deviceId)
        assertEquals(1_000L, insertLog.createdAt)
        assertFalse(insertLog.synced)
        assertEquals(
            SyncPayloadCodec.encodeBook(
                SyncPayloadCodec.OPERATION_UPSERT,
                inserted,
                localDevice,
                1_000L,
            ).toList(),
            insertLog.payloadMsgpack.toList(),
        )
        val insertPayload = decodeMap(insertLog.payloadMsgpack)
        assertEquals("book", insertPayload["entity_type"])
        assertEquals("42", insertPayload["entity_id"])
        assertEquals("UPSERT", insertPayload["operation"])
        assertEquals(localDevice, insertPayload["device_id"])
        assertEquals(1_000L, insertPayload["updated_at"])
        assertEquals(1_000L, insertPayload["logged_at"])
        assertEquals(false, insertPayload["is_deleted"])
        val insertedRecord = insertPayload.record()
        assertEquals(42L, insertedRecord["book_id"])
        assertEquals("虚拟3D个人图书馆", insertedRecord["title"])
        assertEquals(13, (insertedRecord["category_id"] as Long).toInt())
        assertEquals(42.0, insertedRecord["progress"] as Double, 0.0)
        assertEquals(3, (insertedRecord["chapter_index"] as Long).toInt())
        assertEquals(1024, (insertedRecord["char_offset"] as Long).toInt())
        assertEquals(28, (insertedRecord["spine_width_mm"] as Long).toInt())
        assertEquals(false, insertedRecord["is_deleted"])
        assertNull(insertedRecord["deleted_at"])
        assertEquals(1L, insertedRecord["sync_version"])
        assertTrue(insertedRecord["is_pinned"] as Boolean)

        // Duplicate insert is rejected without adding another journal entry.
        assertFalse(books.insert(original.copy(title = "重复"), localDevice, 1_500L))
        assertEquals(1, logs.count())

        val edited = inserted.copy(
            title = "修订书名",
            progress = 55.5,
            chapterIndex = 4,
            charOffset = 2048,
            status = "READING",
        )
        assertTrue(books.update(edited, localDevice, 2_000L))
        val updated = books.getById(42L)!!
        assertEquals("修订书名", updated.title)
        assertEquals(55.5, updated.progress, 0.0)
        assertEquals(4, updated.chapterIndex)
        assertEquals(2048, updated.charOffset)
        assertEquals(1_000L, updated.importedAt)
        assertEquals(2_000L, updated.updatedAt)
        assertEquals(2L, updated.syncVersion)
        assertEquals(2, logs.count())
        val updateLog = logs.getAll().last()
        assertEquals(SyncPayloadCodec.OPERATION_UPSERT, updateLog.operation)
        val updatePayload = decodeMap(updateLog.payloadMsgpack)
        assertEquals(2_000L, updatePayload["updated_at"])
        assertEquals(2_000L, updatePayload["logged_at"])
        assertEquals(false, updatePayload["is_deleted"])
        val updateRecord = updatePayload.record()
        assertEquals("修订书名", updateRecord["title"])
        assertEquals(55.5, updateRecord["progress"] as Double, 0.0)
        assertEquals(2L, updateRecord["sync_version"])

        // Soft delete keeps the row and writes a TOMBSTONE entry.
        assertTrue(books.softDelete(42L, localDevice, 3_000L))
        val deleted = books.getById(42L)
        assertNotNull(deleted)
        assertTrue(deleted!!.isDeleted)
        assertEquals(3_000L, deleted.deletedAt)
        assertEquals(3_000L, deleted.updatedAt)
        assertEquals(3L, deleted.syncVersion)
        assertTrue(books.getActiveBooks().isEmpty())
        assertEquals(listOf(42L), books.getAllIncludingDeleted().map { it.bookId })
        assertEquals(3, logs.count())

        val deleteLog = logs.getAll().last()
        assertEquals(SyncPayloadCodec.OPERATION_TOMBSTONE, deleteLog.operation)
        val deletePayload = decodeMap(deleteLog.payloadMsgpack)
        assertEquals("TOMBSTONE", deletePayload["operation"])
        assertEquals(true, deletePayload["is_deleted"])
        assertEquals(3_000L, deletePayload["updated_at"])
        val deleteRecord = deletePayload.record()
        assertEquals(42L, deleteRecord["book_id"])
        assertEquals("修订书名", deleteRecord["title"])
        assertEquals(true, deleteRecord["is_deleted"])
        assertEquals(3_000L, deleteRecord["deleted_at"])
        assertEquals(3L, deleteRecord["sync_version"])

        // Repeating delete/update on a tombstone is a no-op and logs nothing.
        assertFalse(books.softDelete(42L, localDevice, 3_100L))
        assertFalse(books.update(edited, localDevice, 3_200L))
        assertEquals(3, logs.count())
        assertTrue(books.getAllIncludingDeleted().single().isDeleted)

        val allLogs = logs.getAll()
        assertEquals(3, logs.getPending().size)
        assertEquals(2, logs.markSynced(allLogs.take(2).map { it.logId }))
        assertEquals(1, logs.getPending().size)
        assertEquals(allLogs.last().logId, logs.getPending().single().logId)
        assertEquals(allLogs.map { it.logId }, logs.getAll().map { it.logId })
    }

    @Test
    fun bookmarkAndNoteCrudGenerateIncrementalLogs() {
        val books = db.bookDao()
        val bookmarks = db.bookmarkDao()
        val notes = db.noteDao()
        val logs = db.syncLogDao()
        assertTrue(
            books.insert(
                BookEntity(
                    bookId = 7L,
                    title = "阅读测试",
                    categoryId = 1,
                    importedAt = 0L,
                    updatedAt = 0L,
                ),
                localDevice,
                500L,
            ),
        )
        assertEquals(1, logs.count())

        val bookmark = BookmarkEntity(
            bookmarkId = "bookmark-uuid-1",
            bookId = 7L,
            chapterIndex = 2,
            charOffset = 300,
            excerpt = "摘录片段",
            createdAt = 0L,
            updatedAt = 0L,
        )
        assertTrue(bookmarks.insert(bookmark, localDevice, 1_100L))
        val insertedBookmark = bookmarks.getById("bookmark-uuid-1")!!
        assertEquals(1_100L, insertedBookmark.createdAt)
        assertEquals(1_100L, insertedBookmark.updatedAt)
        assertEquals(1L, insertedBookmark.syncVersion)
        assertTrue(bookmarks.update(bookmark.copy(excerpt = "更新摘录"), localDevice, 1_200L))
        val updatedBookmark = bookmarks.getById("bookmark-uuid-1")!!
        assertEquals("更新摘录", updatedBookmark.excerpt)
        assertEquals(1_100L, updatedBookmark.createdAt)
        assertEquals(1_200L, updatedBookmark.updatedAt)
        assertEquals(2L, updatedBookmark.syncVersion)
        assertTrue(bookmarks.softDelete("bookmark-uuid-1", localDevice, 1_300L))
        val deletedBookmark = bookmarks.getById("bookmark-uuid-1")!!
        assertTrue(deletedBookmark.isDeleted)
        assertEquals(1_300L, deletedBookmark.deletedAt)
        assertEquals(3L, deletedBookmark.syncVersion)
        assertTrue(bookmarks.getActiveForBook(7L).isEmpty())
        assertEquals(1, bookmarks.getAllIncludingDeleted().size)
        assertFalse(bookmarks.softDelete("bookmark-uuid-1", localDevice, 1_400L))

        val bookmarkLogs = logs.getForEntity(SyncPayloadCodec.ENTITY_BOOKMARK, "bookmark-uuid-1")
        assertEquals(3, bookmarkLogs.size)
        assertEquals(
            listOf("UPSERT", "UPSERT", "TOMBSTONE"),
            bookmarkLogs.map { it.operation },
        )
        val bookmarkInsertRecord = decodeMap(bookmarkLogs[0].payloadMsgpack).record()
        assertEquals("bookmark-uuid-1", bookmarkInsertRecord["bookmark_id"])
        assertEquals(7L, bookmarkInsertRecord["book_id"])
        assertEquals(2, (bookmarkInsertRecord["chapter_index"] as Long).toInt())
        assertEquals(300, (bookmarkInsertRecord["char_offset"] as Long).toInt())
        assertEquals("摘录片段", bookmarkInsertRecord["excerpt"])
        assertEquals(false, bookmarkInsertRecord["is_deleted"])
        val bookmarkDeleteRecord = decodeMap(bookmarkLogs[2].payloadMsgpack).record()
        assertEquals(true, bookmarkDeleteRecord["is_deleted"])
        assertEquals(1_300L, bookmarkDeleteRecord["deleted_at"])
        assertEquals(3L, bookmarkDeleteRecord["sync_version"])

        val note = NoteEntity(
            noteId = "note-uuid-1",
            bookId = 7L,
            chapterIndex = 3,
            startCharOffset = 10,
            endCharOffset = 25,
            styleType = "HIGHLIGHT",
            selectedText = "重点句子",
            noteText = "我的想法",
            createdAt = 0L,
            updatedAt = 0L,
        )
        assertTrue(notes.insert(note, localDevice, 2_100L))
        val insertedNote = notes.getById("note-uuid-1")!!
        assertEquals(2_100L, insertedNote.createdAt)
        assertEquals(2_100L, insertedNote.updatedAt)
        assertEquals(1L, insertedNote.syncVersion)
        assertTrue(
            notes.update(
                note.copy(styleType = "UNDERLINE", noteText = "补充笔记"),
                localDevice,
                2_200L,
            ),
        )
        val updatedNote = notes.getById("note-uuid-1")!!
        assertEquals("UNDERLINE", updatedNote.styleType)
        assertEquals("补充笔记", updatedNote.noteText)
        assertEquals(2_100L, updatedNote.createdAt)
        assertEquals(2L, updatedNote.syncVersion)
        assertTrue(notes.softDelete("note-uuid-1", localDevice, 2_300L))
        val deletedNote = notes.getById("note-uuid-1")!!
        assertTrue(deletedNote.isDeleted)
        assertEquals(2_300L, deletedNote.deletedAt)
        assertEquals(3L, deletedNote.syncVersion)
        assertTrue(notes.getActiveForBook(7L).isEmpty())
        assertEquals(1, notes.getAllIncludingDeleted().size)
        assertFalse(notes.softDelete("note-uuid-1", localDevice, 2_400L))

        val noteLogs = logs.getForEntity(SyncPayloadCodec.ENTITY_NOTE, "note-uuid-1")
        assertEquals(3, noteLogs.size)
        assertEquals(listOf("UPSERT", "UPSERT", "TOMBSTONE"), noteLogs.map { it.operation })
        val noteInsertRecord = decodeMap(noteLogs[0].payloadMsgpack).record()
        assertEquals("note-uuid-1", noteInsertRecord["note_id"])
        assertEquals(7L, noteInsertRecord["book_id"])
        assertEquals(3, (noteInsertRecord["chapter_index"] as Long).toInt())
        assertEquals(10, (noteInsertRecord["start_char_offset"] as Long).toInt())
        assertEquals(25, (noteInsertRecord["end_char_offset"] as Long).toInt())
        assertEquals("HIGHLIGHT", noteInsertRecord["style_type"])
        assertEquals("重点句子", noteInsertRecord["selected_text"])
        assertEquals("我的想法", noteInsertRecord["note_text"])
        val noteUpdateRecord = decodeMap(noteLogs[1].payloadMsgpack).record()
        assertEquals("UNDERLINE", noteUpdateRecord["style_type"])
        assertEquals("补充笔记", noteUpdateRecord["note_text"])
        assertEquals(2L, noteUpdateRecord["sync_version"])
        val noteDeleteRecord = decodeMap(noteLogs[2].payloadMsgpack).record()
        assertEquals(true, noteDeleteRecord["is_deleted"])
        assertEquals(2_300L, noteDeleteRecord["deleted_at"])
        assertEquals(3L, noteDeleteRecord["sync_version"])

        assertEquals(7, logs.count())
    }

    @Test
    fun deviceCrudAndLogQueriesRemainAppendOnly() {
        val devices = db.deviceDao()
        val logs = db.syncLogDao()
        val device = DeviceEntity(
            deviceId = "peer-device-1",
            deviceName = "OnePlus 7 Pro",
            deviceType = "ANDROID",
            ipAddress = "192.168.1.20",
            port = 4433,
            certFp = "cert-fingerprint",
            trusted = true,
            lastSeenAt = 0L,
            updatedAt = 0L,
        )
        assertTrue(devices.insert(device, localDevice, 5_000L))
        val inserted = devices.getById("peer-device-1")!!
        assertEquals(5_000L, inserted.updatedAt)
        assertFalse(inserted.isDeleted)
        assertTrue(devices.update(device.copy(deviceName = "重命名设备"), localDevice, 5_100L))
        val updated = devices.getById("peer-device-1")!!
        assertEquals("重命名设备", updated.deviceName)
        assertEquals(5_100L, updated.updatedAt)
        assertTrue(devices.softDelete("peer-device-1", localDevice, 5_200L))
        val deleted = devices.getById("peer-device-1")!!
        assertTrue(deleted.isDeleted)
        assertEquals(5_200L, deleted.deletedAt)
        assertTrue(devices.getActiveDevices().isEmpty())
        assertEquals(1, devices.getAllIncludingDeleted().size)
        assertFalse(devices.insert(device, localDevice, 5_300L))
        assertFalse(devices.softDelete("peer-device-1", localDevice, 5_400L))

        val deviceLogs = logs.getForEntity(SyncPayloadCodec.ENTITY_DEVICE, "peer-device-1")
        assertEquals(3, deviceLogs.size)
        assertEquals(
            listOf("UPSERT", "UPSERT", "TOMBSTONE"),
            deviceLogs.map { it.operation },
        )
        val insertPayload = decodeMap(deviceLogs[0].payloadMsgpack)
        assertEquals("device", insertPayload["entity_type"])
        val insertRecord = insertPayload.record()
        assertEquals("peer-device-1", insertRecord["device_id"])
        assertEquals("OnePlus 7 Pro", insertRecord["device_name"])
        assertEquals(4433, (insertRecord["port"] as Long).toInt())
        assertEquals(true, insertRecord["trusted"])
        assertEquals(false, insertRecord["is_deleted"])
        val deleteRecord = decodeMap(deviceLogs[2].payloadMsgpack).record()
        assertEquals(true, deleteRecord["is_deleted"])
        assertEquals(5_200L, deleteRecord["deleted_at"])
        assertEquals(5_200L, decodeMap(deviceLogs[2].payloadMsgpack)["updated_at"])

        assertEquals(3, logs.count())
        val ids = logs.getAll().map { it.logId }
        assertTrue(ids.all { it > 0L })
        assertEquals(ids.sorted(), ids)
        assertEquals(3, logs.markSynced(ids))
        assertTrue(logs.getPending().isEmpty())
        assertEquals(3, logs.getAll().size)
    }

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
