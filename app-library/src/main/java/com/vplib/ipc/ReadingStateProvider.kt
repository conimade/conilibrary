package com.vplib.ipc

import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.net.Uri
import android.util.Log
import com.vplib.data.db.AppDatabase
import com.vplib.data.db.BookEntity
import com.vplib.ui.library3d.LibraryViewModel
import com.vplib.ui.library3d.normalizeReadingProgress

/**
 * Signature-protected ContentProvider that accepts reading progress from
 * ConiReader. Writes go through `BookDao.update` so sync_log UPSERT rows are
 * appended and user data stays consistent with the Windows/named-pipe path.
 */
class ReadingStateProvider : ContentProvider() {
    override fun onCreate(): Boolean = true

    override fun update(
        uri: Uri,
        values: ContentValues?,
        selection: String?,
        selectionArgs: Array<out String>?,
    ): Int {
        if (values == null || uri.path?.trim('/') != "reading_progress") return 0
        val bookId = values.getAsLong(ReadingSyncContract.COLUMN_BOOK_ID) ?: return 0
        val context = context ?: return 0
        val database = AppDatabase.build(context.applicationContext)
        return try {
            val existing = database.bookDao().getById(bookId) ?: return 0
            if (existing.isDeleted) return 0
            val now = System.currentTimeMillis()
            val progress = values.getAsDouble(ReadingSyncContract.COLUMN_PROGRESS)
                ?.let { normalizeReadingProgress(it) }
                ?: existing.progress
            val chapterIndex = values.getAsInteger(ReadingSyncContract.COLUMN_CHAPTER_INDEX)
                ?: existing.chapterIndex
            val charOffset = values.getAsInteger(ReadingSyncContract.COLUMN_CHAR_OFFSET)
                ?: existing.charOffset
            val status = values.getAsString(ReadingSyncContract.COLUMN_STATUS)
                ?.takeIf { it.isNotBlank() }
                ?: existing.status
            val updated: BookEntity = existing.copy(
                progress = progress,
                chapterIndex = chapterIndex,
                charOffset = charOffset,
                status = status,
            )
            if (database.bookDao().update(updated, LibraryViewModel.DEFAULT_LOCAL_DEVICE_ID, now)) {
                context.contentResolver.notifyChange(
                    ReadingSyncContract.READING_PROGRESS_URI.buildUpon()
                        .appendPath(bookId.toString())
                        .build(),
                    null,
                )
                1
            } else {
                0
            }
        } catch (error: Throwable) {
            Log.w("ReadingStateProvider", "progress update failed: ${error.message}")
            0
        } finally {
            database.close()
        }
    }

    override fun query(
        uri: Uri,
        projection: Array<out String>?,
        selection: String?,
        selectionArgs: Array<out String>?,
        sortOrder: String?,
    ): Cursor? = null

    override fun insert(uri: Uri, values: ContentValues?): Uri? = null

    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?): Int = 0

    override fun getType(uri: Uri): String? = "vnd.android.cursor.item/vnd.com.conimade.reading_progress"
}
