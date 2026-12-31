package com.vplib.ipc

import android.net.Uri

/**
 * Shared Android IPC contract between ConiLibrary and ConiReader.
 *
 * Keep these constants in `core-common` so both APKs agree on action names,
 * extras, FileProvider authority and the signature-protected provider.
 */
object ReadingSyncContract {
    const val ACTION_OPEN_BOOK = "com.conimade.conireader.ACTION_OPEN_BOOK"
    const val READER_PACKAGE = "com.conimade.conireader"
    const val READER_ACTIVITY = "com.conimade.conireader.ReaderActivity"
    const val EXTRA_BOOK_ID = "book_id"
    const val EXTRA_PROGRESS = "progress"
    const val EXTRA_TITLE = "book_title"

    const val FILE_PROVIDER_AUTHORITY = "com.conimade.conilibrary.fileprovider"
    const val PROVIDER_AUTHORITY = "com.conimade.conilibrary.provider"
    const val SYNC_READING_STATE_PERMISSION =
        "com.conimade.permission.SYNC_READING_STATE"

    val READING_PROGRESS_URI: Uri =
        Uri.parse("content://$PROVIDER_AUTHORITY/reading_progress")

    const val COLUMN_BOOK_ID = "book_id"
    const val COLUMN_PROGRESS = "progress"
    const val COLUMN_CHAPTER_INDEX = "chapter_index"
    const val COLUMN_CHAR_OFFSET = "char_offset"
    const val COLUMN_STATUS = "status"
}
