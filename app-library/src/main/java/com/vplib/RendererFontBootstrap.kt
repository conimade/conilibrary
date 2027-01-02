package com.vplib

import android.content.Context
import android.system.Os
import android.util.Log
import com.vplib.data.parser.ReaderFontStore
import java.io.File

/**
 * Exposes the bundled CJK font to the Rust renderer.
 *
 * The L1 category plaques are baked with fontdue, which can only read font
 * files from disk. APK assets are not files, so extract the bundled WenJin
 * plane-0 font once into app-private storage and point VPLIB_SPINE_FONT at it.
 * This keeps shelf category names visible even when the device has no system
 * CJK font at the hardcoded paths.
 */
internal object RendererFontBootstrap {
    private const val TAG = "RendererFont"
    private const val SPINE_FONT_ENV = "VPLIB_SPINE_FONT"

    fun ensureSpineFont(context: Context): String? {
        val app = context.applicationContext
        val target = File(
            File(app.filesDir, "renderer_fonts"),
            ReaderFontStore.BUNDLED_FONT_P0_ASSET,
        )
        if (target.isFile && target.length() > 0L) {
            publish(target.absolutePath)
            return target.absolutePath
        }
        return runCatching {
            val dir = target.parentFile ?: error("no parent directory")
            if (!dir.isDirectory && !dir.mkdirs()) {
                error("cannot create ${dir.absolutePath}")
            }
            val temp = File(dir, "${target.name}.tmp")
            app.assets.open(ReaderFontStore.BUNDLED_FONT_P0_ASSET).use { input ->
                temp.outputStream().use { output ->
                    input.copyTo(output)
                    output.flush()
                    output.fd.sync()
                }
            }
            if (target.exists()) target.delete()
            if (!temp.renameTo(target)) error("rename failed")
            publish(target.absolutePath)
            target.absolutePath
        }.onFailure { error ->
            Log.w(TAG, "bundled spine font unavailable: ${error.message}")
        }.getOrNull()
    }

    private fun publish(path: String) {
        runCatching { Os.setenv(SPINE_FONT_ENV, path, true) }
            .onFailure { error -> Log.w(TAG, "setenv failed: ${error.message}") }
    }
}
