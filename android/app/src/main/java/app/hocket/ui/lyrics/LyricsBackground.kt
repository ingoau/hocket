package app.hocket.ui.lyrics

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.BitmapShader
import android.graphics.RuntimeShader
import android.graphics.Shader
import android.os.Build
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.animation.core.withInfiniteAnimationFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Paint
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.SemanticsPropertyKey
import androidx.compose.ui.semantics.semantics
import app.hocket.ui.a11y.Contrast
import app.hocket.ui.a11y.LocalReducedMotion
import app.hocket.core.ArtworkSizes
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.components.artworkPlaceholderColour
import app.hocket.ui.theme.LocalThemeDarkScheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.delay

/**
 * Text colours over the lyrics background and the scrim that keeps them legible. The scrim is not a
 * fixed 35% black: it is computed from the brightest pixel of the blurred artwork texture (the warp
 * only resamples it) so that, over any artwork, in light and dark theme alike:
 * - lit lines (white) reach 4.5:1,
 * - secondary text ([SECONDARY_ALPHA]: background-vocal lines, translations, the offset row) 4.5:1,
 * - inactive main lines ([INACTIVE_ALPHA], 28 sp bold, i.e. large text) 3:1, and so the not yet
 *   sung part of the lit line ([UNSUNG_ALPHA]), a little brighter than the lines around it.
 */
object LyricsContrast {
    const val INACTIVE_ALPHA = 0.6f
    const val SECONDARY_ALPHA = 0.8f
    const val UNSUNG_ALPHA = 0.7f
    const val MIN_SCRIM = 0.35f
    val active = Color.White
    val inactive = Color.White.copy(alpha = INACTIVE_ALPHA)
    val secondary = Color.White.copy(alpha = SECONDARY_ALPHA)
    val unsung = Color.White.copy(alpha = UNSUNG_ALPHA)

    /** The least black scrim alpha (at least [MIN_SCRIM]) that meets every target over [brightest]. */
    fun scrimAlpha(brightest: Color): Float {
        var a = MIN_SCRIM
        while (a < 1f) {
            if (meets(Color.Black.copy(alpha = a).compositeOver(brightest))) return a
            a += 0.01f
        }
        return 1f
    }

    fun meets(background: Color): Boolean =
        Contrast.ratio(active, background) >= Contrast.TEXT &&
            Contrast.ratio(secondary, background) >= Contrast.TEXT &&
            Contrast.ratio(inactive, background) >= Contrast.LARGE_TEXT

    /** The brightest (highest relative luminance) pixel of [bitmap]. */
    fun brightest(bitmap: Bitmap): Color {
        val px = IntArray(bitmap.width * bitmap.height)
        bitmap.getPixels(px, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height)
        var best = Color.Black
        var bestL = -1f
        for (p in px) {
            val c = Color(p or (0xff shl 24))
            val l = c.luminance()
            if (l > bestL) { bestL = l; best = c }
        }
        return best
    }
}

/** Whether the background is animating right now (tests and the accessibility pass read this). */
val LyricsBackgroundAnimated = SemanticsPropertyKey<Boolean>("LyricsBackgroundAnimated")

/**
 * The Kawarp equivalent: a small artwork texture (Kawase-blurred once per track) fed to an AGSL
 * shader that warps it slowly. Falls back to the static blurred texture below Android 13 and
 * whenever battery saver, "animated background off" or reduced motion (animations removed) applies.
 * Stops animating when not visible. Darkened by the adaptive [LyricsContrast] scrim.
 */
@Composable
fun LyricsBackground(coverArt: String?, animated: Boolean, visible: Boolean, modifier: Modifier = Modifier, tag: String = "lyrics.background") {
    val client = LocalCoreClient.current
    val reducedMotion = LocalReducedMotion.current
    // No cover: the artwork placeholder's colour in the app's own dark scheme, so it reads as one.
    val noCover = artworkPlaceholderColour(LocalThemeDarkScheme.current, dark = true).toArgb()
    // Started afresh for each cover (produceState keeps one state across keys: the last cover's
    // texture would stay until the new one is ready, another song's art behind this one's, #147).
    // One prepared before (the skip swipe's neighbour, say) is there from the first frame, so a
    // backdrop that takes over from another of the same cover never shows a frame of nothing.
    val generation = app.hocket.ui.components.LocalArtworkEnv.current?.generation
    val key = coverArt?.let { "$generation@$it" }
    val preparedState = remember(coverArt, noCover) { mutableStateOf<Pair<Bitmap, Float>?>(key?.let { textures.get(it) }) }
    // Pin resumption to Main.immediate so returning from Dispatchers.Default never mutates
    // Compose state or sends snapshot apply notifications from a worker thread (which races
    // UnconfinedTestDispatcher / TestMonotonicFrameClock under Robolectric).
    LaunchedEffect(preparedState, key) {
        key?.let { textures.get(it) }?.let { preparedState.value = it; return@LaunchedEffect }
        withContext(Dispatchers.Main.immediate) {
            preparedState.value = withContext(Dispatchers.Default) {
                val path = coverArt?.let { client.artworkPath(it, ArtworkSizes.LIST) }
                val decoded = path?.let { BitmapFactory.decodeFile(it.removePrefix("file://"), BitmapFactory.Options().apply { inSampleSize = 2 }) }
                val src = decoded ?: placeholderTexture(noCover)
                val scaled = Bitmap.createScaledBitmap(src, 48, 48, true)
                if (scaled !== src) src.recycle()
                val tex = kawaseBlur(scaled, passes = 4)
                if (tex !== scaled) scaled.recycle()
                (tex to LyricsContrast.scrimAlpha(LyricsContrast.brightest(tex))).also {
                    // Not a placeholder: the real artwork replaces it once it is downloaded.
                    if (decoded != null && key != null) textures.put(key, it)
                }
            }
        }
    }
    val prepared by preparedState
    val (tex, scrim) = prepared ?: return
    var time by remember { mutableFloatStateOf(0f) }
    val shouldAnimate = animated && !reducedMotion && visible && Build.VERSION.SDK_INT >= 33
    val nativePaint = remember { android.graphics.Paint() }
    LaunchedEffect(shouldAnimate) {
        if (!shouldAnimate) return@LaunchedEffect
        // Resume smoothly from the frozen pose in the frame clock's own timebase instead of
        // snapping back to time 0 on play/pause.
        var start = Long.MIN_VALUE
        var last = 0L
        // ~15 fps: the warp is slow (`time * 0.12`) so 60 Hz was wasted composition. Between
        // updates it sleeps rather than waking every vsync to check the clock: a frame (or more)
        // short of the gap, so it is still the first frame past the gap that updates.
        while (true) {
            val updated = withInfiniteAnimationFrameNanos { now ->
                if (start == Long.MIN_VALUE) start = now - (time.toDouble() * 1_000_000_000.0).toLong()
                (now - last >= 66_000_000L).also {
                    if (it) {
                        time = (now - start) / 1_000_000_000f
                        last = now
                    }
                }
            }
            if (updated) delay(50)
        }
    }
    if (Build.VERSION.SDK_INT >= 33) {
        val shader = remember(tex) {
            RuntimeShader(WARP_SHADER).also {
                // A shader handed to a RuntimeShader doesn't inherit the paint's bitmap filtering:
                // left at FILTER_MODE_DEFAULT it samples nearest, and the 48 px texture showed as
                // blocks across the screen. The warp shader's B-spline taps rely on it being linear.
                val image = BitmapShader(tex, Shader.TileMode.MIRROR, Shader.TileMode.MIRROR).apply { filterMode = BitmapShader.FILTER_MODE_LINEAR }
                it.setInputShader("image", image)
                it.setFloatUniform("texSize", tex.width.toFloat(), tex.height.toFloat())
            }
        }
        // Still and showing: drawn into an offscreen layer that the renderer keeps, so whatever
        // redraws above it (lyrics, the seek bar) composites a cached texture instead of re-running
        // the full-screen warp shader every frame. Moving, the layer would be redrawn each frame
        // anyway; hidden (the player collapsed), it would hold a screen-sized texture for nothing.
        val still = !shouldAnimate && visible
        Canvas(modifier.fillMaxSize().graphicsLayer { compositingStrategy = if (still) CompositingStrategy.Offscreen else CompositingStrategy.Auto }
            .semantics { this[LyricsBackgroundAnimated] = shouldAnimate }.testTag(tag)) {
            shader.setFloatUniform("size", size.width, size.height)
            shader.setFloatUniform("time", time)
            nativePaint.shader = shader
            drawIntoCanvas { c ->
                c.nativeCanvas.drawRect(0f, 0f, size.width, size.height, nativePaint)
            }
            drawRect(Color.Black.copy(alpha = scrim))
        }
    } else {
        val shader = remember(tex) { BitmapShader(tex, Shader.TileMode.MIRROR, Shader.TileMode.MIRROR) }
        val matrix = remember { android.graphics.Matrix() }
        Canvas(modifier.fillMaxSize().semantics { this[LyricsBackgroundAnimated] = false }.testTag(tag)) {
            matrix.setScale(size.width / tex.width, size.height / tex.height)
            shader.setLocalMatrix(matrix)
            nativePaint.shader = shader
            nativePaint.isFilterBitmap = true
            drawIntoCanvas { c ->
                c.nativeCanvas.drawRect(0f, 0f, size.width, size.height, nativePaint)
            }
            drawRect(Color.Black.copy(alpha = scrim))
        }
    }
}

/**
 * Prepared textures (48 px, blurred) and their scrims by cover id: a few KB each, never recycled
 * (a shader may still draw one), so a handful is cheap to keep.
 */
private val textures = android.util.LruCache<String, Pair<Bitmap, Float>>(16)

private const val WARP_SHADER = """
uniform shader image;
uniform float2 size;
uniform float2 texSize;
uniform float time;
half4 main(float2 p) {
    float2 uv = p / size;
    float t = time * 0.12;
    float2 w = float2(sin(uv.y * 3.1 + t) * 0.09 + sin(uv.x * 2.3 - t * 0.7) * 0.05,
                      cos(uv.x * 2.7 - t) * 0.09 + sin(uv.y * 2.1 + t * 0.6) * 0.05);
    float2 q = 0.5 + (uv + w - 0.5) * 0.82;
    // Cubic B-spline sampling from four bilinear taps: the texture is stretched ~25-50x, where
    // plain bilinear leaves visible creases along the texel grid.
    float2 st = q * texSize - 0.5;
    float2 i = floor(st);
    float2 f = st - i;
    float2 f2 = f * f;
    float2 f3 = f2 * f;
    float2 w0 = (1.0 - f) * (1.0 - f) * (1.0 - f) / 6.0;
    float2 w1 = (4.0 - 6.0 * f2 + 3.0 * f3) / 6.0;
    float2 w3 = f3 / 6.0;
    float2 w2 = 1.0 - w0 - w1 - w3;
    float2 s0 = w0 + w1;
    float2 s1 = w2 + w3;
    float2 p0 = i - 0.5 + w1 / s0;
    float2 p1 = i + 1.5 + w3 / s1;
    float4 c = s0.x * s0.y * float4(image.eval(float2(p0.x, p0.y)))
             + s1.x * s0.y * float4(image.eval(float2(p1.x, p0.y)))
             + s0.x * s1.y * float4(image.eval(float2(p0.x, p1.y)))
             + s1.x * s1.y * float4(image.eval(float2(p1.x, p1.y)));
    return half4(c);
}
"""

/** A few passes of a 5-tap Kawase-style blur on a tiny bitmap; unrolled for zero per-pixel allocations. */
fun kawaseBlur(src: Bitmap, passes: Int): Bitmap {
    val current = src.copy(Bitmap.Config.ARGB_8888, true)
    val w = current.width
    val h = current.height
    val wMax = w - 1
    val hMax = h - 1
    var a = IntArray(w * h)
    var b = IntArray(w * h)
    current.getPixels(a, 0, w, 0, 0, w, h)
    for (pass in 0 until passes) {
        val r = pass + 1
        for (y in 0 until h) {
            val row = y * w
            val yLo = (y - r).coerceAtLeast(0) * w
            val yHi = (y + r).coerceAtMost(hMax) * w
            for (x in 0 until w) {
                val xLo = (x - r).coerceAtLeast(0)
                val xHi = (x + r).coerceAtMost(wMax)
                val c0 = a[row + x]
                val c1 = a[yLo + xLo]
                val c2 = a[yLo + xHi]
                val c3 = a[yHi + xLo]
                val c4 = a[yHi + xHi]
                val rr = ((c0 ushr 16) and 0xff) + ((c1 ushr 16) and 0xff) + ((c2 ushr 16) and 0xff) + ((c3 ushr 16) and 0xff) + ((c4 ushr 16) and 0xff)
                val gg = ((c0 ushr 8) and 0xff) + ((c1 ushr 8) and 0xff) + ((c2 ushr 8) and 0xff) + ((c3 ushr 8) and 0xff) + ((c4 ushr 8) and 0xff)
                val bb = (c0 and 0xff) + (c1 and 0xff) + (c2 and 0xff) + (c3 and 0xff) + (c4 and 0xff)
                b[row + x] = (0xff shl 24) or ((rr / 5) shl 16) or ((gg / 5) shl 8) or (bb / 5)
            }
        }
        val tmp = a; a = b; b = tmp
    }
    current.setPixels(a, 0, w, 0, 0, w, h)
    return current
}

private fun placeholderTexture(colour: Int): Bitmap =
    Bitmap.createBitmap(48, 48, Bitmap.Config.ARGB_8888).apply { eraseColor(colour) }
