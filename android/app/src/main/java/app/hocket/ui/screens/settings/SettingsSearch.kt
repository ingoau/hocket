package app.hocket.ui.screens.settings

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.foundation.ScrollState
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import app.hocket.R
import app.hocket.ui.components.segmentedListColors
import app.hocket.ui.icons.HocketIcons
import app.hocket.ui.nav.Route
import kotlinx.coroutines.delay

/**
 * One setting a person might search for: its row's stable [tag] (see [settingTag]), the category
 * whose screen it is on (or whose submenu [route] holds it), and the strings it is found by — the
 * row's own [label] and [body] (so the index reads the way the page does) and [keywords], the words
 * people search with that the labels don't use ("dark mode", "bass").
 */
data class SettingEntry(val tag: String, val category: SettingsCategory, val label: Int, val body: Int? = null, val keywords: Int? = null, val route: Route? = null)

/** Every searchable setting, in the order the categories list them. */
val SETTINGS_INDEX: List<SettingEntry> = listOf(
    SettingEntry("server.syncNow", SettingsCategory.Account, R.string.settings_sync_now, keywords = R.string.settings_search_kw_server),
    SettingEntry("server.fullSync", SettingsCategory.Account, R.string.settings_full_sync, keywords = R.string.settings_search_kw_server),
    SettingEntry("account.logOut", SettingsCategory.Account, R.string.settings_log_out, keywords = R.string.settings_search_kw_server),
    SettingEntry("sync.master", SettingsCategory.Account, R.string.settings_sync_master, R.string.settings_sync_master_body),
    SettingEntry("library.syncIntervalMinutes", SettingsCategory.Account, R.string.settings_sync_interval, keywords = R.string.settings_search_kw_sync),
    SettingEntry("library.fullReconcileDays", SettingsCategory.Account, R.string.settings_full_reconcile, keywords = R.string.settings_search_kw_sync),
    SettingEntry("search.includeServer", SettingsCategory.Account, R.string.settings_search_include_server, R.string.settings_search_include_server_body, R.string.settings_search_kw_sync),
    SettingEntry("display.theme", SettingsCategory.Appearance, R.string.settings_theme, keywords = R.string.settings_search_kw_theme),
    SettingEntry("display.accent", SettingsCategory.Appearance, R.string.settings_accent, keywords = R.string.settings_search_kw_accent),
    SettingEntry("display.artworkColour", SettingsCategory.Appearance, R.string.settings_accent_artwork, keywords = R.string.settings_search_kw_accent),
    SettingEntry("display.immersiveArtwork", SettingsCategory.Appearance, R.string.settings_immersive, R.string.settings_immersive_body, R.string.settings_search_kw_artwork),
    SettingEntry("display.animatedBackground", SettingsCategory.Appearance, R.string.settings_animated_background, R.string.settings_animated_background_body),
    SettingEntry("display.playerRating", SettingsCategory.Appearance, R.string.settings_player_rating, R.string.settings_player_rating_body, R.string.settings_search_kw_rating),
    SettingEntry("customise.bottomBar", SettingsCategory.Appearance, R.string.settings_bottom_bar, keywords = R.string.settings_search_kw_customise),
    SettingEntry("display.floatingNavBar", SettingsCategory.Appearance, R.string.settings_floating_nav_bar, R.string.settings_floating_nav_bar_body, R.string.settings_search_kw_floating_nav_bar),
    SettingEntry("display.albumTrackArtists", SettingsCategory.Appearance, R.string.settings_album_track_artists, R.string.settings_album_track_artists_body, R.string.settings_search_kw_album_artists),
    SettingEntry("library.playlistFolders", SettingsCategory.Appearance, R.string.settings_playlist_folders, R.string.settings_playlist_folders_body, R.string.settings_search_kw_playlist_folders),
    SettingEntry("swipe.quickMenus", SettingsCategory.Controls, R.string.settings_quick_menus, R.string.settings_quick_menus_body, R.string.settings_search_kw_quick_menus),
    SettingEntry("customise.swipe", SettingsCategory.Controls, R.string.settings_swipe_actions, keywords = R.string.settings_search_kw_customise),
    SettingEntry("customise.playerSwipeUp", SettingsCategory.Controls, R.string.settings_player_swipe_up, R.string.settings_player_swipe_up_body, R.string.settings_search_kw_player_swipe_up),
    SettingEntry("customise.itemMenuSection", SettingsCategory.Controls, R.string.settings_item_menus, keywords = R.string.settings_search_kw_item_menu),
    SettingEntry("customise.mediaSessionSection", SettingsCategory.Controls, R.string.settings_media_buttons, keywords = R.string.settings_search_kw_media),
    SettingEntry("widget.add", SettingsCategory.Controls, R.string.settings_widget_add, keywords = R.string.settings_search_kw_widget),
    SettingEntry("home.shortcuts", SettingsCategory.Controls, R.string.settings_shortcuts, keywords = R.string.settings_search_kw_widget),
    SettingEntry("queue.autoplay", SettingsCategory.Playback, R.string.settings_autoplay, keywords = R.string.settings_search_kw_queue),
    SettingEntry("playback.resumeAlbums", SettingsCategory.Playback, R.string.settings_resume_albums, R.string.settings_resume_albums_body, R.string.settings_search_kw_resume),
    SettingEntry("queue.section", SettingsCategory.Playback, R.string.settings_queue_section, keywords = R.string.settings_search_kw_queue),
    SettingEntry("queue.savedCap", SettingsCategory.Playback, R.string.settings_saved_cap, keywords = R.string.settings_search_kw_queue),
    SettingEntry("audio.replayGain", SettingsCategory.Audio, R.string.settings_replay_gain, keywords = R.string.settings_search_kw_volume),
    SettingEntry("audio.preamp", SettingsCategory.Audio, R.string.settings_preamp, keywords = R.string.settings_search_kw_volume),
    SettingEntry("audio.normalisation", SettingsCategory.Audio, R.string.settings_normalisation, keywords = R.string.settings_search_kw_volume),
    SettingEntry("audio.gapless", SettingsCategory.Audio, R.string.settings_gapless, keywords = R.string.settings_search_kw_gapless),
    SettingEntry("audio.transitions", SettingsCategory.Audio, R.string.settings_transitions, keywords = R.string.settings_search_kw_transitions),
    SettingEntry("audio.eq", SettingsCategory.Audio, R.string.settings_eq, keywords = R.string.settings_search_kw_eq),
    SettingEntry("audio.systemEq", SettingsCategory.Audio, R.string.settings_system_eq, R.string.settings_system_eq_body, R.string.settings_search_kw_eq),
    SettingEntry("audio.output", SettingsCategory.Audio, R.string.settings_output_device, keywords = R.string.settings_search_kw_output),
    SettingEntry("lyrics.external", SettingsCategory.Lyrics, R.string.settings_external_lyrics, R.string.settings_external_lyrics_privacy, R.string.settings_search_kw_lyrics),
    SettingEntry("lyrics.playerLine", SettingsCategory.Lyrics, R.string.settings_lyrics_player_line, R.string.settings_lyrics_player_line_body, R.string.settings_search_kw_lyrics),
    SettingEntry("lyrics.defaultOffsetMs", SettingsCategory.Lyrics, R.string.settings_lyrics_default_offset, keywords = R.string.settings_search_kw_lyrics),
    SettingEntry("ratings.loveThreshold", SettingsCategory.Library, R.string.settings_love_threshold, keywords = R.string.settings_search_kw_rating),
    SettingEntry("open.filters", SettingsCategory.Library, R.string.nav_filters),
    SettingEntry("open.stats", SettingsCategory.Library, R.string.nav_stats),
    SettingEntry("open.shares", SettingsCategory.Library, R.string.shares_title, R.string.shares_settings_body, R.string.settings_search_kw_shares),
    SettingEntry("network.offlineMode", SettingsCategory.Data, R.string.settings_offline_mode, R.string.settings_offline_mode_body, R.string.settings_search_kw_offline),
    SettingEntry("network.dataSaver", SettingsCategory.Data, R.string.settings_data_saver, R.string.settings_data_saver_body, R.string.settings_search_kw_data),
    SettingEntry("downloads.wifiOnly", SettingsCategory.Data, R.string.settings_downloads_wifi_only, R.string.settings_downloads_wifi_only_body, R.string.settings_search_kw_data),
    SettingEntry("storage.prefetchOnMobileData", SettingsCategory.Data, R.string.settings_prefetch_mobile, R.string.settings_prefetch_mobile_body, R.string.settings_search_kw_data),
    SettingEntry("transcoding.default", SettingsCategory.Data, R.string.settings_transcoding_wifi, R.string.settings_cannot_decode, R.string.settings_search_kw_transcoding),
    SettingEntry("transcoding.metered", SettingsCategory.Data, R.string.settings_transcoding_metered, R.string.settings_cannot_decode, R.string.settings_search_kw_transcoding),
    SettingEntry("open.downloads", SettingsCategory.Storage, R.string.nav_downloads, keywords = R.string.settings_search_kw_storage),
    SettingEntry("storage.warnThreshold", SettingsCategory.Storage, R.string.downloads_threshold, keywords = R.string.settings_search_kw_storage),
    SettingEntry("storage.cacheUsage", SettingsCategory.Storage, R.string.settings_cache_in_use, keywords = R.string.settings_search_kw_cache),
    SettingEntry("storage.cacheMaxBytes", SettingsCategory.Storage, R.string.settings_cache_budget, R.string.settings_cache_budget_body, R.string.settings_search_kw_cache),
    SettingEntry("storage.dataSaved", SettingsCategory.Storage, R.string.settings_data_saved, keywords = R.string.settings_search_kw_data),
    SettingEntry("storage.clearCache", SettingsCategory.Storage, R.string.downloads_clear_cache, keywords = R.string.settings_search_kw_cache),
    SettingEntry("storage.clearLyricsCache", SettingsCategory.Storage, R.string.settings_clear_lyrics_cache, R.string.settings_clear_lyrics_cache_body, R.string.settings_search_kw_lyrics_cache),
    SettingEntry("battery.level", SettingsCategory.Battery, R.string.settings_battery_saver, R.string.settings_battery_body, R.string.settings_search_kw_battery),
    SettingEntry("battery.customise", SettingsCategory.Battery, R.string.settings_battery_customise, R.string.settings_battery_customise_body, R.string.settings_search_kw_battery_customise),
    SettingEntry("battery.autoEngage", SettingsCategory.Battery, R.string.settings_battery_auto, keywords = R.string.settings_search_kw_battery),
    SettingEntry("battery.autoLevel", SettingsCategory.Battery, R.string.settings_battery_auto_level, keywords = R.string.settings_search_kw_battery),
    SettingEntry("connect.lan", SettingsCategory.Connect, R.string.settings_lan_discovery, keywords = R.string.settings_search_kw_connect),
    SettingEntry("connect.headphone_handoff", SettingsCategory.Connect, R.string.settings_headphone_handoff, R.string.settings_headphone_handoff_body, R.string.settings_search_kw_headphone_handoff),
    SettingEntry("media.externalControl", SettingsCategory.Connect, R.string.settings_external_control, R.string.settings_external_control_summary, R.string.settings_search_kw_media),
    SettingEntry("connect.coordinator", SettingsCategory.Connect, R.string.coordinator_section, keywords = R.string.settings_search_kw_coordinator),
    SettingEntry("coordinator.joinKey", SettingsCategory.Connect, R.string.coordinator_join_link, keywords = R.string.settings_search_kw_join_link),
    SettingEntry("connect.pebble", SettingsCategory.Connect, R.string.settings_category_pebble, keywords = R.string.settings_search_kw_pebble),
    SettingEntry("pebble.watchapp", SettingsCategory.Connect, R.string.pebble_watchapp, keywords = R.string.settings_search_kw_pebble, route = Route.SettingsPebble),
    SettingEntry("pebble.touchNavigation", SettingsCategory.Connect, R.string.pebble_touch_navigation, keywords = R.string.settings_search_kw_pebble, route = Route.SettingsPebble),
    SettingEntry("pebble.buttonsOnly", SettingsCategory.Connect, R.string.pebble_buttons_only, keywords = R.string.settings_search_kw_pebble, route = Route.SettingsPebble),
    SettingEntry("pebble.menuTimeoutSeconds", SettingsCategory.Connect, R.string.pebble_menu_timeout, keywords = R.string.settings_search_kw_pebble, route = Route.SettingsPebble),
    SettingEntry("pebble.showVolumeControls", SettingsCategory.Connect, R.string.pebble_volume_controls, keywords = R.string.settings_search_kw_pebble, route = Route.SettingsPebble),
    SettingEntry("pebble.showProgressBar", SettingsCategory.Connect, R.string.pebble_progress_bar, keywords = R.string.settings_search_kw_pebble, route = Route.SettingsPebble),
    SettingEntry("pebble.showAlbumArt", SettingsCategory.Connect, R.string.pebble_album_art, keywords = R.string.settings_search_kw_pebble, route = Route.SettingsPebble),
    SettingEntry("pebble.autoOpen", SettingsCategory.Connect, R.string.pebble_auto_open, keywords = R.string.settings_search_kw_pebble, route = Route.SettingsPebble),
    SettingEntry("pebble.closeWhenPausedMinutes", SettingsCategory.Connect, R.string.pebble_close_when_paused, keywords = R.string.settings_search_kw_pebble, route = Route.SettingsPebble),
    SettingEntry("backup.includeSecrets", SettingsCategory.Backup, R.string.settings_export_with_secrets, keywords = R.string.settings_search_kw_backup),
    SettingEntry("backup.export", SettingsCategory.Backup, R.string.settings_export_config, keywords = R.string.settings_search_kw_backup),
    SettingEntry("backup.import", SettingsCategory.Backup, R.string.settings_import_config, keywords = R.string.settings_search_kw_backup),
    SettingEntry("backup.diagnostics", SettingsCategory.Backup, R.string.settings_copy_diagnostics, keywords = R.string.settings_search_kw_diagnostics),
    SettingEntry("server.refresh", SettingsCategory.Advanced, R.string.settings_refresh_server, R.string.settings_refresh_server_body, R.string.settings_search_kw_refresh),
    SettingEntry("developer.mode", SettingsCategory.Advanced, R.string.settings_developer_mode, R.string.settings_developer_mode_body, R.string.settings_search_kw_diagnostics),
    SettingEntry("developer.tools", SettingsCategory.Advanced, R.string.settings_developer_tools, R.string.settings_developer_tools_search, R.string.settings_search_kw_profiles),
    SettingEntry("developer.open", SettingsCategory.Advanced, R.string.settings_developer_diagnostics, R.string.settings_developer_diagnostics_body, R.string.settings_search_kw_diagnostics),
)

/** Keywords for a whole category, so "logs" finds Backup & diagnostics. */
private val CATEGORY_KEYWORDS: Map<SettingsCategory, Int> = mapOf(
    SettingsCategory.Account to R.string.settings_search_kw_server,
    SettingsCategory.Data to R.string.settings_search_kw_transcoding,
    SettingsCategory.Storage to R.string.settings_search_kw_storage,
    SettingsCategory.Connect to R.string.settings_search_kw_connect,
    SettingsCategory.Controls to R.string.settings_search_kw_controls,
    SettingsCategory.Backup to R.string.settings_search_kw_backup,
    SettingsCategory.Advanced to R.string.settings_search_kw_diagnostics,
    SettingsCategory.About to R.string.settings_search_kw_about,
)

/** A search result: a whole category ([tag] null) or one setting on its screen (or submenu [route]). */
data class SettingsHit(val category: SettingsCategory, val label: String, val tag: String? = null, val route: Route? = null)

/** Lower case without accents, so "equaliser" and "Égaliseur" compare plainly. */
private fun fold(s: String): String = java.text.Normalizer.normalize(s, java.text.Normalizer.Form.NFD).replace(Regex("\\p{Mn}+"), "").lowercase()

/**
 * Every word of [query] must appear in the entry (its label, body, keywords or category name). A
 * label that starts with the query ranks first, then a label holding every word, then the rest; a
 * category comes before its settings at the same rank. [str] resolves a string resource and
 * [categoryTitle] names a category. Empty for a blank query.
 */
fun searchSettings(query: String, str: (Int) -> String, categoryTitle: (SettingsCategory) -> String): List<SettingsHit> {
    val words = fold(query).split(Regex("\\s+")).filter { it.isNotEmpty() }
    if (words.isEmpty()) return emptyList()
    val q = words.joinToString(" ")
    data class Scored(val hit: SettingsHit, val score: Int, val order: Int)
    val out = mutableListOf<Scored>()
    fun consider(hit: SettingsHit, haystack: String, order: Int) {
        val label = fold(hit.label)
        val all = label + " " + fold(haystack)
        if (!words.all { it in all }) return
        val score = if (label.startsWith(q)) 0 else if (words.all { it in label }) 1 else 2
        out += Scored(hit, score, order)
    }
    SettingsCategory.entries.forEachIndexed { i, c ->
        consider(SettingsHit(c, categoryTitle(c)), CATEGORY_KEYWORDS[c]?.let(str).orEmpty(), i * 100)
    }
    SETTINGS_INDEX.forEachIndexed { i, e ->
        val haystack = listOfNotNull(e.body?.let(str), e.keywords?.let(str), categoryTitle(e.category)).joinToString(" ")
        consider(SettingsHit(e.category, str(e.label), e.tag, e.route), haystack, e.category.ordinal * 100 + 1 + i)
    }
    return out.sortedWith(compareBy({ it.score }, { it.order })).map { it.hit }
}

/**
 * The setting a search picked, for the screen it opens: set just before navigating, taken (once) by
 * that screen's [SubScreen], which scrolls to the row and highlights it.
 */
object SettingsJump {
    private var pending: String? = null
    fun request(tag: String?) { pending = tag }
    fun take(): String? = pending.also { pending = null }
}

/** The picked row on a settings screen: where it sits once laid out, and whether it is still highlighted. */
@Stable
class JumpTarget(val tag: String) {
    var containerCoords by mutableStateOf<LayoutCoordinates?>(null)
    var anchorCoords by mutableStateOf<LayoutCoordinates?>(null)
    var highlighted by mutableStateOf(true)
    val focus = FocusRequester()
}

val LocalJumpTarget = compositionLocalOf<JumpTarget?> { null }

/**
 * Marks the row whose stable id is [tag] as a jump target: when it is the one a search picked, it
 * reports where it is (for the screen to scroll to), takes focus, and is tinted for a moment.
 * Inside a segmented container [rounded] is false so the container's own shape clips the tint;
 * on standalone headings [rounded] gives the tint rounded corners.
 */
@Composable
fun Modifier.settingAnchor(tag: String?, rounded: Boolean = false): Modifier {
    val target = LocalJumpTarget.current
    if (tag == null || target == null || target.tag != tag) return this
    val tint by animateColorAsState(if (target.highlighted) MaterialTheme.colorScheme.primary.copy(alpha = 0.14f) else Color.Transparent, tween(600), label = "settingHighlight")
    return this.onGloballyPositioned { if (target.anchorCoords == null) target.anchorCoords = it }
        .background(tint, if (rounded) MaterialTheme.shapes.large else RectangleShape)
        .focusRequester(target.focus)
}

/** Scrolls [scroll] to the picked row once it is laid out, focuses it, and fades the highlight. */
@Composable
internal fun JumpEffect(target: JumpTarget?, scroll: ScrollState) {
    target ?: return
    val margin = with(LocalDensity.current) { 96.dp.toPx() }
    val container = target.containerCoords
    val anchor = target.anchorCoords
    LaunchedEffect(container, anchor) {
        if (container == null || anchor == null || !container.isAttached || !anchor.isAttached) return@LaunchedEffect
        val y = container.localPositionOf(anchor, Offset.Zero).y
        scroll.animateScrollTo((y - margin).toInt().coerceAtLeast(0))
        runCatching { target.focus.requestFocus() }
        delay(HIGHLIGHT_MS)
        target.highlighted = false
    }
}

private const val HIGHLIGHT_MS = 1_800L

/** The M3 search bar at the top of Settings: a full-round 56dp field on the highest container. */
@Composable
internal fun SettingsSearchField(query: String, onQuery: (String) -> Unit, onSubmit: () -> Unit, modifier: Modifier = Modifier) {
    TextField(
        value = query, onValueChange = onQuery, singleLine = true, placeholder = { Text(stringResource(R.string.settings_search_hint)) },
        leadingIcon = { Icon(HocketIcons.Filled.Search, null) },
        trailingIcon = { if (query.isNotEmpty()) IconButton(onClick = { onQuery("") }, modifier = Modifier.testTag("settings.search.clear")) { Icon(HocketIcons.Filled.Close, stringResource(R.string.settings_search_clear)) } },
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        keyboardActions = KeyboardActions(onSearch = { onSubmit() }),
        shape = CircleShape,
        colors = TextFieldDefaults.colors(
            focusedContainerColor = MaterialTheme.colorScheme.surfaceContainerHigh, unfocusedContainerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
            focusedIndicatorColor = Color.Transparent, unfocusedIndicatorColor = Color.Transparent,
        ),
        modifier = modifier.fillMaxWidth().heightIn(min = 56.dp).testTag("settings.search"),
    )
}

/** The matches for a query, as one segmented group naming each one's category; or the empty state. */
@Composable
internal fun SettingsSearchResults(hits: List<SettingsHit>, query: String, onPick: (SettingsHit) -> Unit) {
    val count = pluralStringResource(R.plurals.settings_search_count, hits.size, hits.size)
    if (hits.isEmpty()) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 16.dp).testTag("settings.search.empty").semantics { liveRegion = LiveRegionMode.Polite }, verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(stringResource(R.string.settings_search_none, query.trim()), style = MaterialTheme.typography.titleMedium)
            Text(stringResource(R.string.settings_search_none_hint), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        return
    }
    Column(Modifier.testTag("settings.search.results"), verticalArrangement = Arrangement.spacedBy(ListItemDefaults.SegmentedGap)) {
        Text(count, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary, modifier = Modifier.padding(start = 8.dp, bottom = 6.dp).semantics { liveRegion = LiveRegionMode.Polite })
        val section = stringResource(R.string.settings_search_section)
        val dot = stringResource(R.string.dot_separator)
        val pebble = stringResource(R.string.settings_category_pebble)
        hits.forEachIndexed { i, h ->
            val sub = when {
                h.tag == null -> section
                h.route == Route.SettingsPebble -> h.category.title() + dot + pebble
                else -> h.category.title()
            }
            SegmentedListItem(
                onClick = { onPick(h) },
                shapes = ListItemDefaults.segmentedShapes(i, hits.size),
                colors = segmentedListColors(),
                supportingContent = { Text(sub) },
                modifier = Modifier.testTag(if (h.tag == null) "settings.hit.category.${h.category.id}" else "settings.hit.${h.tag}"),
            ) { Text(h.label) }
        }
    }
}

/** [searchSettings] with the app's strings. */
@Composable
internal fun rememberSettingsHits(query: String): List<SettingsHit> {
    val resources = LocalResources.current
    val titles = SettingsCategory.entries.associateWith { it.title() }
    return remember(query, resources) { searchSettings(query, { resources.getString(it) }, { titles.getValue(it) }) }
}
