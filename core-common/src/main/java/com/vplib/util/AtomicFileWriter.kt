package com.vplib.util

import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.OutputStream
import java.nio.charset.Charset
import java.nio.file.AtomicMoveNotSupportedException
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.security.MessageDigest

/**
 * Crash-safe, corruption-resistant atomic file writer for Android/JVM.
 *
 * Mirrors the Rust `vplib_sync::atomic_fs` implementation and follows AGENTS.md §1.2:
 * write `.tmp` -> verify length + SHA-256 -> flush + `FileDescriptor.sync()`
 * -> keep `.bak` backup -> atomic rename over the target.
 *
 * Any failure before the final rename removes temporary files and leaves the
 * original file and its existing `.bak` backup untouched.
 */
object AtomicFileWriter {
    private const val TMP_SUFFIX = ".tmp"
    private const val BAK_SUFFIX = ".bak"
    private const val BAK_TMP_SUFFIX = ".bak.tmp"
    private const val HASH_BUFFER_SIZE = 64 * 1024

    /** Atomically writes [data] to [target] using UTF-8-free raw bytes. */
    @JvmStatic
    @Throws(IOException::class)
    fun write(target: File, data: ByteArray) {
        atomicWriteWith(target, data) { out -> out.write(data) }
    }

    /** Atomically writes [text] encoded with [charset] (UTF-8 by default) to [target]. */
    @JvmStatic
    @Throws(IOException::class)
    fun writeText(target: File, text: String, charset: Charset = Charsets.UTF_8) {
        write(target, text.toByteArray(charset))
    }

    /**
     * Testable core. [writeAction] performs the temp-file write so tests can inject
     * mid-write failures, truncation or corrupted bytes.
     */
    internal fun atomicWriteWith(
        target: File,
        expected: ByteArray,
        writeAction: (FileOutputStream) -> Unit,
    ) {
        val absoluteTarget = target.absoluteFile
        val parent = absoluteTarget.parentFile
            ?: throw IOException("Invalid target path: $target")
        if (!parent.exists() && !parent.mkdirs() && !parent.isDirectory) {
            throw IOException("Unable to create parent directory: $parent")
        }

        val tmp = File(parent, absoluteTarget.name + TMP_SUFFIX)
        val bak = File(parent, absoluteTarget.name + BAK_SUFFIX)
        val bakTmp = File(parent, absoluteTarget.name + BAK_TMP_SUFFIX)

        // Phase 1-3: write temp, flush + sync, then verify length and SHA-256.
        prepareVerifiedTemp(tmp, expected, writeAction)

        try {
            // Phase 4: preserve the previous version in .bak via a verified temp file.
            if (absoluteTarget.exists()) {
                val previous = absoluteTarget.readBytes()
                prepareVerifiedTemp(bakTmp, previous) { out -> out.write(previous) }
                atomicReplace(bakTmp, bak)
            }
            // Phase 5: atomically swap the verified temp file over the target.
            atomicReplace(tmp, absoluteTarget)
        } catch (t: Throwable) {
            tmp.delete()
            bakTmp.delete()
            throw t
        }
    }

    private fun prepareVerifiedTemp(
        tmp: File,
        expected: ByteArray,
        writeAction: (FileOutputStream) -> Unit,
    ) {
        try {
            FileOutputStream(tmp).use { out ->
                writeAction(out)
                out.flush()
                out.fd.sync()
            }
            verifyFile(tmp, expected)
        } catch (t: Throwable) {
            tmp.delete()
            throw t
        }
    }

    private fun verifyFile(file: File, expected: ByteArray) {
        val actualLength = file.length()
        if (actualLength != expected.size.toLong()) {
            throw IOException(
                "Length verification failed for ${file.name}: " +
                    "expected ${expected.size} bytes, got $actualLength"
            )
        }
        val expectedHash = sha256Hex(expected)
        val actualHash = file.inputStream().use { input ->
            val digest = MessageDigest.getInstance("SHA-256")
            val buffer = ByteArray(HASH_BUFFER_SIZE)
            while (true) {
                val read = input.read(buffer)
                if (read < 0) break
                digest.update(buffer, 0, read)
            }
            digest.digest().toHex()
        }
        if (actualHash != expectedHash) {
            throw IOException(
                "Hash verification failed for ${file.name}: " +
                    "expected $expectedHash, got $actualHash"
            )
        }
    }

    private fun atomicReplace(source: File, destination: File) {
        try {
            Files.move(
                source.toPath(),
                destination.toPath(),
                StandardCopyOption.ATOMIC_MOVE,
                StandardCopyOption.REPLACE_EXISTING,
            )
        } catch (e: AtomicMoveNotSupportedException) {
            Files.move(
                source.toPath(),
                destination.toPath(),
                StandardCopyOption.REPLACE_EXISTING,
            )
        }
    }

    private fun sha256Hex(bytes: ByteArray): String =
        MessageDigest.getInstance("SHA-256").digest(bytes).toHex()

    private fun ByteArray.toHex(): String = buildString(size * 2) {
        for (byte in this@toHex) {
            val value = byte.toInt() and 0xFF
            append("0123456789abcdef"[value ushr 4])
            append("0123456789abcdef"[value and 0x0F])
        }
    }
}
