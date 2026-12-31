package com.conimade.conireader

import android.content.Context
import android.graphics.PixelFormat
import android.view.SurfaceHolder
import android.view.SurfaceView

/**
 * T-V21-09 progressive render bridge for the Android standalone reader.
 *
 * Stage one renders the first page with the Rust `CpuSoftwareRenderer` and
 * blits the RGBA8888 buffer directly into the `SurfaceView`'s `ANativeWindow`
 * (`ANativeWindow_lock` / `unlockAndPost`). Once the background Vulkan/wgpu
 * pipeline reports ready, the host releases the lock and hands the same window
 * to the hardware renderer.
 */
object ReaderProgressiveBridge {
    init {
        System.loadLibrary("vplib_reader")
    }

    /** Renders plain-text RGBA8888 pixels with the Rust CPU fallback. */
    external fun nativeRenderCpuFrame(text: String, width: Int, height: Int): ByteArray

    /**
     * Locks the Android surface and writes `pixels` (RGBA8888) into it.
     * Returns true when the frame was posted.
     */
    external fun nativeBlitRgbaToSurface(
        surface: android.view.Surface,
        pixels: ByteArray,
        width: Int,
        height: Int,
    ): Boolean
}

/**
 * `SurfaceView` that immediately displays a CPU-rendered parchment/text frame
 * while the GPU pipeline is still compiling.
 */
class ReaderProgressiveSurfaceView(context: Context) : SurfaceView(context), SurfaceHolder.Callback {
    var firstFrameText: String = "正在加载书页…"
        set(value) {
            field = value
        }

    /** True while the CPU fallback frame is still the active presentation. */
    @Volatile
    var cpuFrameActive: Boolean = false
        private set

    init {
        holder.addCallback(this)
        holder.setFormat(PixelFormat.RGBA_8888)
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        val surface = holder.surface
        if (!surface.isValid) return
        val width = this.width.coerceAtLeast(1)
        val height = this.height.coerceAtLeast(1)
        val pixels = ReaderProgressiveBridge.nativeRenderCpuFrame(firstFrameText, width, height)
        if (pixels.isNotEmpty()) {
            cpuFrameActive = ReaderProgressiveBridge.nativeBlitRgbaToSurface(
                surface,
                pixels,
                width,
                height,
            )
        }
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        if (cpuFrameActive && width > 0 && height > 0) {
            val pixels = ReaderProgressiveBridge.nativeRenderCpuFrame(firstFrameText, width, height)
            if (pixels.isNotEmpty()) {
                cpuFrameActive = ReaderProgressiveBridge.nativeBlitRgbaToSurface(
                    holder.surface,
                    pixels,
                    width,
                    height,
                )
            }
        }
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        cpuFrameActive = false
    }

    /** Called from the UI thread once the background GPU callback succeeds. */
    fun onGpuReady() {
        cpuFrameActive = false
    }
}
