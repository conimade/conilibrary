package com.vplib.data.parser

import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.nio.file.AtomicMoveNotSupportedException
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.util.Locale

/**
 * App-private immutable store for imported ebook contents.
 *
 * Raw source files (SAF URIs) are not required to stay readable across app
 * restarts, so import copies the bytes into `files/books/<blake3>.<ext>` using
 * a crash-safe temp-file + fsync + atomic rename flow (AGENTS.md §1.2).
 */
class BookContentStore(private val directory: File) {
    private fun safeHash(contentHash: String): String =
        contentHash.filter { it.isLetterOrDigit() }.take(64).ifEmpty { "book" }

    fun save(contentHash: String, extension: String, open: StreamOpener): File {
        val safeExt = extension.lowercase(Locale.ROOT)
            .filter { it.isLetterOrDigit() }
            .take(8)
            .ifEmpty { "bin" }
        val target = File(directory, "${safeHash(contentHash)}.$safeExt")
        if (target.isFile && target.length() > 0L) return target
        if (!directory.exists() && !directory.mkdirs() && !directory.isDirectory) {
            throw IOException("Unable to create book content directory: $directory")
        }
        val tmp = File(directory, target.name + ".tmp")
        try {
            open.open().use { input ->
                FileOutputStream(tmp).use { output ->
                    val buffer = ByteArray(64 * 1024)
                    while (true) {
                        val read = input.read(buffer)
                        if (read < 0) break
                        if (read > 0) output.write(buffer, 0, read)
                    }
                    output.flush()
                    output.fd.sync()
                }
            }
            try {
                Files.move(
                    tmp.toPath(),
                    target.toPath(),
                    StandardCopyOption.ATOMIC_MOVE,
                    StandardCopyOption.REPLACE_EXISTING,
                )
            } catch (_: AtomicMoveNotSupportedException) {
                Files.move(tmp.toPath(), target.toPath(), StandardCopyOption.REPLACE_EXISTING)
            }
            return target
        } finally {
            if (tmp.exists()) tmp.delete()
        }
    }

    /** Finds the stored content file for a book hash regardless of extension. */
    fun locate(contentHash: String): File? {
        if (contentHash.isBlank()) return null
        val hash = safeHash(contentHash)
        val files = directory.listFiles() ?: return null
        return files.firstOrNull { file ->
            file.isFile && file.name.startsWith("$hash.") && !file.name.endsWith(".tmp")
        }
    }
}
