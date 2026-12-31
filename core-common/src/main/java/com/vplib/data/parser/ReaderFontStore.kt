package com.vplib.data.parser

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import java.io.File
import java.io.FileOutputStream
import java.security.MessageDigest

/** One selectable reader font: bundled app font, system family or imported file. */
data class ReaderFontOption(
    val id: String,
    val label: String,
    val file: File? = null,
    /** APK asset paths for bundled fonts; empty for system/imported fonts. */
    val assetPaths: List<String> = emptyList(),
)

/**
 * Persists reader typography preferences and imported font files.
 *
 * Imported fonts are validated and written atomically
 * (`<name>.tmp -> fsync -> rename`) into the app-private `files/fonts/`
 * directory; no user file is modified in place.
 */
class ReaderFontStore(context: Context) {
    private val appContext = context.applicationContext
    private val prefs = appContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
    private val fontDir: File get() = File(appContext.filesDir, "fonts")

    fun loadFontSizeSp(): Int =
        prefs.getInt(KEY_FONT_SIZE, DEFAULT_FONT_SIZE_SP).coerceIn(MIN_FONT_SIZE_SP, MAX_FONT_SIZE_SP)

    fun saveFontSizeSp(sizeSp: Int) {
        prefs.edit().putInt(KEY_FONT_SIZE, sizeSp.coerceIn(MIN_FONT_SIZE_SP, MAX_FONT_SIZE_SP)).apply()
    }

    fun loadFontId(): String = prefs.getString(KEY_FONT_ID, BUILTIN_FONTS.first().id) ?: BUILTIN_FONTS.first().id

    fun saveFontId(fontId: String) {
        prefs.edit().putString(KEY_FONT_ID, fontId).apply()
    }

    /** Code wrapping is on by default; existing reader prefs keep old keys. */
    fun loadCodeBlockWrap(): Boolean =
        prefs.getBoolean(KEY_CODE_BLOCK_WRAP, DEFAULT_CODE_BLOCK_WRAP)

    fun saveCodeBlockWrap(enabled: Boolean) {
        prefs.edit().putBoolean(KEY_CODE_BLOCK_WRAP, enabled).apply()
    }

    /** Code line numbers are off by default (non-selectable gutter metadata). */
    fun loadShowCodeLineNumbers(): Boolean =
        prefs.getBoolean(KEY_SHOW_CODE_LINE_NUMBERS, DEFAULT_SHOW_CODE_LINE_NUMBERS)

    fun saveShowCodeLineNumbers(show: Boolean) {
        prefs.edit().putBoolean(KEY_SHOW_CODE_LINE_NUMBERS, show).apply()
    }

    /** Blank lines kept clear at the top/bottom of each page (default 1). */
    fun loadTopBlankLines(): Int =
        prefs.getInt(KEY_TOP_BLANK_LINES, DEFAULT_BLANK_LINES).coerceIn(MIN_BLANK_LINES, MAX_BLANK_LINES)

    fun saveTopBlankLines(lines: Int) {
        prefs.edit().putInt(KEY_TOP_BLANK_LINES, lines.coerceIn(MIN_BLANK_LINES, MAX_BLANK_LINES)).apply()
    }

    fun loadBottomBlankLines(): Int =
        prefs.getInt(KEY_BOTTOM_BLANK_LINES, DEFAULT_BLANK_LINES).coerceIn(MIN_BLANK_LINES, MAX_BLANK_LINES)

    fun saveBottomBlankLines(lines: Int) {
        prefs.edit().putInt(KEY_BOTTOM_BLANK_LINES, lines.coerceIn(MIN_BLANK_LINES, MAX_BLANK_LINES)).apply()
    }

    /** Built-in fonts first, then imported fonts sorted by display label. */
    fun listFonts(): List<ReaderFontOption> {
        val imported = fontDir.listFiles()
            ?.filter { it.isFile && isSupportedExtension(it.name) }
            ?.map { file ->
                ReaderFontOption(
                    id = IMPORT_PREFIX + file.name,
                    label = importedFontLabel(file),
                    file = file,
                )
            }
            ?.sortedWith(compareBy({ it.label.lowercase() }, { it.id }))
            .orEmpty()
        return BUILTIN_FONTS + imported
    }

    private fun importedFontLabel(file: File): String {
        val stored = prefs.getString(labelPrefKey(file.name), null)
        if (!stored.isNullOrBlank()) return stored
        return displayLabelFromFileName(file.name)
    }

    private fun displayLabelFromFileName(fileName: String): String {
        val stem = fileName.substringBeforeLast('.')
        val match = HASH_SUFFIX_REGEX.matchEntire(stem)
        return (match?.groupValues?.getOrNull(1) ?: stem).ifBlank { "导入字体" }
    }

    private fun labelPrefKey(fileName: String): String = KEY_FONT_LABEL_PREFIX + fileName

    /**
     * Copies a user-picked font URI into the private font directory.
     * Validates extension and OpenType/TrueType magic before committing.
     */
    fun importFont(uri: Uri): Result<ReaderFontOption> = runCatching {
        val displayName = queryDisplayName(uri) ?: "font_${System.currentTimeMillis()}.ttf"
        val extension = displayName.substringAfterLast('.', "").lowercase()
        if (extension !in SUPPORTED_EXTENSIONS) {
            throw IllegalArgumentException("不支持的字体格式，请选择 .ttf / .otf / .ttc / .otc 文件")
        }
        val dir = fontDir
        if (!dir.exists() && !dir.mkdirs()) {
            throw IllegalStateException("无法创建字体目录")
        }
        val temp = File(dir, ".import_${System.currentTimeMillis()}.tmp")
        try {
            var total = 0L
            appContext.contentResolver.openInputStream(uri)?.use { input ->
                FileOutputStream(temp).use { output ->
                    val buffer = ByteArray(64 * 1024)
                    while (true) {
                        val read = input.read(buffer)
                        if (read < 0) break
                        total += read
                        if (total > MAX_FONT_BYTES) {
                            throw IllegalArgumentException("字体文件过大（上限 32MB）")
                        }
                        output.write(buffer, 0, read)
                    }
                    output.flush()
                    output.fd.sync()
                }
            } ?: throw IllegalStateException("无法读取所选字体文件")
            if (total < 12L) {
                throw IllegalArgumentException("字体文件无效或为空")
            }
            validateFontMagic(temp)
            val label = displayName.substringBeforeLast('.').ifBlank { "导入字体" }.trim()
                .ifBlank { "导入字体" }
            val base = sanitizeImportStem(label)
            val digest = MessageDigest.getInstance("SHA-256").digest(temp.readBytes())
            val hash = digest.take(4).joinToString("") { "%02x".format(it) }
            val target = File(dir, "${base}_$hash.$extension")
            if (target.exists()) {
                temp.delete()
            } else if (!temp.renameTo(target)) {
                throw IllegalStateException("无法保存字体文件")
            }
            // Preserve the exact user-visible font name (including CJK and
            // underscores) instead of trying to recover it from the sanitized
            // on-disk filename later.
            prefs.edit().putString(labelPrefKey(target.name), label).apply()
            ReaderFontOption(id = IMPORT_PREFIX + target.name, label = label, file = target)
        } catch (error: Throwable) {
            temp.delete()
            throw error
        }
    }

    private fun queryDisplayName(uri: Uri): String? {
        val projection = arrayOf(OpenableColumns.DISPLAY_NAME)
        return appContext.contentResolver.query(uri, projection, null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) {
                val index = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (index >= 0) cursor.getString(index) else null
            } else {
                null
            }
        }
    }

    private fun validateFontMagic(file: File) {
        val header = ByteArray(4)
        file.inputStream().use { input ->
            if (input.read(header) < 4) {
                throw IllegalArgumentException("字体文件无效")
            }
        }
        val magic = header.joinToString("") { "%02x".format(it) }
        val isSfnt = magic == "00010000" || magic == "4f54544f" || magic == "74746366" ||
            magic == "74727565" || magic == "74797031"
        if (!isSfnt) {
            throw IllegalArgumentException("文件不是有效的 TrueType/OpenType 字体")
        }
    }

    companion object {
        const val PREFS_NAME = "reader_prefs"
        const val KEY_FONT_SIZE = "font_size_sp"
        const val KEY_FONT_ID = "font_id"
        const val KEY_CODE_BLOCK_WRAP = "code_block_wrap"
        const val KEY_SHOW_CODE_LINE_NUMBERS = "show_code_line_numbers"
        const val KEY_TOP_BLANK_LINES = "top_blank_lines"
        const val KEY_BOTTOM_BLANK_LINES = "bottom_blank_lines"
        const val KEY_FONT_LABEL_PREFIX = "font_label:"
        const val DEFAULT_BLANK_LINES = 1
        const val MIN_BLANK_LINES = 0
        const val MAX_BLANK_LINES = 8
        const val DEFAULT_FONT_SIZE_SP = 17
        const val DEFAULT_CODE_BLOCK_WRAP = true
        const val DEFAULT_SHOW_CODE_LINE_NUMBERS = false
        const val MIN_FONT_SIZE_SP = 13
        const val MAX_FONT_SIZE_SP = 28
        const val FONT_SIZE_STEP = 1
        const val IMPORT_PREFIX = "file:"
        const val BUNDLED_FONT_ID = "bundled:wenjin"
        const val BUNDLED_FONT_LABEL = "文津宋体"
        const val BUNDLED_FONT_P0_ASSET = "WenJinMinchoP0-Regular.ttf"
        const val BUNDLED_FONT_P2_ASSET = "WenJinMinchoP2-Regular.ttf"
        const val BUNDLED_FONT_P3_ASSET = "WenJinMinchoP3-Regular.ttf"
        val BUNDLED_FONT_ASSETS: List<String> = listOf(
            BUNDLED_FONT_P0_ASSET,
            BUNDLED_FONT_P2_ASSET,
            BUNDLED_FONT_P3_ASSET,
        )
        private const val MAX_FONT_BYTES = 32L * 1024L * 1024L
        private val SUPPORTED_EXTENSIONS = setOf("ttf", "otf", "ttc", "otc")
        private val HASH_SUFFIX_REGEX = Regex("^(.*)_[0-9a-fA-F]{8}$")
        private val INVALID_FILE_CHARS = Regex("[\\\\/:*?\"<>|\\p{Cntrl}]+")

        internal fun sanitizeImportStem(label: String): String {
            val sanitized = label.replace(INVALID_FILE_CHARS, "_").trim('.', ' ', '_')
                .take(60)
                .ifBlank { "font" }
            return if (sanitized.equals("CON", true) || sanitized.equals("PRN", true) ||
                sanitized.equals("AUX", true) || sanitized.equals("NUL", true)
            ) {
                "font_$sanitized"
            } else {
                sanitized
            }
        }

        val BUILTIN_FONTS: List<ReaderFontOption> = listOf(
            ReaderFontOption(
                id = BUNDLED_FONT_ID,
                label = BUNDLED_FONT_LABEL,
                assetPaths = BUNDLED_FONT_ASSETS,
            ),
            ReaderFontOption("system:default", "系统默认"),
            ReaderFontOption("system:serif", "宋体"),
            ReaderFontOption("system:sans", "黑体"),
            ReaderFontOption("system:cursive", "楷体"),
        )

        private fun isSupportedExtension(name: String): Boolean =
            name.substringAfterLast('.', "").lowercase() in SUPPORTED_EXTENSIONS
    }
}
