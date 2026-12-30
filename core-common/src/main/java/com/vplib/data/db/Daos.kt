package com.vplib.data.db

import androidx.room.Dao
import androidx.room.Insert
import androidx.room.OnConflictStrategy
import androidx.room.Query
import androidx.room.Transaction
import androidx.room.Update

private fun syncLogRow(
    entityType: String,
    entityId: String,
    operation: String,
    payload: ByteArray,
    deviceId: String,
    now: Long,
): SyncLogEntity = SyncLogEntity(
    entityType = entityType,
    entityId = entityId,
    operation = operation,
    payloadMsgpack = payload,
    deviceId = deviceId,
    createdAt = now,
)

/**
 * Book DAO. There is intentionally no physical DELETE method: softDelete()
 * marks is_deleted=1 and appends a TOMBSTONE sync_log row in one transaction.
 */
@Dao
abstract class BookDao {
    @Query("SELECT * FROM books WHERE book_id = :bookId LIMIT 1")
    abstract fun getById(bookId: Long): BookEntity?

    @Query("SELECT * FROM books WHERE is_deleted = 0 ORDER BY imported_at DESC, book_id ASC")
    abstract fun getActiveBooks(): List<BookEntity>

    @Query("SELECT * FROM books ORDER BY book_id ASC")
    abstract fun getAllIncludingDeleted(): List<BookEntity>

    @Insert(onConflict = OnConflictStrategy.ABORT)
    protected abstract fun insertRaw(book: BookEntity)

    @Update
    protected abstract fun updateRaw(book: BookEntity)

    @Insert(onConflict = OnConflictStrategy.ABORT)
    protected abstract fun insertLogRaw(log: SyncLogEntity): Long

    @Query(
        "UPDATE books SET is_deleted = 1, deleted_at = :now, updated_at = :now, " +
            "sync_version = sync_version + 1 WHERE book_id = :bookId AND is_deleted = 0",
    )
    protected abstract fun softDeleteRaw(bookId: Long, now: Long): Int

    @Transaction
    open fun insert(book: BookEntity, deviceId: String, now: Long): Boolean {
        if (getById(book.bookId) != null) return false
        val saved = book.copy(
            importedAt = if (book.importedAt <= 0L) now else book.importedAt,
            updatedAt = now,
            isDeleted = false,
            deletedAt = null,
            syncVersion = maxOf(book.syncVersion, 1L),
        )
        insertRaw(saved)
        insertLogRaw(
            syncLogRow(
                entityType = SyncPayloadCodec.ENTITY_BOOK,
                entityId = saved.bookId.toString(),
                operation = SyncPayloadCodec.OPERATION_UPSERT,
                payload = SyncPayloadCodec.encodeBook(
                    SyncPayloadCodec.OPERATION_UPSERT,
                    saved,
                    deviceId,
                    now,
                ),
                deviceId = deviceId,
                now = now,
            ),
        )
        return true
    }

    @Transaction
    open fun update(book: BookEntity, deviceId: String, now: Long): Boolean {
        val existing = getById(book.bookId) ?: return false
        if (existing.isDeleted) return false
        val updated = book.copy(
            importedAt = existing.importedAt,
            updatedAt = now,
            isDeleted = false,
            deletedAt = null,
            syncVersion = existing.syncVersion + 1L,
        )
        updateRaw(updated)
        insertLogRaw(
            syncLogRow(
                entityType = SyncPayloadCodec.ENTITY_BOOK,
                entityId = updated.bookId.toString(),
                operation = SyncPayloadCodec.OPERATION_UPSERT,
                payload = SyncPayloadCodec.encodeBook(
                    SyncPayloadCodec.OPERATION_UPSERT,
                    updated,
                    deviceId,
                    now,
                ),
                deviceId = deviceId,
                now = now,
            ),
        )
        return true
    }

    /** Logical delete only: keeps the row and writes a tombstone sync log. */
    @Transaction
    open fun softDelete(bookId: Long, deviceId: String, now: Long): Boolean {
        val existing = getById(bookId) ?: return false
        if (existing.isDeleted) return false
        if (softDeleteRaw(bookId, now) <= 0) return false
        val deleted = existing.copy(
            isDeleted = true,
            deletedAt = now,
            updatedAt = now,
            syncVersion = existing.syncVersion + 1L,
        )
        insertLogRaw(
            syncLogRow(
                entityType = SyncPayloadCodec.ENTITY_BOOK,
                entityId = bookId.toString(),
                operation = SyncPayloadCodec.OPERATION_TOMBSTONE,
                payload = SyncPayloadCodec.encodeBook(
                    SyncPayloadCodec.OPERATION_TOMBSTONE,
                    deleted,
                    deviceId,
                    now,
                ),
                deviceId = deviceId,
                now = now,
            ),
        )
        return true
    }
}

/** Bookmark DAO with mandatory soft delete + tombstone logging. */
@Dao
abstract class BookmarkDao {
    @Query("SELECT * FROM bookmarks WHERE bookmark_id = :bookmarkId LIMIT 1")
    abstract fun getById(bookmarkId: String): BookmarkEntity?

    @Query(
        "SELECT * FROM bookmarks WHERE book_id = :bookId AND is_deleted = 0 " +
            "ORDER BY chapter_index ASC, char_offset ASC, bookmark_id ASC",
    )
    abstract fun getActiveForBook(bookId: Long): List<BookmarkEntity>

    @Query("SELECT * FROM bookmarks ORDER BY bookmark_id ASC")
    abstract fun getAllIncludingDeleted(): List<BookmarkEntity>

    @Insert(onConflict = OnConflictStrategy.ABORT)
    protected abstract fun insertRaw(bookmark: BookmarkEntity)

    @Update
    protected abstract fun updateRaw(bookmark: BookmarkEntity)

    @Insert(onConflict = OnConflictStrategy.ABORT)
    protected abstract fun insertLogRaw(log: SyncLogEntity): Long

    @Query(
        "UPDATE bookmarks SET is_deleted = 1, deleted_at = :now, updated_at = :now, " +
            "sync_version = sync_version + 1 WHERE bookmark_id = :bookmarkId AND is_deleted = 0",
    )
    protected abstract fun softDeleteRaw(bookmarkId: String, now: Long): Int

    @Transaction
    open fun insert(bookmark: BookmarkEntity, deviceId: String, now: Long): Boolean {
        if (getById(bookmark.bookmarkId) != null) return false
        val saved = bookmark.copy(
            createdAt = if (bookmark.createdAt <= 0L) now else bookmark.createdAt,
            updatedAt = now,
            isDeleted = false,
            deletedAt = null,
            syncVersion = maxOf(bookmark.syncVersion, 1L),
        )
        insertRaw(saved)
        insertLogRaw(
            syncLogRow(
                entityType = SyncPayloadCodec.ENTITY_BOOKMARK,
                entityId = saved.bookmarkId,
                operation = SyncPayloadCodec.OPERATION_UPSERT,
                payload = SyncPayloadCodec.encodeBookmark(
                    SyncPayloadCodec.OPERATION_UPSERT,
                    saved,
                    deviceId,
                    now,
                ),
                deviceId = deviceId,
                now = now,
            ),
        )
        return true
    }

    @Transaction
    open fun update(bookmark: BookmarkEntity, deviceId: String, now: Long): Boolean {
        val existing = getById(bookmark.bookmarkId) ?: return false
        if (existing.isDeleted) return false
        val updated = bookmark.copy(
            createdAt = existing.createdAt,
            updatedAt = now,
            isDeleted = false,
            deletedAt = null,
            syncVersion = existing.syncVersion + 1L,
        )
        updateRaw(updated)
        insertLogRaw(
            syncLogRow(
                entityType = SyncPayloadCodec.ENTITY_BOOKMARK,
                entityId = updated.bookmarkId,
                operation = SyncPayloadCodec.OPERATION_UPSERT,
                payload = SyncPayloadCodec.encodeBookmark(
                    SyncPayloadCodec.OPERATION_UPSERT,
                    updated,
                    deviceId,
                    now,
                ),
                deviceId = deviceId,
                now = now,
            ),
        )
        return true
    }

    @Transaction
    open fun softDelete(bookmarkId: String, deviceId: String, now: Long): Boolean {
        val existing = getById(bookmarkId) ?: return false
        if (existing.isDeleted) return false
        if (softDeleteRaw(bookmarkId, now) <= 0) return false
        val deleted = existing.copy(
            isDeleted = true,
            deletedAt = now,
            updatedAt = now,
            syncVersion = existing.syncVersion + 1L,
        )
        insertLogRaw(
            syncLogRow(
                entityType = SyncPayloadCodec.ENTITY_BOOKMARK,
                entityId = bookmarkId,
                operation = SyncPayloadCodec.OPERATION_TOMBSTONE,
                payload = SyncPayloadCodec.encodeBookmark(
                    SyncPayloadCodec.OPERATION_TOMBSTONE,
                    deleted,
                    deviceId,
                    now,
                ),
                deviceId = deviceId,
                now = now,
            ),
        )
        return true
    }
}

/** Notes/highlights DAO with mandatory soft delete + tombstone logging. */
@Dao
abstract class NoteDao {
    @Query("SELECT * FROM notes WHERE note_id = :noteId LIMIT 1")
    abstract fun getById(noteId: String): NoteEntity?

    @Query(
        "SELECT * FROM notes WHERE book_id = :bookId AND is_deleted = 0 " +
            "ORDER BY chapter_index ASC, start_char_offset ASC, note_id ASC",
    )
    abstract fun getActiveForBook(bookId: Long): List<NoteEntity>

    @Query("SELECT * FROM notes ORDER BY note_id ASC")
    abstract fun getAllIncludingDeleted(): List<NoteEntity>

    @Insert(onConflict = OnConflictStrategy.ABORT)
    protected abstract fun insertRaw(note: NoteEntity)

    @Update
    protected abstract fun updateRaw(note: NoteEntity)

    @Insert(onConflict = OnConflictStrategy.ABORT)
    protected abstract fun insertLogRaw(log: SyncLogEntity): Long

    @Query(
        "UPDATE notes SET is_deleted = 1, deleted_at = :now, updated_at = :now, " +
            "sync_version = sync_version + 1 WHERE note_id = :noteId AND is_deleted = 0",
    )
    protected abstract fun softDeleteRaw(noteId: String, now: Long): Int

    @Transaction
    open fun insert(note: NoteEntity, deviceId: String, now: Long): Boolean {
        if (getById(note.noteId) != null) return false
        val saved = note.copy(
            createdAt = if (note.createdAt <= 0L) now else note.createdAt,
            updatedAt = now,
            isDeleted = false,
            deletedAt = null,
            syncVersion = maxOf(note.syncVersion, 1L),
        )
        insertRaw(saved)
        insertLogRaw(
            syncLogRow(
                entityType = SyncPayloadCodec.ENTITY_NOTE,
                entityId = saved.noteId,
                operation = SyncPayloadCodec.OPERATION_UPSERT,
                payload = SyncPayloadCodec.encodeNote(
                    SyncPayloadCodec.OPERATION_UPSERT,
                    saved,
                    deviceId,
                    now,
                ),
                deviceId = deviceId,
                now = now,
            ),
        )
        return true
    }

    @Transaction
    open fun update(note: NoteEntity, deviceId: String, now: Long): Boolean {
        val existing = getById(note.noteId) ?: return false
        if (existing.isDeleted) return false
        val updated = note.copy(
            createdAt = existing.createdAt,
            updatedAt = now,
            isDeleted = false,
            deletedAt = null,
            syncVersion = existing.syncVersion + 1L,
        )
        updateRaw(updated)
        insertLogRaw(
            syncLogRow(
                entityType = SyncPayloadCodec.ENTITY_NOTE,
                entityId = updated.noteId,
                operation = SyncPayloadCodec.OPERATION_UPSERT,
                payload = SyncPayloadCodec.encodeNote(
                    SyncPayloadCodec.OPERATION_UPSERT,
                    updated,
                    deviceId,
                    now,
                ),
                deviceId = deviceId,
                now = now,
            ),
        )
        return true
    }

    @Transaction
    open fun softDelete(noteId: String, deviceId: String, now: Long): Boolean {
        val existing = getById(noteId) ?: return false
        if (existing.isDeleted) return false
        if (softDeleteRaw(noteId, now) <= 0) return false
        val deleted = existing.copy(
            isDeleted = true,
            deletedAt = now,
            updatedAt = now,
            syncVersion = existing.syncVersion + 1L,
        )
        insertLogRaw(
            syncLogRow(
                entityType = SyncPayloadCodec.ENTITY_NOTE,
                entityId = noteId,
                operation = SyncPayloadCodec.OPERATION_TOMBSTONE,
                payload = SyncPayloadCodec.encodeNote(
                    SyncPayloadCodec.OPERATION_TOMBSTONE,
                    deleted,
                    deviceId,
                    now,
                ),
                deviceId = deviceId,
                now = now,
            ),
        )
        return true
    }
}

/** Paired device DAO with mandatory soft delete + tombstone logging. */
@Dao
abstract class DeviceDao {
    @Query("SELECT * FROM devices WHERE device_id = :deviceId LIMIT 1")
    abstract fun getById(deviceId: String): DeviceEntity?

    @Query("SELECT * FROM devices WHERE is_deleted = 0 ORDER BY device_name ASC, device_id ASC")
    abstract fun getActiveDevices(): List<DeviceEntity>

    @Query("SELECT * FROM devices ORDER BY device_id ASC")
    abstract fun getAllIncludingDeleted(): List<DeviceEntity>

    @Insert(onConflict = OnConflictStrategy.ABORT)
    protected abstract fun insertRaw(device: DeviceEntity)

    @Update
    protected abstract fun updateRaw(device: DeviceEntity)

    @Insert(onConflict = OnConflictStrategy.ABORT)
    protected abstract fun insertLogRaw(log: SyncLogEntity): Long

    @Query(
        "UPDATE devices SET is_deleted = 1, deleted_at = :now, updated_at = :now " +
            "WHERE device_id = :deviceId AND is_deleted = 0",
    )
    protected abstract fun softDeleteRaw(deviceId: String, now: Long): Int

    @Transaction
    open fun insert(device: DeviceEntity, localDeviceId: String, now: Long): Boolean {
        if (getById(device.deviceId) != null) return false
        val saved = device.copy(
            updatedAt = now,
            isDeleted = false,
            deletedAt = null,
        )
        insertRaw(saved)
        insertLogRaw(
            syncLogRow(
                entityType = SyncPayloadCodec.ENTITY_DEVICE,
                entityId = saved.deviceId,
                operation = SyncPayloadCodec.OPERATION_UPSERT,
                payload = SyncPayloadCodec.encodeDevice(
                    SyncPayloadCodec.OPERATION_UPSERT,
                    saved,
                    localDeviceId,
                    now,
                ),
                deviceId = localDeviceId,
                now = now,
            ),
        )
        return true
    }

    @Transaction
    open fun update(device: DeviceEntity, localDeviceId: String, now: Long): Boolean {
        val existing = getById(device.deviceId) ?: return false
        if (existing.isDeleted) return false
        val updated = device.copy(
            updatedAt = now,
            isDeleted = false,
            deletedAt = null,
        )
        updateRaw(updated)
        insertLogRaw(
            syncLogRow(
                entityType = SyncPayloadCodec.ENTITY_DEVICE,
                entityId = updated.deviceId,
                operation = SyncPayloadCodec.OPERATION_UPSERT,
                payload = SyncPayloadCodec.encodeDevice(
                    SyncPayloadCodec.OPERATION_UPSERT,
                    updated,
                    localDeviceId,
                    now,
                ),
                deviceId = localDeviceId,
                now = now,
            ),
        )
        return true
    }

    @Transaction
    open fun softDelete(deviceId: String, localDeviceId: String, now: Long): Boolean {
        val existing = getById(deviceId) ?: return false
        if (existing.isDeleted) return false
        if (softDeleteRaw(deviceId, now) <= 0) return false
        val deleted = existing.copy(
            isDeleted = true,
            deletedAt = now,
            updatedAt = now,
        )
        insertLogRaw(
            syncLogRow(
                entityType = SyncPayloadCodec.ENTITY_DEVICE,
                entityId = deviceId,
                operation = SyncPayloadCodec.OPERATION_TOMBSTONE,
                payload = SyncPayloadCodec.encodeDevice(
                    SyncPayloadCodec.OPERATION_TOMBSTONE,
                    deleted,
                    localDeviceId,
                    now,
                ),
                deviceId = localDeviceId,
                now = now,
            ),
        )
        return true
    }
}

/** Read/sync-state queries for the append-only sync journal. */
@Dao
interface SyncLogDao {
    @Query("SELECT * FROM sync_log ORDER BY log_id ASC")
    fun getAll(): List<SyncLogEntity>

    @Query(
        "SELECT * FROM sync_log WHERE entity_type = :entityType AND entity_id = :entityId " +
            "ORDER BY log_id ASC",
    )
    fun getForEntity(entityType: String, entityId: String): List<SyncLogEntity>

    @Query("SELECT * FROM sync_log WHERE synced = 0 ORDER BY log_id ASC")
    fun getPending(): List<SyncLogEntity>

    @Query("UPDATE sync_log SET synced = 1 WHERE log_id IN (:logIds)")
    fun markSynced(logIds: List<Long>): Int

    @Query("SELECT COUNT(*) FROM sync_log")
    fun count(): Int
}
