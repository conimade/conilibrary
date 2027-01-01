package com.vplib.ui.reader

import android.content.res.AssetManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.ImageShader
import androidx.compose.ui.graphics.ShaderBrush
import androidx.compose.ui.graphics.TileMode
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.scale
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.cos
import kotlin.math.exp
import kotlin.math.floor
import kotlin.math.roundToInt
import kotlin.math.sin
import kotlin.math.sqrt

/**
 * Holds the Android application context so the paper texture baker can read
 * the bundled sample paper photos from `assets/paper_samples/`.
 */
internal object PaperTextureAssets {
    @Volatile
    private var appContext: android.content.Context? = null

    fun attach(context: android.content.Context) {
        appContext = context.applicationContext
    }

    fun assets(): AssetManager? = appContext?.assets
}

/**
 * Procedural paper-grain overlay mirroring the Rust `paper_baker` pipeline,
 * extended with the photo-extracted paper sample library (`canvas_01` ..
 * `newsprint_03`) coming from the bundled sample photos.
 *
 * A seamless grayscale height field (256px equivalent, baked once per material
 * and cached) is encoded as black/white grain with alpha proportional to the
 * height deviation. [drawPaperTexture] tiles that bitmap across the reading
 * page and scales its opacity by the user's `texture_intensity`, so selecting
 * a texture and dragging the intensity/scale sliders produce an immediately
 * visible change on both the reading page and the live appearance preview.
 */
internal fun DrawScope.drawPaperTexture(
    textureId: String,
    intensity: Float,
    scale: Float,
) {
    if (!intensity.isFinite() || intensity <= 0.001f) return
    val id = textureId.trim().lowercase()
    if (id.isEmpty() || id == "none") return
    val tile = PaperTextureTiles.bitmapFor(id) ?: return
    val clampedIntensity = intensity.coerceIn(0f, 1f)
    val clampedScale = scale.coerceIn(0.5f, 2f)
    val canvas = size
    val shader = ImageShader(tile, TileMode.Repeated, TileMode.Repeated)
    val brush = ShaderBrush(shader)
    scale(clampedScale, clampedScale, pivot = Offset.Zero) {
        drawRect(
            brush = brush,
            topLeft = Offset.Zero,
            size = Size(
                canvas.width.coerceAtLeast(1f) / clampedScale,
                canvas.height.coerceAtLeast(1f) / clampedScale,
            ),
            alpha = clampedIntensity,
        )
    }
}

/** Cached baked tile for a texture id (procedural or photo sample). */
internal fun paperTextureBitmap(textureId: String): ImageBitmap? =
    PaperTextureTiles.bitmapFor(textureId.trim().lowercase())

/** Maps a sample texture id to its bundled JPEG asset path. */
internal val SAMPLE_TEXTURE_ASSETS: Map<String, String> = buildMap {
    for (n in 1..4) put("canvas_%02d".format(n), "paper_samples/canvas/%02d.jpg".format(n))
    for (n in 1..7) put("watercolor_%02d".format(n), "paper_samples/watercolor/%02d.jpg".format(n))
    for (n in 1..6) put("kraft_%02d".format(n), "paper_samples/kraft/%02d.jpg".format(n))
    for (n in 1..3) put("laid_%02d".format(n), "paper_samples/laid/%02d.jpg".format(n))
    for (n in 1..3) put("mulberry_%02d".format(n), "paper_samples/mulberry/%02d.jpg".format(n))
    for (n in 1..3) put("newsprint_%02d".format(n), "paper_samples/newsprint/%02d.jpg".format(n))
}

internal object PaperTextureTiles {
    private const val SIZE = 256
    private val cache = HashMap<String, ImageBitmap?>()

    @Synchronized
    fun bitmapFor(id: String): ImageBitmap? {
        if (cache.containsKey(id)) return cache[id]
        val baked = runCatching { bake(id) }.getOrNull()
        cache[id] = baked
        return baked
    }

    private fun bake(id: String): ImageBitmap {
        val heights = FloatArray(SIZE * SIZE)
        val isSample = if (SAMPLE_TEXTURE_ASSETS.containsKey(id)) {
            bakeSample(id, heights)
        } else {
            false
        }
        if (!isSample) {
            when (id) {
                "xuan" -> bakeXuan(heights)
                "laid" -> bakeLaid(heights)
                "linen" -> bakeLinen(heights)
                "kraft" -> bakeKraft(heights)
                else -> bakeCotton(heights)
            }
        }
        normalize(heights)
        val pixels = IntArray(SIZE * SIZE)
        for (index in heights.indices) {
            val h = heights[index].coerceIn(-1f, 1f)
            val alpha = (abs(h) * 0.62f * 255f).roundToInt().coerceIn(0, 255)
            val channel = if (h >= 0f) 255 else 0
            pixels[index] = (alpha shl 24) or (channel shl 16) or (channel shl 8) or channel
        }
        val bitmap = Bitmap.createBitmap(SIZE, SIZE, Bitmap.Config.ARGB_8888)
        bitmap.setPixels(pixels, 0, SIZE, 0, 0, SIZE, SIZE)
        return bitmap.asImageBitmap()
    }

    /** Decodes a bundled photo sample and runs the high-pass + seamless tile pipeline. */
    private fun bakeSample(id: String, heights: FloatArray): Boolean {
        val path = SAMPLE_TEXTURE_ASSETS[id] ?: return false
        val assets = PaperTextureAssets.assets() ?: return false
        val source = runCatching {
            assets.open(path).use { BitmapFactory.decodeStream(it) }
        }.getOrNull() ?: return false
        val scaled = if (source.width == SIZE && source.height == SIZE) {
            source
        } else {
            Bitmap.createScaledBitmap(source, SIZE, SIZE, true)
        }
        val pixels = IntArray(SIZE * SIZE)
        scaled.getPixels(pixels, 0, SIZE, 0, 0, SIZE, SIZE)
        val luma = FloatArray(SIZE * SIZE)
        for (i in pixels.indices) {
            val p = pixels[i]
            val r = srgbToLinear((p shr 16) and 0xFF)
            val g = srgbToLinear((p shr 8) and 0xFF)
            val b = srgbToLinear(p and 0xFF)
            luma[i] = (0.2126f * r + 0.7152f * g + 0.0722f * b).coerceIn(0f, 1f)
        }
        val highPass = removeIllumination(luma)
        val tile = diamondSeamless(highPass)
        tile.copyInto(heights)
        return true
    }

    private fun srgbToLinear(v: Int): Float {
        val c = v / 255f
        return if (c <= 0.04045f) c / 12.92f else ((c + 0.055f) / 1.055f).let {
            Math.pow(it.toDouble(), 2.4).toFloat()
        }
    }

    private fun reflect101(index: Int, len: Int): Int {
        if (len <= 1) return 0
        val period = 2 * (len - 1)
        val m = Math.floorMod(index, period)
        return if (m >= len) period - m else m
    }

    private fun removeIllumination(luma: FloatArray): FloatArray {
        val sigma = (16f * SIZE / 512f).coerceAtLeast(1f)
        val radius = ceil(3f * sigma).toInt()
        val kernel = FloatArray(radius * 2 + 1)
        val inv = 1f / (2f * sigma * sigma)
        var sum = 0f
        for (i in -radius..radius) {
            val x = i.toFloat()
            val w = exp(-(x * x) * inv)
            kernel[i + radius] = w
            sum += w
        }
        if (sum > 0f) for (i in kernel.indices) kernel[i] /= sum

        val tmp = FloatArray(SIZE * SIZE)
        val low = FloatArray(SIZE * SIZE)
        for (y in 0 until SIZE) {
            val row = y * SIZE
            for (x in 0 until SIZE) {
                var acc = 0f
                for (k in kernel.indices) {
                    val sx = reflect101(x + k - radius, SIZE)
                    acc += luma[row + sx] * kernel[k]
                }
                tmp[row + x] = acc
            }
        }
        for (y in 0 until SIZE) {
            for (x in 0 until SIZE) {
                var acc = 0f
                for (k in kernel.indices) {
                    val sy = reflect101(y + k - radius, SIZE)
                    acc += tmp[sy * SIZE + x] * kernel[k]
                }
                low[y * SIZE + x] = acc
            }
        }
        val field = FloatArray(SIZE * SIZE) { i -> (luma[i] - low[i]).coerceIn(-0.5f, 0.5f) }
        var mean = 0f
        for (v in field) mean += v
        mean /= field.size
        for (i in field.indices) field[i] = (field[i] - mean).coerceIn(-0.5f, 0.5f)
        return field
    }

    private fun smoothstepDesc(edgeHi: Float, edgeLo: Float, x: Float): Float {
        val t = ((x - edgeHi) / (edgeLo - edgeHi)).coerceIn(0f, 1f)
        return t * t * (3f - 2f * t)
    }

    private fun diamondSeamless(field: FloatArray): FloatArray {
        val alpha = 0.3f
        val half = SIZE / 2
        val out = FloatArray(SIZE * SIZE)
        for (y in 0 until SIZE) {
            val dy = abs((2f * y / SIZE) - 1f)
            val sy = (y + half) % SIZE
            for (x in 0 until SIZE) {
                val dx = abs((2f * x / SIZE) - 1f)
                val d = maxOf(dx, dy)
                val w = smoothstepDesc(1f, 1f - alpha, d)
                val sx = (x + half) % SIZE
                val orig = field[y * SIZE + x]
                val shifted = field[sy * SIZE + sx]
                val denom = sqrt(w * w + (1f - w) * (1f - w))
                out[y * SIZE + x] = if (denom > 1e-6f) {
                    ((w * orig + (1f - w) * shifted) / denom).coerceIn(-0.5f, 0.5f)
                } else {
                    0f
                }
            }
        }
        var mean = 0f
        for (v in out) mean += v
        mean /= out.size
        for (i in out.indices) out[i] = (out[i] - mean).coerceIn(-0.5f, 0.5f)
        return out
    }

    private fun normalize(heights: FloatArray) {
        var mean = 0f
        for (value in heights) mean += value
        mean /= heights.size
        for (index in heights.indices) heights[index] -= mean
        val magnitudes = FloatArray(heights.size) { abs(heights[it]) }
        magnitudes.sort()
        val rank = (magnitudes.size * 0.995f).toInt().coerceIn(0, magnitudes.size - 1)
        val scale = magnitudes[rank].takeIf { it > 1e-6f } ?: 1f
        for (index in heights.indices) {
            heights[index] = (heights[index] / scale).coerceIn(-1f, 1f)
        }
    }

    private fun bakeCotton(height: FloatArray) {
        val seed = 0x43_4F_4E_49_5041_5045L
        for (y in 0 until SIZE) {
            for (x in 0 until SIZE) {
                val u = x / SIZE.toFloat()
                val v = y / SIZE.toFloat()
                var h = 0f
                h += 0.50f * valueNoise(u, v, 8, seed + 11)
                h += 0.30f * valueNoise(u, v, 16, seed + 23)
                h += 0.20f * valueNoise(u, v, 32, seed + 37)
                h += 0.18f * (hashUnit(hash2(x, y, seed + 53)) - 0.5f)
                height[y * SIZE + x] = h
            }
        }
    }

    private fun bakeXuan(height: FloatArray) {
        val seed = 0x58_55_41_4E_5041_5045L
        for (y in 0 until SIZE) {
            for (x in 0 until SIZE) {
                val u = x / SIZE.toFloat()
                val v = y / SIZE.toFloat()
                height[y * SIZE + x] =
                    0.65f * valueNoise(u, v, 4, seed + 101) +
                        0.35f * valueNoise(u, v, 9, seed + 103)
            }
        }
        for (fiber in 0 until 120) {
            val base = seed + 0x1000 + fiber * 97L
            val x0 = hashUnit(hashU(base + 1))
            val y0 = hashUnit(hashU(base + 2))
            val len = 0.05f + 0.22f * hashUnit(hashU(base + 3))
            val angle = hashUnit(hashU(base + 4)) * TAU
            val bend = (hashUnit(hashU(base + 5)) - 0.5f) * 0.35f
            val x2 = x0 + len * cos(angle)
            val y2 = y0 + len * sin(angle)
            val mx = (x0 + x2) * 0.5f + bend * len * sin(angle)
            val my = (y0 + y2) * 0.5f - bend * len * cos(angle)
            val amplitude = if (fiber % 7 == 0) -0.55f else 0.42f
            val steps = ((len * SIZE * 2.2f).toInt()).coerceAtLeast(16)
            for (step in 0..steps) {
                val t = step / steps.toFloat()
                val omt = 1f - t
                val px = omt * omt * x0 + 2f * omt * t * mx + t * t * x2
                val py = omt * omt * y0 + 2f * omt * t * my + t * t * y2
                splatWrapped(height, px * SIZE, py * SIZE, 1.15f, amplitude)
            }
        }
    }

    private fun bakeLaid(height: FloatArray) {
        val seed = 0x4C_41_49_44_5041_5045L
        for (y in 0 until SIZE) {
            for (x in 0 until SIZE) {
                val u = x / SIZE.toFloat()
                val v = y / SIZE.toFloat()
                val laid = sin(TAU * v * (SIZE / 4f)) * 0.34f
                val chain = cos(TAU * u * (SIZE / 48f)) * 0.22f
                val noise = 0.28f * valueNoise(u, v, 12, seed + 211) +
                    0.14f * valueNoise(u, v, 24, seed + 223)
                height[y * SIZE + x] = laid + chain + noise
            }
        }
    }

    private fun bakeLinen(height: FloatArray) {
        val seed = 0x4C_49_4E_45_5041_5045L
        val threads = 32f
        for (y in 0 until SIZE) {
            for (x in 0 until SIZE) {
                val u = x / SIZE.toFloat()
                val v = y / SIZE.toFloat()
                val warp = triangularWave(u * threads)
                val weft = triangularWave(v * threads)
                val checker = if (
                    ((u * threads).toInt() + (v * threads).toInt()) % 2 == 0
                ) 1f else -1f
                val weave = warp * 0.5f + weft * 0.5f + checker * (warp - weft) * 0.35f
                val noise = 0.16f * valueNoise(u, v, 16, seed + 307)
                height[y * SIZE + x] = weave * 0.75f + noise
            }
        }
    }

    private fun bakeKraft(height: FloatArray) {
        val seed = 0x4B_52_41_46_5450_5045L
        for (y in 0 until SIZE) {
            for (x in 0 until SIZE) {
                val u = x / SIZE.toFloat()
                val v = y / SIZE.toFloat()
                val cell = (1f - abs(valueNoise(u, v, 14, seed + 401))) * 0.65f +
                    (1f - abs(valueNoise(u, v, 28, seed + 409))) * 0.35f
                val fiber = valueNoise(u, v, 48, seed + 419) -
                    valueNoise(u, v, 8, seed + 421)
                val grain = (hashUnit(hash2(x, y, seed + 431)) - 0.5f) * 0.35f
                height[y * SIZE + x] = cell * 0.6f + fiber * 0.45f + grain
            }
        }
    }

    private fun triangularWave(value: Float): Float {
        val phase = value - floor(value)
        return 1f - 4f * abs(phase - 0.5f)
    }

    private fun splatWrapped(
        height: FloatArray,
        cx: Float,
        cy: Float,
        radius: Float,
        amplitude: Float,
    ) {
        val r = radius.toInt().coerceAtLeast(1)
        val ix = cx.roundToInt()
        val iy = cy.roundToInt()
        for (dy in -r..r) {
            for (dx in -r..r) {
                val dist = sqrt(
                    (ix + dx - cx) * (ix + dx - cx) + (iy + dy - cy) * (iy + dy - cy),
                )
                if (dist > radius) continue
                val falloff = 1f - dist / radius
                val px = Math.floorMod(ix + dx, SIZE)
                val py = Math.floorMod(iy + dy, SIZE)
                height[py * SIZE + px] += amplitude * falloff
            }
        }
    }

    private fun valueNoise(u: Float, v: Float, period: Int, seed: Long): Float {
        val x = u * period
        val y = v * period
        val x0 = floor(x).toInt()
        val y0 = floor(y).toInt()
        val tx = smoothstep(x - x0)
        val ty = smoothstep(y - y0)
        val n00 = lattice(x0, y0, period, seed)
        val n10 = lattice(x0 + 1, y0, period, seed)
        val n01 = lattice(x0, y0 + 1, period, seed)
        val n11 = lattice(x0 + 1, y0 + 1, period, seed)
        val nx0 = n00 + (n10 - n00) * tx
        val nx1 = n01 + (n11 - n01) * tx
        return nx0 + (nx1 - nx0) * ty
    }

    private fun lattice(ix: Int, iy: Int, period: Int, seed: Long): Float {
        val wx = Math.floorMod(ix, period)
        val wy = Math.floorMod(iy, period)
        return hashUnit(hash2(wx, wy, seed)) * 2f - 1f
    }

    private fun smoothstep(t: Float): Float = t * t * t * (t * (t * 6f - 15f) + 10f)

    private fun hash2(x: Int, y: Int, seed: Long): Long {
        val hx = x.toLong() * -7046029254386353131L
        val hy = y.toLong() * -4658895280553007687L
        return hashU(seed xor (hx + java.lang.Long.rotateLeft(hy, 17)))
    }

    private fun hashU(value: Long): Long {
        var h = value
        h = (h xor (h ushr 30)) * -4658895280553007687L
        h = (h xor (h ushr 27)) * -7723592293110705685L
        return h xor (h ushr 31)
    }

    private fun hashUnit(value: Long): Float =
        ((value ushr 40).toFloat() / 16_777_215f).coerceIn(0f, 1f)

    private const val TAU = 6.2831855f
}
