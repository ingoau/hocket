package app.hocket.ui.screens.settings

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.LargeFlexibleTopAppBar
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.repeatOnLifecycle
import androidx.navigation.NavHostController
import app.hocket.R
import app.hocket.ui.brand.brandTitleStyle
import app.hocket.ui.components.GroupLabel
import app.hocket.ui.components.ListPaneWidth
import app.hocket.ui.components.TwoPaneMinWidth
import app.hocket.ui.components.contentMaxWidth
import app.hocket.ui.components.segmentedListColors
import app.hocket.ui.icons.HocketIcons
import app.hocket.ui.nav.BottomContentInset
import app.hocket.ui.nav.Route

/** The settings categories, in the order they are listed. [id] is the stable test id. */
enum class SettingsCategory(val id: String, val route: Route) {
    Account("account", Route.SettingsAccount),
    Appearance("appearance", Route.SettingsAppearance),
    Controls("controls", Route.SettingsControls),
    Playback("playback", Route.SettingsPlayback),
    Audio("audio", Route.AudioSettings),
    Lyrics("lyrics", Route.SettingsLyrics),
    Library("library", Route.SettingsLibrary),
    Data("data", Route.SettingsData),
    Storage("storage", Route.SettingsStorage),
    Battery("battery", Route.SettingsBattery),
    Connect("connect", Route.ConnectSettings),
    Backup("backup", Route.SettingsBackup),
    Advanced("advanced", Route.SettingsAdvanced),
    About("about", Route.About);

    companion object {
        /** How the list is grouped under its headings (Android system-settings style: related categories share a card). Account is a standalone row on top. */
        val GROUPS: List<Pair<Int, List<SettingsCategory>>> = listOf(
            R.string.settings_group_look_and_feel to listOf(Appearance, Controls),
            R.string.settings_group_listening to listOf(Playback, Audio, Lyrics),
            R.string.settings_group_library_and_data to listOf(Library, Data, Storage, Battery),
            R.string.settings_group_devices to listOf(Connect),
            R.string.settings_group_app to listOf(Backup, Advanced, About),
        )
    }
}

/**
 * Top-level settings: a search bar over every setting (see SettingsSearch), Account & server, then
 * one row per category (leading icon, title, chevron), grouped in cards under headings (no
 * summaries: they cluttered the list); each opens its own sub-screen. Every setting lives in
 * exactly one category.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(nav: NavHostController) {
    // On a wide content area, the category on the right of the list; null until one is picked
    // (Account shows meanwhile). Saved by id, so it survives rotation.
    var picked by rememberSaveable { mutableStateOf<String?>(null) }
    // Bumped by each search pick: the pane's screen starts afresh, so it takes the jump even when
    // that category is already showing.
    var jumps by rememberSaveable { mutableIntStateOf(0) }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val twoPane = maxWidth >= TwoPaneMinWidth
        val shown = SettingsCategory.entries.firstOrNull { it.id == picked } ?: SettingsCategory.Account
        fun open(category: SettingsCategory) { if (twoPane) picked = category.id else nav.navigate(category.route) }
        // Narrowed with a category picked: carry on in it as its own screen.
        // (Only while this is the page showing, as in the library's list.)
        val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
        LaunchedEffect(twoPane, lifecycle) {
            lifecycle.repeatOnLifecycle(androidx.lifecycle.Lifecycle.State.RESUMED) {
                val category = SettingsCategory.entries.firstOrNull { it.id == picked }
                if (!twoPane && category != null) { picked = null; nav.navigate(category.route) }
            }
        }
        Row(Modifier.fillMaxSize()) {
            SettingsList(
                nav, selected = shown.takeIf { twoPane }, onOpen = ::open,
                onJump = { h ->
                    SettingsJump.request(h.tag)
                    if (twoPane) picked = h.category.id
                    when {
                        h.route != null -> nav.navigate(h.route)
                        twoPane -> jumps++
                        else -> nav.navigate(h.category.route)
                    }
                },
                modifier = if (twoPane) Modifier.width(ListPaneWidth).fillMaxHeight() else Modifier.fillMaxSize(),
            )
            if (twoPane) Box(Modifier.weight(1f).fillMaxHeight().testTag("settings.pane")) {
                androidx.compose.runtime.key(shown, jumps) {
                    CompositionLocalProvider(LocalSettingsPane provides true) { shown.Screen(nav) }
                }
            }
        }
    }
}

/** The category list: search over every setting, Account & server, then the grouped categories. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SettingsList(nav: NavHostController, selected: SettingsCategory?, onOpen: (SettingsCategory) -> Unit, onJump: (SettingsHit) -> Unit, modifier: Modifier) {
    val scroll = TopAppBarDefaults.exitUntilCollapsedScrollBehavior()
    val scrollState = rememberScrollState()
    Scaffold(
        modifier = modifier.nestedScroll(scroll.nestedScrollConnection).testTag("settings.categories"),
        topBar = { app.hocket.ui.components.HeaderScrim(scroll, scrolled = { scrollState.value > 0 }) {
            app.hocket.ui.components.ContentWidthTopBar { insets -> LargeFlexibleTopAppBar(windowInsets = insets, colors = app.hocket.ui.components.clearTopBarColors(),
                title = { Text(stringResource(R.string.settings_title), style = brandTitleStyle(), modifier = Modifier.semantics { heading() }) },
                // As a bar item, Settings is top level: no way back from it, as for the bar's other places.
                navigationIcon = { if (nav.previousBackStackEntry != null && app.hocket.ui.nav.LocalShellNavigator.current?.items.orEmpty().none { it == app.hocket.ui.nav.NavItem.Settings }) androidx.compose.material3.IconButton(onClick = { nav.popBackStack() }) { Icon(HocketIcons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.action_back)) } },
                scrollBehavior = scroll,
            ) }
        } },
    ) { padding ->
        // The scroll spans the screen; its rows stop at ContentMaxWidth, centred.
        Column(Modifier.fillMaxSize().verticalScroll(scrollState).padding(top = padding.calculateTopPadding(), bottom = BottomContentInset)) {
            Column(Modifier.contentMaxWidth().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
                // Typing swaps the categories for the matching settings; picking one opens its
                // screen scrolled to it (SettingsJump). The query stays, so Back returns to the results.
                var query by rememberSaveable { mutableStateOf("") }
                val hits = rememberSettingsHits(query)
                SettingsSearchField(query, { query = it }, onSubmit = { hits.firstOrNull()?.let(onJump) })
                if (query.isNotBlank()) {
                    SettingsSearchResults(hits, query, onPick = onJump)
                } else {
                    CategoryRow(SettingsCategory.Account, 0, 1, selected = selected?.let { SettingsCategory.Account == it }, onClick = { onOpen(SettingsCategory.Account) })
                    SettingsCategory.GROUPS.forEach { (titleRes, group) ->
                        Column(verticalArrangement = Arrangement.spacedBy(ListItemDefaults.SegmentedGap)) {
                            GroupLabel(stringResource(titleRes), color = MaterialTheme.colorScheme.primary)
                            group.forEachIndexed { i, category ->
                                CategoryRow(category, i, group.size, selected = selected?.let { category == it }, onClick = { onOpen(category) })
                            }
                        }
                    }
                }
            }
        }
    }
}

/** The category's own screen, as its route shows it (and as the settings pane does). */
@Composable
private fun SettingsCategory.Screen(nav: NavHostController) = when (this) {
    SettingsCategory.Account -> AccountSettingsScreen(nav)
    SettingsCategory.Appearance -> AppearanceSettingsScreen(nav)
    SettingsCategory.Controls -> ControlsSettingsScreen(nav)
    SettingsCategory.Playback -> PlaybackSettingsScreen(nav)
    SettingsCategory.Audio -> AudioSettingsScreen(nav)
    SettingsCategory.Lyrics -> LyricsSettingsScreen(nav)
    SettingsCategory.Library -> LibrarySettingsScreen(nav)
    SettingsCategory.Data -> DataSettingsScreen(nav)
    SettingsCategory.Storage -> StorageSettingsScreen(nav)
    SettingsCategory.Battery -> BatterySettingsScreen(nav)
    SettingsCategory.Connect -> ConnectSettingsScreen(nav)
    SettingsCategory.Backup -> BackupSettingsScreen(nav)
    SettingsCategory.Advanced -> AdvancedSettingsScreen(nav)
    SettingsCategory.About -> AboutScreen(nav)
}

@Composable
private fun CategoryRow(category: SettingsCategory, index: Int, count: Int, selected: Boolean?, onClick: () -> Unit) {
    SegmentedListItem(
        onClick = onClick,
        shapes = ListItemDefaults.segmentedShapes(index, count),
        // The category the pane beside the list is showing.
        colors = if (selected == true) segmentedListColors(MaterialTheme.colorScheme.secondaryContainer) else segmentedListColors(),
        leadingContent = {
            Box(Modifier.size(40.dp).background(MaterialTheme.colorScheme.secondaryContainer, RoundedCornerShape(12.dp)), contentAlignment = Alignment.Center) {
                Icon(category.icon(), null, tint = MaterialTheme.colorScheme.onSecondaryContainer)
            }
        },
        trailingContent = { Icon(HocketIcons.Filled.ChevronRight, null) },
        modifier = Modifier.testTag("settings.category.${category.id}").then(if (selected != null) Modifier.semantics { this.selected = selected } else Modifier),
    ) { Text(category.title()) }
}

private fun SettingsCategory.icon(): ImageVector = when (this) {
    SettingsCategory.Account -> HocketIcons.Outlined.Person
    SettingsCategory.Appearance -> HocketIcons.Outlined.Palette
    SettingsCategory.Controls -> HocketIcons.Outlined.Tune
    SettingsCategory.Playback -> HocketIcons.AutoMirrored.Filled.QueueMusic
    SettingsCategory.Audio -> HocketIcons.Filled.GraphicEq
    SettingsCategory.Lyrics -> HocketIcons.Outlined.Lyrics
    SettingsCategory.Library -> HocketIcons.Outlined.LibraryMusic
    SettingsCategory.Data -> HocketIcons.Filled.NetworkCheck
    SettingsCategory.Storage -> HocketIcons.Outlined.Download
    SettingsCategory.Battery -> HocketIcons.Outlined.BatterySaver
    SettingsCategory.Connect -> HocketIcons.Outlined.Devices
    SettingsCategory.Backup -> HocketIcons.Filled.SettingsBackupRestore
    SettingsCategory.Advanced -> HocketIcons.Filled.Code
    SettingsCategory.About -> HocketIcons.Outlined.Info
}

@Composable
fun SettingsCategory.title(): String = stringResource(
    when (this) {
        SettingsCategory.Account -> R.string.settings_category_account
        SettingsCategory.Appearance -> R.string.settings_section_appearance
        SettingsCategory.Controls -> R.string.settings_category_controls
        SettingsCategory.Playback -> R.string.settings_category_playback
        SettingsCategory.Audio -> R.string.settings_section_audio
        SettingsCategory.Lyrics -> R.string.settings_section_lyrics
        SettingsCategory.Library -> R.string.settings_category_library
        SettingsCategory.Data -> R.string.settings_category_data
        SettingsCategory.Storage -> R.string.settings_category_storage
        SettingsCategory.Battery -> R.string.settings_section_battery
        SettingsCategory.Connect -> R.string.settings_category_connect
        SettingsCategory.Backup -> R.string.settings_category_backup
        SettingsCategory.Advanced -> R.string.settings_category_advanced
        SettingsCategory.About -> R.string.settings_section_about
    },
)

@Composable
internal fun str(id: Int): String = stringResource(id)
