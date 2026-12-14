package app.hocket.ui.theme

import android.os.Build
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialExpressiveTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.MotionScheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.expressiveLightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.hocket.core.SettingKeys
import app.hocket.core.client.CoreClient
import app.hocket.ui.a11y.LocalReducedMotion
import app.hocket.ui.a11y.rememberReducedMotion
import app.hocket.ui.player.resolveNowPlayingSeed
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlin.math.roundToInt

/** The accent colour the app's scheme is built from when it comes from artwork (what's playing, or a preview), else null. */
val LocalArtworkSeed = compositionLocalOf<Color?> { null }

/** Whether the app is in dark mode after applying the theme setting. */
val LocalDarkTheme = compositionLocalOf { false }

/**
 * The app's own colours in the dark theme (the picked accent, else the wallpaper's), whatever the
 * theme setting: what the always-dark player surfaces wear for a track without a cover.
 */
val LocalThemeDarkScheme = compositionLocalOf<ColorScheme> { darkColorScheme() }

/**
 * The playing track's cover and its seed colour as the theme works them out ([ArtworkColors.NoArtwork]
 * for a cover with no colour, read with [fromArtwork]); null above the theme or with no client.
 */
class NowPlayingSeed(val coverArt: String?, val seed: Color?)
val LocalNowPlayingSeed = compositionLocalOf<NowPlayingSeed?> { null }

/** A setter the now-playing sheet uses to preview a cover's colours across the whole tree (with colour from artwork off). */
class ArtworkSeedState { var seed: Color? by mutableStateOf(null) }
val LocalArtworkSeedState = compositionLocalOf { ArtworkSeedState() }

/**
 * Material 3 Expressive theme: expressive colour scheme, expressive motion scheme, and the system
 * font on an expressive type scale. The colours come from, in order: the playing artwork (with
 * `display.dynamicColour` on; while a new cover's seed is worked out the last one holds), a cover
 * the now-playing sheet previews (with it off), a picked accent (`display.accent`), then the
 * wallpaper on Android 12+. `display.dynamicColour` only gates the artwork: turning it off falls
 * back to the accent or the wallpaper, not the stock scheme.
 */
@Composable
fun HocketTheme(client: CoreClient?, content: @Composable () -> Unit) {
    val settings = client?.settings?.collectAsStateWithLifecycle()?.value ?: emptyMap()
    // Registry keys: display.theme (system|light|dark), display.accent (null or #RRGGBB), display.dynamicColour (bool: colour from artwork).
    val themeSetting = settings[SettingKeys.DISPLAY_THEME]?.value?.trim()?.trim('"') ?: "system"
    val accentSetting = settings[SettingKeys.DISPLAY_ACCENT]?.value?.trim()?.trim('"')?.takeIf { it.isNotEmpty() && it != "null" }
    val accent = remember(accentSetting) {
        accentSetting?.let { runCatching { Color(android.graphics.Color.parseColor(if (it.startsWith("#")) it else "#$it")) }.getOrNull() }
    }
    val dynamicColour = settings[SettingKeys.DISPLAY_DYNAMIC_COLOUR]?.value?.trim() != "false"
    val dark = when (themeSetting) { "light" -> false; "dark" -> true; else -> isSystemInDarkTheme() }
    val context = LocalContext.current
    val seedState = remember { ArtworkSeedState() }
    // Only the cover: the entry changes far more often (a star, a rating, the queue), and each
    // recomposition here hands the whole tree a new scheme.
    val playing = client?.let { c ->
        val cover by remember(c) { c.nowPlaying.map { it?.track?.coverArt }.distinctUntilChanged() }.collectAsStateWithLifecycle(c.nowPlaying.value?.track?.coverArt)
        val seed = resolveNowPlayingSeed(cover, c)
        remember(cover, seed) { NowPlayingSeed(cover, seed) }
    }
    // Debounce dynamic cover seed changes so rapid track skipping does not churn the whole app's
    // root theme through intermediate covers; initial colour and clearing apply at once.
    var settledPlayingSeed by remember { mutableStateOf(playing?.seed) }
    LaunchedEffect(playing?.seed, dynamicColour) {
        val next = playing?.seed
        if (!dynamicColour || next == null || settledPlayingSeed == null) {
            settledPlayingSeed = next
        } else if (next != settledPlayingSeed) {
            kotlinx.coroutines.delay(THEME_SETTLE_MS)
            settledPlayingSeed = next
        }
    }
    // A preview only means something with colour from artwork off; turning it on drops one.
    LaunchedEffect(dynamicColour) { if (dynamicColour) seedState.seed = null }
    // A coverless track's seed (ArtworkColors.NoArtwork) goes through the debounce like any other,
    // so skipping through a mix doesn't churn the theme, and only then means the theme's own colours.
    val artworkSeed = if (dynamicColour) settledPlayingSeed.fromArtwork else seedState.seed
    val themeDarkScheme = remember(accent) { accent?.let { ArtworkColors.scheme(it, dark = true) } ?: baseScheme(true, context) }
    val scheme: ColorScheme = remember(dark, accent, artworkSeed) {
        when {
            artworkSeed != null -> ArtworkColors.scheme(artworkSeed, dark)
            accent != null -> ArtworkColors.scheme(accent, dark)
            else -> baseScheme(dark, context)
        }
    }
    val reducedMotion = rememberReducedMotion()
    val motionScheme = remember { MotionScheme.expressive() }
    val baseTypography = MaterialTheme.typography
    val typography = remember(baseTypography) { expressiveTypography(baseTypography) }
    CompositionLocalProvider(LocalDarkTheme provides dark, LocalArtworkSeedState provides seedState, LocalArtworkSeed provides artworkSeed, LocalNowPlayingSeed provides playing, LocalThemeDarkScheme provides themeDarkScheme, LocalReducedMotion provides reducedMotion) {
        MaterialExpressiveTheme(
            colorScheme = animatedScheme(scheme, reducedMotion),
            motionScheme = motionScheme,
            typography = typography,
        ) {
            // Text outside any Surface (most pages sit straight on the window) in the scheme's
            // on-background, not the platform's default black.
            CompositionLocalProvider(androidx.compose.material3.LocalContentColor provides MaterialTheme.colorScheme.onBackground, content = content)
        }
    }
}

/**
 * [target] crossfaded in [SCHEME_CROSSFADE_STEPS] discrete steps over [SCHEME_CROSSFADE_MS] ms.
 *
 * Material 3 provides `ColorScheme` via `staticCompositionLocalOf`, so changing it invalidates the
 * entire subtree. Driving 48 per-frame `animateColorAsState` springs rebuilt the whole app 25–60
 * times per skip; stepping a single progress animatable keeps a smooth colour transition while
 * capping full-tree recompositions to [SCHEME_CROSSFADE_STEPS].
 */
@Composable
internal fun animatedScheme(target: ColorScheme, reducedMotion: Boolean): ColorScheme {
    if (reducedMotion) return target
    var from by remember { mutableStateOf(target) }
    var to by remember { mutableStateOf(target) }
    val progress = remember { Animatable(1f) }
    LaunchedEffect(target) {
        if (target == to) return@LaunchedEffect
        val current = lerpColorScheme(from, to, progress.value)
        from = current
        to = target
        progress.snapTo(0f)
        progress.animateTo(1f, tween(SCHEME_CROSSFADE_MS, easing = FastOutSlowInEasing))
    }
    val step by remember {
        derivedStateOf { (progress.value * SCHEME_CROSSFADE_STEPS).roundToInt() }
    }
    return remember(from, to, step) {
        when {
            step <= 0 -> from
            step >= SCHEME_CROSSFADE_STEPS -> to
            else -> lerpColorScheme(from, to, step / SCHEME_CROSSFADE_STEPS.toFloat())
        }
    }
}

internal fun lerpColorScheme(a: ColorScheme, b: ColorScheme, t: Float): ColorScheme = a.copy(
    primary = lerp(a.primary, b.primary, t),
    onPrimary = lerp(a.onPrimary, b.onPrimary, t),
    primaryContainer = lerp(a.primaryContainer, b.primaryContainer, t),
    onPrimaryContainer = lerp(a.onPrimaryContainer, b.onPrimaryContainer, t),
    inversePrimary = lerp(a.inversePrimary, b.inversePrimary, t),
    secondary = lerp(a.secondary, b.secondary, t),
    onSecondary = lerp(a.onSecondary, b.onSecondary, t),
    secondaryContainer = lerp(a.secondaryContainer, b.secondaryContainer, t),
    onSecondaryContainer = lerp(a.onSecondaryContainer, b.onSecondaryContainer, t),
    tertiary = lerp(a.tertiary, b.tertiary, t),
    onTertiary = lerp(a.onTertiary, b.onTertiary, t),
    tertiaryContainer = lerp(a.tertiaryContainer, b.tertiaryContainer, t),
    onTertiaryContainer = lerp(a.onTertiaryContainer, b.onTertiaryContainer, t),
    background = lerp(a.background, b.background, t),
    onBackground = lerp(a.onBackground, b.onBackground, t),
    surface = lerp(a.surface, b.surface, t),
    onSurface = lerp(a.onSurface, b.onSurface, t),
    surfaceVariant = lerp(a.surfaceVariant, b.surfaceVariant, t),
    onSurfaceVariant = lerp(a.onSurfaceVariant, b.onSurfaceVariant, t),
    surfaceTint = lerp(a.surfaceTint, b.surfaceTint, t),
    inverseSurface = lerp(a.inverseSurface, b.inverseSurface, t),
    inverseOnSurface = lerp(a.inverseOnSurface, b.inverseOnSurface, t),
    error = lerp(a.error, b.error, t),
    onError = lerp(a.onError, b.onError, t),
    errorContainer = lerp(a.errorContainer, b.errorContainer, t),
    onErrorContainer = lerp(a.onErrorContainer, b.onErrorContainer, t),
    outline = lerp(a.outline, b.outline, t),
    outlineVariant = lerp(a.outlineVariant, b.outlineVariant, t),
    scrim = lerp(a.scrim, b.scrim, t),
    surfaceBright = lerp(a.surfaceBright, b.surfaceBright, t),
    surfaceDim = lerp(a.surfaceDim, b.surfaceDim, t),
    surfaceContainer = lerp(a.surfaceContainer, b.surfaceContainer, t),
    surfaceContainerHigh = lerp(a.surfaceContainerHigh, b.surfaceContainerHigh, t),
    surfaceContainerHighest = lerp(a.surfaceContainerHighest, b.surfaceContainerHighest, t),
    surfaceContainerLow = lerp(a.surfaceContainerLow, b.surfaceContainerLow, t),
    surfaceContainerLowest = lerp(a.surfaceContainerLowest, b.surfaceContainerLowest, t),
    primaryFixed = lerp(a.primaryFixed, b.primaryFixed, t),
    primaryFixedDim = lerp(a.primaryFixedDim, b.primaryFixedDim, t),
    onPrimaryFixed = lerp(a.onPrimaryFixed, b.onPrimaryFixed, t),
    onPrimaryFixedVariant = lerp(a.onPrimaryFixedVariant, b.onPrimaryFixedVariant, t),
    secondaryFixed = lerp(a.secondaryFixed, b.secondaryFixed, t),
    secondaryFixedDim = lerp(a.secondaryFixedDim, b.secondaryFixedDim, t),
    onSecondaryFixed = lerp(a.onSecondaryFixed, b.onSecondaryFixed, t),
    onSecondaryFixedVariant = lerp(a.onSecondaryFixedVariant, b.onSecondaryFixedVariant, t),
    tertiaryFixed = lerp(a.tertiaryFixed, b.tertiaryFixed, t),
    tertiaryFixedDim = lerp(a.tertiaryFixedDim, b.tertiaryFixedDim, t),
    onTertiaryFixed = lerp(a.onTertiaryFixed, b.onTertiaryFixed, t),
    onTertiaryFixedVariant = lerp(a.onTertiaryFixedVariant, b.onTertiaryFixedVariant, t),
)

private const val THEME_SETTLE_MS = 280L
private const val SCHEME_CROSSFADE_MS = 300
private const val SCHEME_CROSSFADE_STEPS = 5

/** The wallpaper's (Material You) scheme on Android 12+, otherwise the stock expressive scheme. */
private fun baseScheme(dark: Boolean, context: android.content.Context): ColorScheme =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
        if (dark) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
    } else {
        if (dark) darkColorScheme() else expressiveLightColorScheme()
    }
