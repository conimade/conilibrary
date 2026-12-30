package com.vplib.util

import java.io.File
import java.io.IOException
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class AtomicFileWriterTest {

    @get:Rule
    val tempFolder = TemporaryFolder()

    private fun read(file: File): ByteArray = file.readBytes()

    private fun fileNames(dir: File): List<String> =
        (dir.listFiles() ?: emptyArray()).map { it.name }.sorted()

    @Test
    fun writesNewFileAndLeavesNoTemporaryFiles() {
        val dir = tempFolder.newFolder("atomic-new")
        val target = File(dir, "library.json")

        AtomicFileWriter.write(target, "hello-world".toByteArray())

        assertArrayEquals("hello-world".toByteArray(), read(target))
        assertEquals(listOf("library.json"), fileNames(dir))
    }

    @Test
    fun overwriteKeepsPreviousVersionInBak() {
        val dir = tempFolder.newFolder("atomic-overwrite")
        val target = File(dir, "state.bin")

        AtomicFileWriter.write(target, "v1".toByteArray())
        AtomicFileWriter.write(target, "v2-content".toByteArray())
        assertArrayEquals("v2-content".toByteArray(), read(target))
        assertArrayEquals("v1".toByteArray(), read(File(dir, "state.bin.bak")))

        AtomicFileWriter.write(target, "v3".toByteArray())
        assertArrayEquals("v3".toByteArray(), read(target))
        assertArrayEquals("v2-content".toByteArray(), read(File(dir, "state.bin.bak")))
        assertEquals(listOf("state.bin", "state.bin.bak"), fileNames(dir))
    }

    @Test
    fun simulatedFailureMidWritePreservesOriginalAndBackup() {
        val dir = tempFolder.newFolder("atomic-fail")
        val target = File(dir, "notes.db")

        AtomicFileWriter.write(target, "original".toByteArray())
        AtomicFileWriter.write(target, "current".toByteArray()) // .bak = original

        try {
            AtomicFileWriter.atomicWriteWith(target, "next-version".toByteArray()) { out ->
                out.write("next-".toByteArray())
                out.flush()
                throw IOException("simulated crash mid-write")
            }
            fail("expected IOException")
        } catch (expected: IOException) {
            assertTrue(expected.message!!.contains("simulated crash"))
        }

        assertArrayEquals("current".toByteArray(), read(target))
        assertArrayEquals("original".toByteArray(), read(File(dir, "notes.db.bak")))
        assertEquals(listOf("notes.db", "notes.db.bak"), fileNames(dir))
    }

    @Test
    fun failedFirstWriteLeavesNoFileBehind() {
        val dir = tempFolder.newFolder("atomic-first-fail")
        val target = File(dir, "config.json")

        try {
            AtomicFileWriter.atomicWriteWith(target, "full-content".toByteArray()) { out ->
                out.write("ful".toByteArray())
                throw IOException("simulated crash")
            }
            fail("expected IOException")
        } catch (expected: IOException) {
            assertTrue(expected.message!!.contains("simulated crash"))
        }

        assertFalse(target.exists())
        assertTrue(fileNames(dir).isEmpty())
    }

    @Test
    fun truncatedWriteIsRejectedByLengthCheckAndCleansUp() {
        val dir = tempFolder.newFolder("atomic-truncated")
        val target = File(dir, "book.json")
        AtomicFileWriter.write(target, "good".toByteArray())

        try {
            AtomicFileWriter.atomicWriteWith(target, "expected-full".toByteArray()) { out ->
                out.write("expect".toByteArray())
            }
            fail("expected IOException")
        } catch (expected: IOException) {
            assertTrue(expected.message!!.contains("Length verification failed"))
        }

        assertArrayEquals("good".toByteArray(), read(target))
        assertEquals(listOf("book.json"), fileNames(dir))
    }

    @Test
    fun corruptedWriteIsRejectedByHashCheckAndCleansUp() {
        val dir = tempFolder.newFolder("atomic-corrupted")
        val target = File(dir, "state.json")
        AtomicFileWriter.write(target, "stable".toByteArray())

        try {
            // Same length as "newdata" but different bytes.
            AtomicFileWriter.atomicWriteWith(target, "newdata".toByteArray()) { out ->
                out.write("BADDATA".toByteArray())
            }
            fail("expected IOException")
        } catch (expected: IOException) {
            assertTrue(expected.message!!.contains("Hash verification failed"))
        }

        assertArrayEquals("stable".toByteArray(), read(target))
        assertEquals(listOf("state.json"), fileNames(dir))
    }
}
