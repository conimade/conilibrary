package com.vplib.data.db

import androidx.room.ColumnInfo
import androidx.room.Entity
import androidx.room.ForeignKey
import androidx.room.Index
import androidx.room.PrimaryKey

/**
 * Local book library row.
 *
 * All timestamps are epoch milliseconds. Deletion is always logical
 * (is_deleted = 1), never a physical DELETE, so multi-device sync can merge
 * tombstones safely (AGENTS.md §1.1).
 */
@Entity(
    tableName = "books",
    indices = [
        Index(value = ["category_id"]),
        Index(value = ["content_hash"]),
        Index(value = ["updated_at"]),
        Index(value = ["is_deleted"]),
    ],
)
data class BookEntity(
    @PrimaryKey
    @ColumnInfo(name = "book_id") val bookId: Long,
    @ColumnInfo(name = "title") val title: String,
    @ColumnInfo(name = "author") val author: String = "",
    @ColumnInfo(name = "category_id") val categoryId: Int,
    @ColumnInfo(name = "zone") val zone: String = "A",
    @ColumnInfo(name = "category_color_hex") val categoryColorHex: String = "#D97706",
    @ColumnInfo(name = "spine_width_mm") val spineWidthMm: Int = 28,
    @ColumnInfo(name = "spine_height_mm") val spineHeightMm: Int = 210,
    @ColumnInfo(name = "progress") val progress: Double = 0.0,
    @ColumnInfo(name = "chapter_index") val chapterIndex: Int = 0,
    @ColumnInfo(name = "char_offset") val charOffset: Int = 0,
    @ColumnInfo(name = "status") val status: String = "UNREAD",
    @ColumnInfo(name = "is_pinned") val isPinned: Boolean = false,
    @ColumnInfo(name = "content_hash") val contentHash: String = "",
    @ColumnInfo(name = "source_device") val sourceDevice: String = "",
    @ColumnInfo(name = "cover_path") val coverPath: String? = null,
    @ColumnInfo(name = "imported_at") val importedAt: Long,
    @ColumnInfo(name = "updated_at") val updatedAt: Long,
    @ColumnInfo(name = "is_deleted") val isDeleted: Boolean = false,
    @ColumnInfo(name = "deleted_at") val deletedAt: Long? = null,
    @ColumnInfo(name = "sync_version") val syncVersion: Long = 1L,
    /** Persisted manual shelf bay slot (tier-major 0..29); null = automatic layout. */
    @ColumnInfo(name = "shelf_slot") val shelfSlot: Int? = null,
)

/** One reading bookmark in a book. Deletion is logical only. */
@Entity(
    tableName = "bookmarks",
    foreignKeys = [
        ForeignKey(
            entity = BookEntity::class,
            parentColumns = ["book_id"],
            childColumns = ["book_id"],
            onDelete = ForeignKey.NO_ACTION,
            onUpdate = ForeignKey.NO_ACTION,
        ),
    ],
    indices = [
        Index(value = ["book_id"]),
        Index(value = ["updated_at"]),
        Index(value = ["is_deleted"]),
    ],
)
data class BookmarkEntity(
    @PrimaryKey
    @ColumnInfo(name = "bookmark_id") val bookmarkId: String,
    @ColumnInfo(name = "book_id") val bookId: Long,
    @ColumnInfo(name = "chapter_index") val chapterIndex: Int,
    @ColumnInfo(name = "char_offset") val charOffset: Int,
    @ColumnInfo(name = "excerpt") val excerpt: String = "",
    @ColumnInfo(name = "created_at") val createdAt: Long,
    @ColumnInfo(name = "updated_at") val updatedAt: Long,
    @ColumnInfo(name = "is_deleted") val isDeleted: Boolean = false,
    @ColumnInfo(name = "deleted_at") val deletedAt: Long? = null,
    @ColumnInfo(name = "sync_version") val syncVersion: Long = 1L,
)

/**
 * Highlight/underline/note anchored by chapter index plus character offsets.
 * Deletion is logical only.
 */
@Entity(
    tableName = "notes",
    foreignKeys = [
        ForeignKey(
            entity = BookEntity::class,
            parentColumns = ["book_id"],
            childColumns = ["book_id"],
            onDelete = ForeignKey.NO_ACTION,
            onUpdate = ForeignKey.NO_ACTION,
        ),
    ],
    indices = [
        Index(value = ["book_id"]),
        Index(value = ["updated_at"]),
        Index(value = ["is_deleted"]),
    ],
)
data class NoteEntity(
    @PrimaryKey
    @ColumnInfo(name = "note_id") val noteId: String,
    @ColumnInfo(name = "book_id") val bookId: Long,
    @ColumnInfo(name = "chapter_index") val chapterIndex: Int,
    @ColumnInfo(name = "start_char_offset") val startCharOffset: Int,
    @ColumnInfo(name = "end_char_offset") val endCharOffset: Int,
    @ColumnInfo(name = "style_type") val styleType: String,
    @ColumnInfo(name = "selected_text") val selectedText: String = "",
    @ColumnInfo(name = "note_text") val noteText: String = "",
    @ColumnInfo(name = "created_at") val createdAt: Long,
    @ColumnInfo(name = "updated_at") val updatedAt: Long,
    @ColumnInfo(name = "is_deleted") val isDeleted: Boolean = false,
    @ColumnInfo(name = "deleted_at") val deletedAt: Long? = null,
    @ColumnInfo(name = "sync_version") val syncVersion: Long = 1L,
)

/** Trusted/paired sync peer device. Deletion is logical only. */
@Entity(
    tableName = "devices",
    indices = [
        Index(value = ["updated_at"]),
        Index(value = ["is_deleted"]),
    ],
)
data class DeviceEntity(
    @PrimaryKey
    @ColumnInfo(name = "device_id") val deviceId: String,
    @ColumnInfo(name = "device_name") val deviceName: String,
    @ColumnInfo(name = "device_type") val deviceType: String = "ANDROID",
    @ColumnInfo(name = "ip_address") val ipAddress: String = "",
    @ColumnInfo(name = "port") val port: Int = 0,
    @ColumnInfo(name = "cert_fp") val certFp: String = "",
    @ColumnInfo(name = "trusted") val trusted: Boolean = false,
    @ColumnInfo(name = "last_seen_at") val lastSeenAt: Long = 0L,
    @ColumnInfo(name = "updated_at") val updatedAt: Long,
    @ColumnInfo(name = "is_deleted") val isDeleted: Boolean = false,
    @ColumnInfo(name = "deleted_at") val deletedAt: Long? = null,
)

/**
 * Append-only incremental sync journal. Every insert/update/soft-delete writes
 * one row whose payload_msgpack is a deterministic MessagePack snapshot plus
 * UPSERT / TOMBSTONE operation metadata.
 */
@Entity(
    tableName = "sync_log",
    indices = [
        Index(value = ["entity_type", "entity_id"]),
        Index(value = ["created_at"]),
        Index(value = ["synced"]),
    ],
)
data class SyncLogEntity(
    @PrimaryKey(autoGenerate = true)
    @ColumnInfo(name = "log_id") val logId: Long = 0L,
    @ColumnInfo(name = "entity_type") val entityType: String,
    @ColumnInfo(name = "entity_id") val entityId: String,
    @ColumnInfo(name = "operation") val operation: String,
    @ColumnInfo(name = "payload_msgpack") val payloadMsgpack: ByteArray,
    @ColumnInfo(name = "device_id") val deviceId: String,
    @ColumnInfo(name = "created_at") val createdAt: Long,
    @ColumnInfo(name = "synced") val synced: Boolean = false,
)
