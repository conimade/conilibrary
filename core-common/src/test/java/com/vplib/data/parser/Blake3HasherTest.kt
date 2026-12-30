package com.vplib.data.parser

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test
import java.io.ByteArrayInputStream

class Blake3HasherTest {
    private fun patternBytes(length: Int): ByteArray =
        ByteArray(length) { index -> (index % 251).toByte() }

    private fun hashBytes(bytes: ByteArray): ByteArray {
        val hasher = Blake3Hasher()
        hasher.update(bytes)
        return hasher.finalizeHash()
    }

    @Test
    fun officialVectorsMatchRustBlake3Crate() {
        val vectors = mapOf(
            0 to "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262",
            1 to "2d3adedff11b61f14c886e35afa036736dcd87a74d27b5c1510225d0f592e213",
            63 to "e9bc37a594daad83be9470df7f7b3798297c3d834ce80ba85d6e207627b7db7b",
            64 to "4eed7141ea4a5cd4b788606bd23f46e212af9cacebacdc7d1f4c6dc7f2511b98",
            65 to "de1e5fa0be70df6d2be8fffd0e99ceaa8eb6e8c93a63f2d8d1c30ecb6b263dee",
            1023 to "10108970eeda3eb932baac1428c7a2163b0e924c9a9e25b35bba72b28f70bd11",
            1024 to "42214739f095a406f3fc83deb889744ac00df831c10daa55189b5d121c855af7",
            1025 to "d00278ae47eb27b34faecf67b4fe263f82d5412916c1ffd97c8cb7fb814b8444",
            2048 to "e776b6028c7cd22a4d0ba182a8bf62205d2ef576467e838ed6f2529b85fba24a",
            3073 to "7124b49501012f81cc7f11ca069ec9226cecb8a2c850cfe644e327d22d3e1cd3",
        )
        for ((length, expected) in vectors) {
            val actual = hashBytes(patternBytes(length)).toHex()
            assertEquals("BLAKE3 mismatch for length $length", expected, actual)
        }
    }

    @Test
    fun incrementalUpdatesMatchOneShotHashAcrossBoundaries() {
        val expected = hashBytes(patternBytes(5000)).toHex()
        val awkwardChunks = listOf(1, 2, 63, 64, 65, 511, 1024, 7, 1025, 333)
        val hasher = Blake3Hasher()
        val data = patternBytes(5000)
        var offset = 0
        var chunkIndex = 0
        while (offset < data.size) {
            val size = minOf(awkwardChunks[chunkIndex % awkwardChunks.size], data.size - offset)
            hasher.update(data, offset, size)
            offset += size
            chunkIndex++
        }
        assertEquals(expected, hasher.finalizeHex())
    }

    @Test
    fun streamingInputStreamHashMatchesByteArray() {
        val data = patternBytes(4097)
        val hasher = Blake3Hasher()
        val input = ByteArrayInputStream(data)
        val buffer = ByteArray(129)
        while (true) {
            val read = input.read(buffer)
            if (read < 0) break
            hasher.update(buffer, 0, read)
        }
        assertArrayEquals(hashBytes(data), hasher.finalizeHash())
        assertEquals("6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85", hashBytes("abc".toByteArray()).toHex())
    }
}
