package com.vplib.sync

import android.content.Context
import android.content.ContextWrapper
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
class MulticastLockManagerTest {
    private val context: Context = ApplicationProvider.getApplicationContext()

    @Test
    fun acquireIsReferenceCountedAndReleaseDropsOnlyFinalReference() {
        val manager = MulticastLockManager(context, lockTag = "vplib:test-lock")
        assertFalse(manager.isHeld)
        assertEquals(0, manager.referenceCount)
        assertFalse(manager.release())

        assertTrue(manager.acquire())
        assertTrue(manager.isHeld)
        assertEquals(1, manager.referenceCount)

        // Entering sync panel and starting background discovery concurrently.
        assertTrue(manager.acquire())
        assertTrue(manager.isHeld)
        assertEquals(2, manager.referenceCount)

        assertTrue(manager.release())
        assertTrue(manager.isHeld)
        assertEquals(1, manager.referenceCount)

        assertTrue(manager.release())
        assertFalse(manager.isHeld)
        assertEquals(0, manager.referenceCount)
        assertFalse(manager.release())

        // Can be acquired again after a full release cycle.
        assertTrue(manager.acquire())
        assertTrue(manager.isHeld)
        manager.close()
        assertFalse(manager.isHeld)
        assertEquals(0, manager.referenceCount)
    }

    @Test
    fun withLockAlwaysReleasesEvenWhenBlockThrows() {
        val manager = MulticastLockManager(context)
        val result = manager.withLock { 42 }
        assertEquals(42, result)
        assertFalse(manager.isHeld)

        assertTrue(manager.acquire())
        var thrown = false
        try {
            manager.withLock { error("boom") }
        } catch (_: IllegalStateException) {
            thrown = true
        }
        assertTrue(thrown)
        // Outer acquire survives the inner withLock failure.
        assertTrue(manager.isHeld)
        assertEquals(1, manager.referenceCount)
        manager.close()
        assertFalse(manager.isHeld)
        assertTrue(manager.releaseAll().not())
    }

    @Test
    fun missingWifiServiceFailsSafelyWithoutThrowing() {
        val noWifiContext = object : ContextWrapper(context) {
            override fun getApplicationContext(): Context = this
            override fun getSystemService(name: String): Any? {
                if (name == Context.WIFI_SERVICE) return null
                return super.getSystemService(name)
            }
        }
        val manager = MulticastLockManager(noWifiContext)
        assertFalse(manager.acquire())
        assertFalse(manager.isHeld)
        assertEquals(0, manager.referenceCount)
        assertFalse(manager.release())
        assertEquals("ok", manager.withLock { "ok" })
        manager.close()
    }
}
