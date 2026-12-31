package com.vplib.data.parser

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class ReaderFontStoreSettingsTest {
    @Test
    fun bundledWenJinFontsAreDefaultAndPackagedInAssets() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val prefs = context.getSharedPreferences(ReaderFontStore.PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit().clear().commit()
        try {
            val store = ReaderFontStore(context)
            assertEquals(ReaderFontStore.BUNDLED_FONT_ID, store.loadFontId())
            val bundled = store.listFonts().first()
            assertEquals(ReaderFontStore.BUNDLED_FONT_ID, bundled.id)
            assertEquals(ReaderFontStore.BUNDLED_FONT_LABEL, bundled.label)
            assertEquals(ReaderFontStore.BUNDLED_FONT_ASSETS, bundled.assetPaths)
            for (assetPath in ReaderFontStore.BUNDLED_FONT_ASSETS) {
                context.assets.open(assetPath).use { input ->
                    assertTrue("asset $assetPath should contain font bytes", input.read() >= 0)
                }
            }
        } finally {
            prefs.edit().clear().commit()
        }
    }

    @Test
    fun importedFontLabelPreservesChineseAndUnderscores() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val prefs = context.getSharedPreferences(ReaderFontStore.PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit().clear().commit()
        val dir = java.io.File(context.filesDir, "fonts")
        val file = java.io.File(dir, "思源宋体_SourceHan_1a2b3c4d.ttf")
        val collection = java.io.File(dir, "思源黑体_Collection_0badf00d.otc")
        try {
            assertTrue(dir.exists() || dir.mkdirs())
            file.writeBytes(byteArrayOf(0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0))
            collection.writeBytes(byteArrayOf(0x74, 0x74, 0x63, 0x66, 0, 0, 0, 0, 0, 0, 0, 0))
            val store = ReaderFontStore(context)

            // Existing imports without metadata still recover the full
            // human-readable filename (including CJK and inner underscores).
            val fromName = store.listFonts().first { it.id == ReaderFontStore.IMPORT_PREFIX + file.name }
            assertEquals("思源宋体_SourceHan", fromName.label)
            val otc = store.listFonts().first { it.id == ReaderFontStore.IMPORT_PREFIX + collection.name }
            assertEquals("思源黑体_Collection", otc.label)
            assertEquals(collection, otc.file)

            // New imports persist the exact original display name.
            prefs.edit().putString("font_label:" + file.name, "思源宋体 SourceHan").commit()
            val fromPrefs = store.listFonts().first { it.id == ReaderFontStore.IMPORT_PREFIX + file.name }
            assertEquals("思源宋体 SourceHan", fromPrefs.label)

            assertEquals("思源宋体_SourceHan", ReaderFontStore.sanitizeImportStem("思源宋体_SourceHan"))
            assertEquals("A_B", ReaderFontStore.sanitizeImportStem("A/B"))
        } finally {
            file.delete()
            collection.delete()
            prefs.edit().clear().commit()
        }
    }

    @Test
    fun codeTogglesDefaultAndPersistWithoutChangingExistingKeys() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val prefs = context.getSharedPreferences(ReaderFontStore.PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit().clear().commit()
        try {
            val store = ReaderFontStore(context)
            assertTrue(store.loadCodeBlockWrap())
            assertFalse(store.loadShowCodeLineNumbers())
            assertEquals(ReaderFontStore.DEFAULT_FONT_SIZE_SP, store.loadFontSizeSp())
            assertEquals(ReaderFontStore.BUILTIN_FONTS.first().id, store.loadFontId())

            store.saveFontSizeSp(21)
            store.saveFontId("system:serif")
            store.saveCodeBlockWrap(false)
            store.saveShowCodeLineNumbers(true)

            assertFalse(store.loadCodeBlockWrap())
            assertTrue(store.loadShowCodeLineNumbers())
            assertEquals(21, store.loadFontSizeSp())
            assertEquals("system:serif", store.loadFontId())
            assertFalse(prefs.getBoolean(ReaderFontStore.KEY_CODE_BLOCK_WRAP, true))
            assertTrue(prefs.getBoolean(ReaderFontStore.KEY_SHOW_CODE_LINE_NUMBERS, false))

            // Pre-existing reader prefs with only old keys keep new defaults.
            prefs.edit().clear().putInt(ReaderFontStore.KEY_FONT_SIZE, 19).commit()
            val upgraded = ReaderFontStore(context)
            assertTrue(upgraded.loadCodeBlockWrap())
            assertFalse(upgraded.loadShowCodeLineNumbers())
            assertEquals(19, upgraded.loadFontSizeSp())
        } finally {
            prefs.edit().clear().commit()
        }
    }
}
