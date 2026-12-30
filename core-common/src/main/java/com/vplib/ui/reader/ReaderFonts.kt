package com.vplib.ui.reader

import android.content.Context
import android.content.res.AssetManager
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import com.vplib.data.parser.ReaderFontOption
import com.vplib.data.parser.ReaderFontStore

/**
 * App-wide Material theme whose default typography uses the bundled WenJin
 * Mincho fonts carried in APK assets, matching the default reader font.
 */
@Composable
fun ConiLibraryTheme(content: @Composable () -> Unit) {
    val context = LocalContext.current
    val fontFamily = remember(context) { bundledReaderFontFamily(context) }
    val typography = remember(fontFamily) { defaultTypographyWithFont(fontFamily) }
    MaterialTheme(typography = typography, content = content)
}

/** Resolves the bundled WenJin Mincho font family (planes 0/2/3). */
fun bundledReaderFontFamily(context: Context): FontFamily =
    resolveReaderFontFamily(
        fontId = ReaderFontStore.BUNDLED_FONT_ID,
        fonts = ReaderFontStore.BUILTIN_FONTS,
        assetManager = context.applicationContext.assets,
    )

/** Maps the persisted font id to a Compose font family. */
internal fun resolveReaderFontFamily(
    fontId: String,
    fonts: List<ReaderFontOption>,
    assetManager: AssetManager? = null,
): FontFamily {
    val option = fonts.firstOrNull { it.id == fontId }
    val assetPaths = option?.assetPaths?.takeIf { it.isNotEmpty() }
        ?: if (fontId == ReaderFontStore.BUNDLED_FONT_ID) {
            ReaderFontStore.BUNDLED_FONT_ASSETS
        } else {
            emptyList()
        }
    if (assetPaths.isNotEmpty() && assetManager != null) {
        val bundled = assetPaths.mapNotNull { path ->
            runCatching { Font(path = path, assetManager = assetManager) }.getOrNull()
        }
        if (bundled.isNotEmpty()) return FontFamily(bundled)
    }
    val file = option?.file
    if (file != null && file.exists()) {
        return runCatching { FontFamily(Font(file)) }.getOrElse { FontFamily.Default }
    }
    return when (fontId) {
        "system:serif" -> FontFamily.Serif
        "system:sans" -> FontFamily.SansSerif
        "system:cursive" -> FontFamily.Cursive
        else -> FontFamily.Default
    }
}

private fun defaultTypographyWithFont(fontFamily: FontFamily): Typography {
    val base = Typography()
    return base.copy(
        displayLarge = base.displayLarge.copy(fontFamily = fontFamily),
        displayMedium = base.displayMedium.copy(fontFamily = fontFamily),
        displaySmall = base.displaySmall.copy(fontFamily = fontFamily),
        headlineLarge = base.headlineLarge.copy(fontFamily = fontFamily),
        headlineMedium = base.headlineMedium.copy(fontFamily = fontFamily),
        headlineSmall = base.headlineSmall.copy(fontFamily = fontFamily),
        titleLarge = base.titleLarge.copy(fontFamily = fontFamily),
        titleMedium = base.titleMedium.copy(fontFamily = fontFamily),
        titleSmall = base.titleSmall.copy(fontFamily = fontFamily),
        bodyLarge = base.bodyLarge.copy(fontFamily = fontFamily),
        bodyMedium = base.bodyMedium.copy(fontFamily = fontFamily),
        bodySmall = base.bodySmall.copy(fontFamily = fontFamily),
        labelLarge = base.labelLarge.copy(fontFamily = fontFamily),
        labelMedium = base.labelMedium.copy(fontFamily = fontFamily),
        labelSmall = base.labelSmall.copy(fontFamily = fontFamily),
    )
}
