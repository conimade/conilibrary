package com.vplib.ui.library3d

/**
 * Decouples Compose overlays (reader, shelf panels) from [LibrarySurfaceView].
 *
 * ConiReader ships without the 3D surface library, so calling a method on
 * [LibrarySurfaceView] would load `libvplib_library.so` and fail. Overlays
 * report user activity here; the library app installs the native wake-up hook
 * when its surface view is created.
 */
object UserActivityNotifier {
    @Volatile
    var listener: (() -> Unit)? = null

    fun notifyActiveUserActivity() {
        listener?.invoke()
    }
}
