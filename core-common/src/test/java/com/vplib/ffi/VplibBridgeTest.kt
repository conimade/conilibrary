package com.vplib.ffi

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.BeforeClass
import org.junit.Test
import uniffi.vplib.LibraryEventCallback
import uniffi.vplib.ReaderThemeDto
import uniffi.vplib.SyncPolicy
import uniffi.vplib.TextSelectionDto
import uniffi.vplib.VplibRuntime
import java.io.File

/**
 * Verifies the generated UniFFI Kotlin bindings (package `uniffi.vplib`) against
 * the host build of the Rust stub interface. T05 only checks the contract and
 * smoke behavior; later tasks replace the stubs with real implementations.
 */
class VplibBridgeTest {
    companion object {
        @BeforeClass
        @JvmStatic
        fun setUpNativeLibrary() {
            val override = System.getProperty("vplib.hostLibrary")
                ?: System.getenv("VPLIB_HOST_LIBRARY")
            val candidates = listOfNotNull(
                override,
                "../rust-core/target/debug/vplib_ffi.dll",
                "../rust-core/target/debug/libvplib_ffi.so",
                "../rust-core/target/debug/libvplib_ffi.dylib",
            ).map { File(it).absoluteFile }
            val library = candidates.firstOrNull { it.isFile }
                ?: error("Host vplib-ffi library not found. Tried: " + candidates.joinToString())
            System.setProperty("uniffi.component.vplib.libraryOverride", library.absolutePath)
        }
    }

    @Test
    fun stubRuntimeReturnsTestObject() {
        VplibRuntime().use { runtime ->
            assertEquals("1.1.0", runtime.apiVersion())

            val snapshot = runtime.testSnapshot()
            assertNotNull(snapshot)
            assertEquals("vplib-test-device", snapshot.deviceName)
            assertEquals(1, snapshot.categories.size)
            assertEquals("A", snapshot.categories[0].zone)
            assertEquals(1, snapshot.shelves.size)
            assertEquals(1, snapshot.shelves[0].books.size)
            assertEquals(1, snapshot.pinnedBooks.size)
            val book = snapshot.pinnedBooks[0]
            assertEquals(42UL, book.id)
            assertEquals("测试图书", book.title)
            assertEquals("READING", book.status)
            assertEquals(42.0, book.progress, 0.0)
            assertTrue(book.spineWidthMm in 18u..55u)
            assertEquals(book, snapshot.shelves[0].books[0])
        }
    }

    @Test
    fun readerThemeAndEnumRoundTripThroughStub() {
        VplibRuntime().use { runtime ->
            val defaultTheme = runtime.currentReaderTheme()
            assertEquals("parchment", defaultTheme.id)

            val night = ReaderThemeDto(
                id = "night",
                name = "纯黑夜间",
                backgroundHex = "#000000",
                foregroundHex = "#E5E5E5",
                accentHex = "#F59E0B",
                fontSizeSp = 20.0,
                lineHeight = 1.8,
            )
            runtime.setReaderTheme(night)
            assertEquals(night, runtime.currentReaderTheme())
        }
        assertEquals(3, SyncPolicy.entries.size)
        assertEquals(SyncPolicy.FULL_SYNC, SyncPolicy.entries[0])
    }

    @Test
    fun classifyBooksBatchUsesLocalModelAndFallsBackWithoutModelDir() {
        VplibRuntime().use { runtime ->
            val input = uniffi.vplib.BookClassificationInputDto(
                title = "人类简史",
                author = "",
                publisher = "",
                description = "十万年前，地球上至少有六种不同的人，为何最终只剩下智人一种？",
                subject = "",
                toc = emptyList(),
                textSample = "",
            )
            val fallback = runtime.classifyBooksBatch(
                listOf(input),
                "Z:\\definitely\\missing\\models",
            )
            assertEquals(1, fallback.size)
            assertEquals("fallback", fallback[0].source)
            assertEquals(1u, fallback[0].appCategoryId)

            val modelDir = File("../assets/models").absoluteFile
            if (!File(modelDir, "model_quantized.onnx").isFile ||
                !File(modelDir, "tokenizer.json").isFile
            ) {
                return
            }
            val semantic = runtime.classifyBooksBatch(
                listOf(input),
                modelDir.absolutePath,
            )
            assertEquals(1, semantic.size)
            assertEquals("semantic", semantic[0].source)
            assertEquals(1u, semantic[0].categoryId)
            assertEquals(2u, semantic[0].appCategoryId)
            assertTrue(semantic[0].confidence > 0.0)
        }
    }

    @Test
    fun stubAcceptsEventCallbackImplementation() {
        VplibRuntime().use { runtime ->
            val callback = object : LibraryEventCallback {
                var selectedText: String? = null
                override fun onLibraryChanged() = Unit
                override fun onBookSelected(bookId: ULong) = Unit
                override fun onLandmarkClicked(landmarkId: String) = Unit
                override fun onTextSelected(selection: TextSelectionDto) {
                    selectedText = selection.selectedText
                }
                override fun onSyncStateChanged(state: String, progress: Double) = Unit
            }
            val handle = runtime.registerEventCallback(callback)
            assertTrue(handle > 0UL)
            runtime.unregisterEventCallback(handle)
        }
    }
}
