package com.vplib.sync

import android.content.Context
import android.net.wifi.WifiManager

/**
 * Safely acquires and releases Android's [WifiManager.MulticastLock] for LAN
 * service discovery.
 *
 * mDNS multicast packets are filtered out by Android's Wi-Fi power saving
 * unless a multicast lock is held. Holding one indefinitely drains battery, so
 * this manager is reference-counted: call [acquire] when entering the sync
 * panel / starting background discovery and [release] when leaving it. The
 * underlying system lock is only created on the 0 -> 1 transition and released
 * on the 1 -> 0 transition. [close] (or [releaseAll]) guarantees cleanup even
 * if a screen is destroyed with outstanding references.
 *
 * All operations are best-effort: if the permission is missing or no
 * WifiManager exists, methods return `false` instead of throwing so callers
 * can continue with discovery or show an explicit hint.
 */
class MulticastLockManager(
    context: Context,
    private val lockTag: String = DEFAULT_LOCK_TAG,
) : AutoCloseable {
    private val appContext: Context = context.applicationContext ?: context
    private val guard = Any()
    private var multicastLock: WifiManager.MulticastLock? = null
    private var references: Int = 0

    /** Number of active [acquire] callers currently holding the lock. */
    val referenceCount: Int
        get() = synchronized(guard) { references }

    /** Whether the managed Android multicast lock is currently held. */
    val isHeld: Boolean
        get() = synchronized(guard) {
            references > 0 && multicastLock?.isHeld == true
        }

    /**
     * Acquires the multicast lock (or increments the reference count if this
     * manager already holds it). Returns `true` when a managed hold is active.
     */
    fun acquire(): Boolean = synchronized(guard) {
        val current = multicastLock
        if (references > 0 && current?.isHeld == true) {
            references += 1
            return true
        }

        val wifiManager = appContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
            ?: return false
        val candidate = try {
            wifiManager.createMulticastLock(lockTag)
        } catch (_: SecurityException) {
            return false
        } catch (_: RuntimeException) {
            return false
        } ?: return false

        // We manage reference counting ourselves so a missed release from one
        // screen cannot keep the radio lock alive forever.
        candidate.setReferenceCounted(false)
        try {
            candidate.acquire()
        } catch (_: SecurityException) {
            return false
        } catch (_: RuntimeException) {
            return false
        }
        if (!candidate.isHeld) return false

        multicastLock = candidate
        references = 1
        true
    }

    /**
     * Releases one reference. The underlying lock is released when the last
     * reference is dropped. Returns `false` when there was nothing to release.
     */
    fun release(): Boolean = synchronized(guard) {
        if (references <= 0) return false
        references -= 1
        if (references > 0) return true
        releaseSystemLockLocked()
        true
    }

    /**
     * Drops all references and releases the underlying lock. Safe to call
     * multiple times (idempotent).
     */
    fun releaseAll(): Boolean = synchronized(guard) {
        val hadReferences = references > 0 || multicastLock != null
        references = 0
        releaseSystemLockLocked()
        hadReferences
    }

    /**
     * Runs [block] while holding the multicast lock and always releases this
     * call's reference in `finally`. If acquisition fails the block still runs
     * (discovery degrades gracefully) and no release is attempted.
     */
    fun <T> withLock(block: () -> T): T {
        val acquired = acquire()
        try {
            return block()
        } finally {
            if (acquired) release()
        }
    }

    override fun close() {
        releaseAll()
    }

    private fun releaseSystemLockLocked() {
        val current = multicastLock
        multicastLock = null
        if (current == null) return
        try {
            if (current.isHeld) current.release()
        } catch (_: SecurityException) {
            // Permission revoked while held; nothing else we can do.
        } catch (_: RuntimeException) {
            // Lock already released by the system.
        }
    }

    companion object {
        /** Default tag visible in Android Wi-Fi power logs. */
        const val DEFAULT_LOCK_TAG: String = "vplib:lan-discovery"
    }
}
