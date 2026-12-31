package com.vplib.data.db

import org.msgpack.core.MessagePack
import org.msgpack.core.MessagePacker

/**
 * Deterministic MessagePack encoder for incremental sync_log payloads.
 *
 * Every payload is an envelope map containing entity identity, operation,
 * device/time metadata and the full entity snapshot. Encoding is explicit (no
 * reflection) so key order and therefore byte output stay stable across builds
 * and Android versions.
 */
object SyncPayloadCodec {
    const val ENTITY_BOOK = "book"
    const val ENTITY_BOOKMARK = "bookmark"
    const val ENTITY_NOTE = "note"
    const val ENTITY_DEVICE = "device"

    const val OPERATION_UPSERT = "UPSERT"
    const val OPERATION_TOMBSTONE = "TOMBSTONE"

    private const val ENVELOPE_FIELDS = 8

    fun encodeBook(
        operation: String,
        book: BookEntity,
        deviceId: String,
        loggedAt: Long,
    ): ByteArray = packEnvelope(
        entityType = ENTITY_BOOK,
        entityId = book.bookId.toString(),
        operation = operation,
        deviceId = deviceId,
        updatedAt = book.updatedAt,
        loggedAt = loggedAt,
        isDeleted = book.isDeleted,
        recordWriter = { packer ->
            packer.packMapHeader(22)
            packer.packString("book_id")
            packer.packLong(book.bookId)
            packer.packString("title")
            packer.packString(book.title)
            packer.packString("author")
            packer.packString(book.author)
            packer.packString("category_id")
            packer.packInt(book.categoryId)
            packer.packString("zone")
            packer.packString(book.zone)
            packer.packString("category_color_hex")
            packer.packString(book.categoryColorHex)
            packer.packString("spine_width_mm")
            packer.packInt(book.spineWidthMm)
            packer.packString("spine_height_mm")
            packer.packInt(book.spineHeightMm)
            packer.packString("progress")
            packer.packDouble(book.progress)
            packer.packString("chapter_index")
            packer.packInt(book.chapterIndex)
            packer.packString("char_offset")
            packer.packInt(book.charOffset)
            packer.packString("status")
            packer.packString(book.status)
            packer.packString("is_pinned")
            packer.packBoolean(book.isPinned)
            packer.packString("content_hash")
            packer.packString(book.contentHash)
            packer.packString("source_device")
            packer.packString(book.sourceDevice)
            packer.packString("cover_path")
            packer.packNullableString(book.coverPath)
            packer.packString("imported_at")
            packer.packLong(book.importedAt)
            packer.packString("updated_at")
            packer.packLong(book.updatedAt)
            packer.packString("is_deleted")
            packer.packBoolean(book.isDeleted)
            packer.packString("deleted_at")
            packer.packNullableLong(book.deletedAt)
            packer.packString("sync_version")
            packer.packLong(book.syncVersion)
            packer.packString("shelf_slot")
            packer.packNullableInt(book.shelfSlot)
        },
    )

    fun encodeBookmark(
        operation: String,
        bookmark: BookmarkEntity,
        deviceId: String,
        loggedAt: Long,
    ): ByteArray = packEnvelope(
        entityType = ENTITY_BOOKMARK,
        entityId = bookmark.bookmarkId,
        operation = operation,
        deviceId = deviceId,
        updatedAt = bookmark.updatedAt,
        loggedAt = loggedAt,
        isDeleted = bookmark.isDeleted,
        recordWriter = { packer ->
            packer.packMapHeader(10)
            packer.packString("bookmark_id")
            packer.packString(bookmark.bookmarkId)
            packer.packString("book_id")
            packer.packLong(bookmark.bookId)
            packer.packString("chapter_index")
            packer.packInt(bookmark.chapterIndex)
            packer.packString("char_offset")
            packer.packInt(bookmark.charOffset)
            packer.packString("excerpt")
            packer.packString(bookmark.excerpt)
            packer.packString("created_at")
            packer.packLong(bookmark.createdAt)
            packer.packString("updated_at")
            packer.packLong(bookmark.updatedAt)
            packer.packString("is_deleted")
            packer.packBoolean(bookmark.isDeleted)
            packer.packString("deleted_at")
            packer.packNullableLong(bookmark.deletedAt)
            packer.packString("sync_version")
            packer.packLong(bookmark.syncVersion)
        },
    )

    fun encodeNote(
        operation: String,
        note: NoteEntity,
        deviceId: String,
        loggedAt: Long,
    ): ByteArray = packEnvelope(
        entityType = ENTITY_NOTE,
        entityId = note.noteId,
        operation = operation,
        deviceId = deviceId,
        updatedAt = note.updatedAt,
        loggedAt = loggedAt,
        isDeleted = note.isDeleted,
        recordWriter = { packer ->
            packer.packMapHeader(13)
            packer.packString("note_id")
            packer.packString(note.noteId)
            packer.packString("book_id")
            packer.packLong(note.bookId)
            packer.packString("chapter_index")
            packer.packInt(note.chapterIndex)
            packer.packString("start_char_offset")
            packer.packInt(note.startCharOffset)
            packer.packString("end_char_offset")
            packer.packInt(note.endCharOffset)
            packer.packString("style_type")
            packer.packString(note.styleType)
            packer.packString("selected_text")
            packer.packString(note.selectedText)
            packer.packString("note_text")
            packer.packString(note.noteText)
            packer.packString("created_at")
            packer.packLong(note.createdAt)
            packer.packString("updated_at")
            packer.packLong(note.updatedAt)
            packer.packString("is_deleted")
            packer.packBoolean(note.isDeleted)
            packer.packString("deleted_at")
            packer.packNullableLong(note.deletedAt)
            packer.packString("sync_version")
            packer.packLong(note.syncVersion)
        },
    )

    fun encodeDevice(
        operation: String,
        device: DeviceEntity,
        deviceId: String,
        loggedAt: Long,
    ): ByteArray = packEnvelope(
        entityType = ENTITY_DEVICE,
        entityId = device.deviceId,
        operation = operation,
        deviceId = deviceId,
        updatedAt = device.updatedAt,
        loggedAt = loggedAt,
        isDeleted = device.isDeleted,
        recordWriter = { packer ->
            packer.packMapHeader(11)
            packer.packString("device_id")
            packer.packString(device.deviceId)
            packer.packString("device_name")
            packer.packString(device.deviceName)
            packer.packString("device_type")
            packer.packString(device.deviceType)
            packer.packString("ip_address")
            packer.packString(device.ipAddress)
            packer.packString("port")
            packer.packInt(device.port)
            packer.packString("cert_fp")
            packer.packString(device.certFp)
            packer.packString("trusted")
            packer.packBoolean(device.trusted)
            packer.packString("last_seen_at")
            packer.packLong(device.lastSeenAt)
            packer.packString("updated_at")
            packer.packLong(device.updatedAt)
            packer.packString("is_deleted")
            packer.packBoolean(device.isDeleted)
            packer.packString("deleted_at")
            packer.packNullableLong(device.deletedAt)
        },
    )

    private fun packEnvelope(
        entityType: String,
        entityId: String,
        operation: String,
        deviceId: String,
        updatedAt: Long,
        loggedAt: Long,
        isDeleted: Boolean,
        recordWriter: (MessagePacker) -> Unit,
    ): ByteArray = MessagePack.newDefaultBufferPacker().use { packer ->
        packer.packMapHeader(ENVELOPE_FIELDS)
        packer.packString("entity_type")
        packer.packString(entityType)
        packer.packString("entity_id")
        packer.packString(entityId)
        packer.packString("operation")
        packer.packString(operation)
        packer.packString("device_id")
        packer.packString(deviceId)
        packer.packString("updated_at")
        packer.packLong(updatedAt)
        packer.packString("logged_at")
        packer.packLong(loggedAt)
        packer.packString("is_deleted")
        packer.packBoolean(isDeleted)
        packer.packString("record")
        recordWriter(packer)
        packer.toByteArray()
    }

    private fun MessagePacker.packNullableString(value: String?) {
        if (value == null) packNil() else packString(value)
    }

    private fun MessagePacker.packNullableLong(value: Long?) {
        if (value == null) packNil() else packLong(value)
    }

    private fun MessagePacker.packNullableInt(value: Int?) {
        if (value == null) packNil() else packInt(value)
    }
}
