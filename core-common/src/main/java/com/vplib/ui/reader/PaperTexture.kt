package com.vplib.ui.reader

import android.graphics.Bitmap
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
import kotlin.math.cos
import kotlin.math.floor
import kotlin.math.roundToInt
import kotlin.math.sin

/**
 * Procedural paper-grain overlay mirroring the Rust `paper_baker` pipeline.
 *
 * A seamless grayscale height field (512px equivalent, baked once per material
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

private object PaperTextureTiles {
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
        when (id) {
            "xuan" -> bakeXuan(heights)
            "laid" -> bakeLaid(heights)
            "linen" -> bakeLinen(heights)
            "kraft" -> bakeKraft(heights)
            else -> bakeCotton(heights)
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
                val dist = kotlin.math.sqrt(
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
