package com.vplib.data.parser

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class ClassifierModelAssetStoreTest {
    @get:Rule
    val tempFolder = TemporaryFolder()

    private val context: Context
        get() = ApplicationProvider.getApplicationContext()

    private fun expectedHashes(): Map<String, String> {
        val sums = context.assets.open("models/SHA256SUMS.txt")
            .bufferedReader(Charsets.UTF_8)
            .use { it.readText() }
        return sums.lineSequence().mapNotNull { line ->
            val match = Regex("^([0-9a-fA-F]{64})\\s+\\*?(.+)$").matchEntire(line.trim())
                ?: return@mapNotNull null
            match.groupValues[2].trim() to match.groupValues[1].lowercase()
        }.toMap()
    }

    @Test
    fun firstBatchExtractsModelsAtomicallyAndVerifiesHashes() {
        val targetDir = File(tempFolder.root, "models")
        val store = ClassifierModelAssetStore(context, targetDir)
        val prepared = store.prepareModelDirectory()
        assertEquals(targetDir, prepared)
        val expected = expectedHashes()
        for (name in ClassifierModelAssetStore.REQUIRED_MODEL_FILES) {
            val file = File(targetDir, name)
            assertTrue("$name should exist", file.isFile)
            assertTrue("$name should verify", ClassifierModelAssetStore.isValid(file, expected.getValue(name)))
            assertFalse(".tmp left behind", File(targetDir, "$name.tmp").exists())
        }
        assertTrue(File(targetDir, ".extracted.sha256").isFile)
    }

    @Test
    fun deletingRuntimeModelKeepsFallbackSemanticsInsteadOfRecopying() {
        val targetDir = File(tempFolder.root, "models")
        val store = ClassifierModelAssetStore(context, targetDir)
        assertNotNull(store.prepareModelDirectory())
        val onnx = File(targetDir, ClassifierModelAssetStore.MODEL_FILE_NAME)
        assertTrue(onnx.delete())
        // Marker exists: the store returns the directory without re-extracting,
        // so the FFI loader fails gracefully and rules take over.
        assertEquals(targetDir, store.prepareModelDirectory())
        assertFalse(onnx.exists())
    }

    @Test
    fun corruptExistingFileIsRepairedBeforeMarkerAndMissingAssetsFallback() {
        val targetDir = File(tempFolder.root, "models")
        assertTrue(targetDir.mkdirs())
        File(targetDir, ClassifierModelAssetStore.MODEL_FILE_NAME).writeText("broken")
        val store = ClassifierModelAssetStore(context, targetDir)
        assertEquals(targetDir, store.prepareModelDirectory())
        val expected = expectedHashes()
        assertTrue(
            ClassifierModelAssetStore.isValid(
                File(targetDir, ClassifierModelAssetStore.MODEL_FILE_NAME),
                expected.getValue(ClassifierModelAssetStore.MODEL_FILE_NAME),
            ),
        )

        val missing = ClassifierModelAssetStore(
            context,
            File(tempFolder.root, "missing-models"),
            assetBasePath = "does-not-exist",
        )
        assertNull(missing.prepareModelDirectory())
    }
}
