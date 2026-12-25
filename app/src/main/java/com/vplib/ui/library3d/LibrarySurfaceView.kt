package com.vplib.ui.library3d

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.PixelFormat
import android.util.AttributeSet
import androidx.annotation.Keep
import android.view.GestureDetector
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.viewinterop.AndroidView

/**
 * SurfaceView hosting the Rust wgpu render surface.
 *
 * The JNI lifecycle handshake in `android_jni.rs` guarantees that
 * [surfaceDestroyed] blocks until the Rust render thread has released its
 * `wgpu::Surface`, preventing `VK_ERROR_SURFACE_LOST_KHR` during lock/unlock,
 * background/foreground transitions and rotation.
 */
class LibrarySurfaceView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
    defStyleAttr: Int = 0,
) : SurfaceView(context, attrs, defStyleAttr), SurfaceHolder.Callback {

    private var nativeHandle: Long = 0L
    private var destroyed: Boolean = false

    /** Invoked on the UI thread when a tap hits a 3D landmark such as `service_desk`. */
    var onLandmarkClicked: ((String) -> Unit)? = null

    /** Invoked on the UI thread when a tap hits a book in the 3D library. */
    var onBookSelected: ((Long) -> Unit)? = null

    /** Invoked on the UI thread when a tap hits a category shelf group (not a book). */
    var onShelfSelected: ((Long) -> Unit)? = null

    /** Called from the Rust render thread when a landmark hit is resolved. */
    @Keep
    fun onNativeLandmarkClicked(landmarkId: String) {
        post { onLandmarkClicked?.invoke(landmarkId) }
    }

    /** Called from the Rust render thread when a book hit is resolved. */
    @Keep
    fun onNativeBookSelected(bookId: Long) {
        android.util.Log.i("VplibScene", "selected Book(id=$bookId)")
        post { onBookSelected?.invoke(bookId) }
    }

    /** Called from the Rust render thread when a shelf-group hit is resolved. */
    @Keep
    fun onNativeShelfSelected(shelfId: Long) {
        android.util.Log.i("VplibScene", "selected Shelf(id=$shelfId)")
        post { onShelfSelected?.invoke(shelfId) }
    }

    /**
     * Wakes the shared wgpu render loop from idle throttling when Compose
     * overlays (L2 shelf / L3 reader) handle an interaction on top of it.
     */
    fun notifyUserActivity() {
        val handle = nativeHandle
        if (handle != 0L) {
            nativeOnUserActivity(handle)
        }
    }

    private val scaleDetector = ScaleGestureDetector(
        context,
        object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
            override fun onScaleBegin(detector: ScaleGestureDetector): Boolean = true

            override fun onScale(detector: ScaleGestureDetector): Boolean {
                val handle = nativeHandle
                if (handle != 0L) {
                    nativeOnPinch(
                        handle,
                        detector.scaleFactor,
                        detector.focusX,
                        detector.focusY,
                    )
                }
                return true
            }
        },
    ).apply { isQuickScaleEnabled = false }

    private val gestureDetector = GestureDetector(
        context,
        object : GestureDetector.SimpleOnGestureListener() {
            override fun onDown(e: MotionEvent): Boolean = true

            override fun onSingleTapUp(e: MotionEvent): Boolean {
                val handle = nativeHandle
                if (handle != 0L) {
                    nativeOnSingleTap(handle, e.x, e.y)
                }
                return true
            }

            override fun onLongPress(e: MotionEvent) {
                val handle = nativeHandle
                if (handle != 0L) {
                    nativeOnLongPress(handle, e.x, e.y)
                }
            }

            override fun onScroll(
                e1: MotionEvent?,
                e2: MotionEvent,
                distanceX: Float,
                distanceY: Float,
            ): Boolean {
                // Single-finger drag only; pinch gestures are handled by ScaleGestureDetector.
                if (scaleDetector.isInProgress || e2.pointerCount != 1) return false
                val handle = nativeHandle
                if (handle != 0L) {
                    val dx = if (e1 != null) e2.x - e1.x else -distanceX
                    val dy = if (e1 != null) e2.y - e1.y else -distanceY
                    nativeOnDrag(handle, dx, dy, e2.x, e2.y)
                }
                return true
            }
        },
    )

    init {
        holder.setFormat(PixelFormat.RGBA_8888)
        holder.addCallback(this)
        isFocusable = true
        isClickable = true
        activeInstance = this
        nativeHandle = nativeCreate()
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        if (destroyed) return
        val handle = nativeHandle
        val surface = holder.surface
        if (handle != 0L && surface.isValid) {
            nativeSurfaceCreated(handle, surface)
        }
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        val handle = nativeHandle
        if (handle != 0L) {
            nativeOnSizeChanged(handle, width, height)
        }
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        val handle = nativeHandle
        if (handle != 0L) {
            // Synchronously waits on a Rust Mutex + Condvar until the render
            // thread has dropped its wgpu::Surface for this ANativeWindow.
            nativeSurfaceDestroyed(handle)
        }
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        val handle = nativeHandle
        if (handle != 0L) {
            nativeOnSizeChanged(handle, w, h)
        }
    }

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (nativeHandle == 0L) return super.onTouchEvent(event)
        val scaleHandled = scaleDetector.onTouchEvent(event)
        val gestureHandled = gestureDetector.onTouchEvent(event)
        if (event.actionMasked == MotionEvent.ACTION_UP) {
            performClick()
        }
        return scaleHandled || gestureHandled || true
    }

    override fun performClick(): Boolean {
        super.performClick()
        return true
    }

    override fun onDetachedFromWindow() {
        if (activeInstance === this) {
            activeInstance = null
        }
        val handle = nativeHandle
        if (handle != 0L) {
            nativeHandle = 0L
            destroyed = true
            nativeDestroy(handle)
        }
        super.onDetachedFromWindow()
    }

    // Native methods implemented in rust-core/crates/vplib-ffi/src/android_jni.rs.
    private external fun nativeCreate(): Long
    private external fun nativeDestroy(handle: Long)
    private external fun nativeSurfaceCreated(handle: Long, surface: Surface)
    private external fun nativeSurfaceDestroyed(handle: Long)
    private external fun nativeOnSizeChanged(handle: Long, width: Int, height: Int)
    private external fun nativeOnSingleTap(handle: Long, x: Float, y: Float)
    private external fun nativeOnLongPress(handle: Long, x: Float, y: Float)
    private external fun nativeOnDrag(
        handle: Long,
        dx: Float,
        dy: Float,
        x: Float,
        y: Float,
    )
    private external fun nativeOnPinch(
        handle: Long,
        scale: Float,
        focusX: Float,
        focusY: Float,
    )
    private external fun nativeOnUserActivity(handle: Long)

    companion object {
        @Volatile
        private var activeInstance: LibrarySurfaceView? = null

        init {
            System.loadLibrary("rust_core")
        }

        /** Wakes the active shared wgpu surface from Compose overlay gestures. */
        fun notifyActiveUserActivity() {
            activeInstance?.notifyUserActivity()
        }
    }
}

/**
 * Compose host for [LibrarySurfaceView]. The view owns the ANativeWindow and
 * forwards touch gestures to the Rust renderer.
 */
@Composable
fun Library3DView(
    modifier: Modifier = Modifier,
    onViewCreated: (LibrarySurfaceView) -> Unit = {},
) {
    AndroidView(
        modifier = modifier,
        factory = { context ->
            LibrarySurfaceView(context).also(onViewCreated)
        },
    )
}
