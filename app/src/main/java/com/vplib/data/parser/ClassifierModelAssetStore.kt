package com.vplib.data.parser

import android.content.Context
import android.util.Log
import com.vplib.util.AtomicFileWriter
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.nio.file.AtomicMoveNotSupportedException
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.security.MessageDigest

/**
 * Releases the classifier model embedded in APK `assets/models/` into a
 * private, writable directory (`filesDir/models` by default) on the first batch
 * import.
 *
 * The copy is validated against `SHA256SUMS.txt` and swapped atomically:
 * `.tmp` -> SHA-256 check + fsync -> `.bak` -> atomic rename. Once a complete
 * extraction marker is recorded, later batches reuse the directory as-is;
 * deleting a runtime model file therefore lets the classifier load fail
 * gracefully and fall back to deterministic rules (T53).
 */
class ClassifierModelAssetStore(
    private val context: Context,
    val modelDirectory: File = File(context.applicationContext.filesDir, MODEL_DIR_NAME),
    private val assetBasePath: String = MODEL_ASSET_BASE_PATH,
) {
    private val markerFile = File(modelDirectory, ".extracted.sha256")

    /**
     * Ensures model files exist in [modelDirectory] and returns it, or returns
     * `null` when assets are unavailable/corrupt so callers degrade to rules.
     * Must be called off the main thread.
     */
    @Synchronized
    fun prepareModelDirectory(): File? {
        return try {
            val expected = readExpectedHashes() ?: return null
            val fingerprint = expected.entries
                .sortedBy { it.key }
                .joinToString("\n") { "${it.value}  ${it.key}" }
            if (markerFile.isFile && runCatching { markerFile.readText() }.getOrNull() == fingerprint) {
                // A manually deleted runtime model file is intentionally not
                // re-extracted: the Rust classifier logs and falls back to
                // rules (T53). A present-but-corrupt file is repaired below.
                val hasCorruptFile = expected.any { (name, sha256) ->
                    val file = File(modelDirectory, name)
                    file.isFile && !isValid(file, sha256)
                }
                if (!hasCorruptFile) return modelDirectory
            }
            if (!modelDirectory.exists() && !modelDirectory.mkdirs()) {
                Log.w(TAG, "unable to create classifier model directory: $modelDirectory")
                return null
            }
            for ((name, sha256) in expected) {
                val target = File(modelDirectory, name)
                if (isValid(target, sha256)) continue
                if (!copyAssetAtomically("$assetBasePath/$name", target, sha256)) {
                    return null
                }
            }
            if (expected.any { (name, sha256) -> !isValid(File(modelDirectory, name), sha256) }) {
                return null
            }
            AtomicFileWriter.writeText(markerFile, fingerprint)
            modelDirectory
        } catch (error: Throwable) {
            Log.w(TAG, "classifier model assets unavailable; rule-only fallback", error)
            null
        }
    }

    private fun readExpectedHashes(): Map<String, String>? {
        val sumsText = try {
            context.assets.open("$assetBasePath/SHA256SUMS.txt")
                .bufferedReader(Charsets.UTF_8)
                .use { it.readText() }
        } catch (error: IOException) {
            Log.w(TAG, "SHA256SUMS.txt missing from APK assets; rule-only fallback", error)
            return null
        }
        val parsed = HashMap<String, String>()
        for (rawLine in sumsText.lineSequence()) {
            val line = rawLine.trim()
            if (line.isEmpty()) continue
            val match = SUMS_LINE_REGEX.matchEntire(line) ?: continue
            val hash = match.groupValues[1].lowercase()
            val name = match.groupValues[2].trim().removePrefix("*")
            parsed[name] = hash
        }
        val required = LinkedHashMap<String, String>()
        for (name in REQUIRED_MODEL_FILES) {
            val hash = parsed[name] ?: run {
                Log.w(TAG, "SHA256SUMS.txt is missing $name; rule-only fallback")
                return null
            }
            required[name] = hash
        }
        return required
    }

    private fun copyAssetAtomically(assetPath: String, target: File, expectedSha256: String): Boolean {
        val parent = target.parentFile ?: return false
        if (!parent.exists() && !parent.mkdirs()) return false
        val tmp = File(parent, target.name + ".tmp")
        val bak = File(parent, target.name + ".bak")
        val bakTmp = File(parent, target.name + ".bak.tmp")
        tmp.delete()
        bakTmp.delete()
        return try {
            context.assets.open(assetPath).use { input ->
                FileOutputStream(tmp).use { output ->
                    val buffer = ByteArray(COPY_BUFFER_BYTES)
                    while (true) {
                        val read = input.read(buffer)
                        if (read < 0) break
                        if (read > 0) output.write(buffer, 0, read)
                    }
                    output.flush()
                    output.fd.sync()
                }
            }
            if (!isValid(tmp, expectedSha256)) {
                tmp.delete()
                Log.w(TAG, "asset $assetPath failed SHA-256 verification; rule-only fallback")
                return false
            }
            if (target.isFile) {
                Files.copy(target.toPath(), bakTmp.toPath(), StandardCopyOption.REPLACE_EXISTING)
                atomicReplace(bakTmp, bak)
            }
            atomicReplace(tmp, target)
            isValid(target, expectedSha256)
        } catch (error: Throwable) {
            tmp.delete()
            bakTmp.delete()
            Log.w(TAG, "failed to release classifier asset $assetPath; rule-only fallback", error)
            false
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
        } catch (_: AtomicMoveNotSupportedException) {
            Files.move(
                source.toPath(),
                destination.toPath(),
                StandardCopyOption.REPLACE_EXISTING,
            )
        }
    }

    companion object {
        const val MODEL_DIR_NAME = "models"
        const val MODEL_ASSET_BASE_PATH = "models"
        const val MODEL_FILE_NAME = "model_quantized.onnx"
        const val TOKENIZER_FILE_NAME = "tokenizer.json"
        val REQUIRED_MODEL_FILES = listOf(MODEL_FILE_NAME, TOKENIZER_FILE_NAME)
        private const val TAG = "ClassifierModels"
        private const val COPY_BUFFER_BYTES = 64 * 1024
        private val SUMS_LINE_REGEX = Regex("^([0-9a-fA-F]{64})\\s+\\*?(.+)$")

        internal fun isValid(file: File, expectedSha256: String): Boolean {
            if (!file.isFile) return false
            return try {
                val digest = MessageDigest.getInstance("SHA-256")
                file.inputStream().use { input ->
                    val buffer = ByteArray(COPY_BUFFER_BYTES)
                    while (true) {
                        val read = input.read(buffer)
                        if (read < 0) break
                        if (read > 0) digest.update(buffer, 0, read)
                    }
                }
                val actual = digest.digest().joinToString("") { "%02x".format(it) }
                actual.equals(expectedSha256, ignoreCase = true)
            } catch (_: Throwable) {
                false
            }
        }
    }
}
