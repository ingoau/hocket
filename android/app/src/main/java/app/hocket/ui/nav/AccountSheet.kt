package app.hocket.ui.nav

import app.hocket.ui.components.trayPlacement
import androidx.activity.compose.PredictiveBackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.SizeTransform
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.AnimationVector1D
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.SeekableTransitionState
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.rememberTransition
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialShapes
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.toShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.hocket.R
import app.hocket.core.SettingKeys
import app.hocket.core.api.AccountInfo
import app.hocket.core.api.NetworkKind
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.brand.brandTitleStyle
import app.hocket.ui.components.BACK_PEEK
import app.hocket.ui.components.PAGE_MS
import app.hocket.ui.components.PredictiveBackEasing
import app.hocket.ui.components.Segment
import app.hocket.ui.components.SegmentInner
import app.hocket.ui.components.SegmentOuter
import app.hocket.ui.components.SegmentedGroup
import app.hocket.ui.components.SyncBadgeSummary
import app.hocket.ui.components.SyncBadgeTone
import app.hocket.ui.components.SyncStatusContent
import app.hocket.ui.components.accountActivityStatus
import app.hocket.ui.components.backPulled
import app.hocket.ui.components.menuRowColor
import app.hocket.ui.components.syncBadgeSummary
import app.hocket.ui.icons.HocketIcons
import app.hocket.ui.screens.settings.setting
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** What [AccountSheet] shows: the main profile menu or the sync status sub-page. */
enum class AccountPage { Main, Sync }

/** The user's (or else the server's) initial, for the avatar. */
private fun initialOf(server: AccountInfo?): String =
    (server?.username?.firstOrNull { it.isLetterOrDigit() } ?: server?.name?.firstOrNull { it.isLetterOrDigit() } ?: '?').uppercaseChar().toString()

/** A round avatar with the initial; decorative (its button or row says who). The letter is sized to the circle, not the font scale. */
@Composable
private fun Avatar(server: AccountInfo?, size: Dp) {
    val letterSize = with(LocalDensity.current) { (size * 0.5f).toSp() }
    Box(Modifier.size(size).clip(CircleShape).background(MaterialTheme.colorScheme.primaryContainer).clearAndSetSemantics { }, contentAlignment = Alignment.Center) {
        Text(initialOf(server), fontSize = letterSize, lineHeight = letterSize, fontWeight = FontWeight.Medium, color = MaterialTheme.colorScheme.onPrimaryContainer, maxLines = 1)
    }
}

/**
 * The account button of the main destinations' top app bars: a round avatar with the user's
 * initial, spoken "Account and settings". Opens [AccountSheet]. Nothing outside the main shell.
 * While the device is offline the [OfflineIndicator] stands just before it; while jobs run or have
 * problems a subtle ring or dot marks the avatar.
 */
@Composable
fun AccountButton(modifier: Modifier = Modifier) {
    val shell = LocalShellNavigator.current ?: return
    val client = LocalCoreClient.current
    val server by client.account.collectAsStateWithLifecycle()
    val jobs by client.jobs.collectAsStateWithLifecycle()
    val problems by client.problems.collectAsStateWithLifecycle()
    val activity = accountActivityStatus(server, jobs, problems)
    val description = stringResource(R.string.account_button)
    val statusDescription = when {
        activity.runningCount > 0 -> stringResource(R.string.jobs_indicator_a11y, activity.runningCount)
        activity.hasProblems -> stringResource(R.string.jobs_indicator_problems_a11y)
        else -> null
    }
    val ringColor = LocalContentColor.current
    OfflineIndicator()
    IconButton(
        onClick = shell.openAccount,
        modifier = modifier.semantics {
            contentDescription = description
            if (statusDescription != null) stateDescription = statusDescription
        }.testTag("account.button"),
    ) {
        Box(contentAlignment = Alignment.Center) {
            Avatar(server, 32.dp)
            if (activity.runningCount > 0) {
                CircularProgressIndicator(
                    modifier = Modifier.size(38.dp).clearAndSetSemantics { },
                    strokeWidth = 2.dp,
                    color = ringColor,
                    trackColor = Color.Transparent,
                )
            } else if (activity.hasProblems) {
                Box(
                    Modifier
                        .align(Alignment.BottomEnd)
                        .size(10.dp)
                        .clip(CircleShape)
                        .background(MaterialTheme.colorScheme.primaryContainer)
                        .padding(1.5.dp)
                        .clip(CircleShape)
                        .background(MaterialTheme.colorScheme.error)
                        .clearAndSetSemantics { },
                )
            }
        }
    }
}

/**
 * Offline, as the core last reported it (`NetworkChanged`: the platform's `SetNetworkState`, or
 * offline whatever it says while offline mode is on): a cloud-off button, spoken "Offline. Show
 * what's available offline", that opens the Available offline list. Nothing while online or
 * outside the main shell.
 */
@Composable
fun OfflineIndicator(modifier: Modifier = Modifier) {
    val shell = LocalShellNavigator.current ?: return
    val client = LocalCoreClient.current
    val network by client.network.collectAsStateWithLifecycle()
    if (network?.kind != NetworkKind.Offline) return
    val description = stringResource(R.string.offline_indicator)
    IconButton(onClick = shell.openAvailableOffline, modifier = modifier.semantics { contentDescription = description }.testTag("offline.indicator")) {
        Icon(HocketIcons.Outlined.CloudOff, contentDescription = null)
    }
}

/**
 * Profile header (avatar, username, server, sync status badge opening a predictive-back Sync
 * sub-page), Listening stats and Devices tiles, Offline mode switch, and Settings.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AccountSheet(
    onAccount: () -> Unit,
    onSettings: () -> Unit,
    onStats: () -> Unit,
    onDevices: () -> Unit,
    onDismiss: () -> Unit,
    initialPage: AccountPage = AccountPage.Main,
) {
    val backPull = remember { Animatable(0f) }
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        modifier = Modifier.trayPlacement().backPulled { backPull.value }.testTag("account.sheet"),
    ) {
        AccountSheetContent(
            onAccount = onAccount,
            onSettings = onSettings,
            onStats = onStats,
            onDevices = onDevices,
            backPull = backPull,
            initialPage = initialPage,
        )
    }
}

/** How long the server must stay unreachable, online, before the account sheet says so. */
private const val UNREACHABLE_HINT_DELAY_MS = 10_000L

/** The account sheet's content (also drawn on its own by screenshot tests). */
@Composable
fun AccountSheetContent(
    onAccount: () -> Unit,
    onSettings: () -> Unit,
    onStats: () -> Unit,
    onDevices: () -> Unit,
    backPull: Animatable<Float, AnimationVector1D>? = null,
    initialPage: AccountPage = AccountPage.Main,
) {
    val scope = rememberCoroutineScope()
    val pages = remember { SeekableTransitionState(initialPage) }
    val pageTransition = rememberTransition(pages, label = "accountPage")
    var page by remember { mutableStateOf(initialPage) }
    fun goTo(to: AccountPage) {
        page = to
        scope.launch { pages.animateTo(to) }
    }
    val settleSpec = remember { spring<Float>(dampingRatio = Spring.DampingRatioNoBouncy, stiffness = Spring.StiffnessMediumLow) }
    val scroll = rememberScrollState()
    LaunchedEffect(page) { scroll.scrollTo(0) }

    // Same predictive-back scrub as the song context menu's sub-pages: scrubbing pulls the sheet
    // slightly in and peeks the main page; releasing finishes back, cancelling snaps back to Sync.
    PredictiveBackHandler(enabled = page != AccountPage.Main) { events ->
        val from = page
        val midSlide = pages.currentState == AccountPage.Main
        val startFraction = if (midSlide) pages.fraction else 1f
        try {
            events.collect { e ->
                val p = PredictiveBackEasing.transform(e.progress)
                backPull?.snapTo(p)
                if (midSlide) {
                    pages.seekTo((startFraction * (1f - p * BACK_PEEK)).coerceIn(0f, 1f), from)
                } else {
                    pages.seekTo(p * BACK_PEEK, AccountPage.Main)
                }
            }
            scope.launch { backPull?.animateTo(0f, settleSpec) }
            goTo(AccountPage.Main)
        } catch (e: CancellationException) {
            scope.launch { backPull?.animateTo(0f, settleSpec) }
            if (page == from) scope.launch { pages.animateTo(from) }
            throw e
        }
    }

    Column(Modifier.verticalScroll(scroll).navigationBarsPadding().padding(bottom = 20.dp).testTag("account.sheet.body")) {
        pageTransition.AnimatedContent(
            transitionSpec = {
                val forward = targetState != AccountPage.Main
                val spec = tween<IntOffset>(PAGE_MS, easing = FastOutSlowInEasing)
                val fadeOutMs = if (forward) PAGE_MS / 3 else PAGE_MS / 2
                (slideInHorizontally(spec) { w -> if (forward) w / 4 else -w / 4 } + fadeIn(tween(PAGE_MS / 2, delayMillis = PAGE_MS / 6)))
                    .togetherWith(slideOutHorizontally(spec) { w -> if (forward) -w / 4 else w / 4 } + fadeOut(tween(fadeOutMs)))
                    .using(SizeTransform(clip = false) { _, _ -> tween(PAGE_MS, easing = FastOutSlowInEasing) })
            },
            contentAlignment = Alignment.TopCenter,
        ) { shownPage ->
            when (shownPage) {
                AccountPage.Main -> AccountMainPage(
                    onAccount = onAccount,
                    onSyncDetails = { goTo(AccountPage.Sync) },
                    onSettings = onSettings,
                    onStats = onStats,
                    onDevices = onDevices,
                )
                AccountPage.Sync -> AccountSyncSubPage(onBack = { goTo(AccountPage.Main) })
            }
        }
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun AccountMainPage(
    onAccount: () -> Unit,
    onSyncDetails: () -> Unit,
    onSettings: () -> Unit,
    onStats: () -> Unit,
    onDevices: () -> Unit,
) {
    val client = LocalCoreClient.current
    val server by client.account.collectAsStateWithLifecycle()
    val network by client.network.collectAsStateWithLifecycle()
    val jobs by client.jobs.collectAsStateWithLifecycle()
    val problems by client.problems.collectAsStateWithLifecycle()
    val syncProgress by client.syncProgress.collectAsStateWithLifecycle()
    val offlineMode = setting(SettingKeys.NETWORK_OFFLINE_MODE)
    // Online but the server doesn't answer: worth a word, since only offline music plays then. Not
    // while offline (the top bar says so) or in offline mode (nothing is asked of it). `reachable`
    // starts false until the core's first check of the server is back, so only once it has stayed
    // false for a while online: no flash at every launch.
    val suspect = server?.reachable == false && network?.kind != NetworkKind.Offline
    var unreachable by remember { mutableStateOf(false) }
    LaunchedEffect(suspect) {
        unreachable = false
        if (suspect) {
            delay(UNREACHABLE_HINT_DELAY_MS)
            unreachable = true
        }
    }
    val scheme = MaterialTheme.colorScheme
    val syncBadge = syncBadgeSummary(server, jobs, problems, syncProgress)

    Column(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        // Profile header lifted from Settings: cookie avatar, brand username, server host, opening Account & server.
        val openAccountLabel = stringResource(R.string.account_open_account)
        Column(
            Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(24.dp))
                .clickable(onClickLabel = openAccountLabel, onClick = onAccount)
                .padding(horizontal = 12.dp, vertical = 8.dp)
                .semantics(mergeDescendants = true) { }
                .testTag("account.header"),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            val cookieLetterSize = with(LocalDensity.current) { (80.dp * 0.45f).toSp() }
            Box(
                Modifier
                    .size(80.dp)
                    .background(Brush.linearGradient(listOf(scheme.primary.copy(alpha = 0.78f), scheme.primary)), MaterialShapes.Cookie9Sided.toShape()),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    initialOf(server),
                    fontSize = cookieLetterSize,
                    lineHeight = cookieLetterSize,
                    fontWeight = FontWeight.SemiBold,
                    color = scheme.onPrimary,
                    maxLines = 1,
                    modifier = Modifier.clearAndSetSemantics { },
                )
            }
            Spacer(Modifier.height(12.dp))
            Text(
                server?.username?.takeIf { it.isNotBlank() } ?: stringResource(R.string.settings_summary_no_server),
                style = MaterialTheme.typography.headlineMedium.merge(brandTitleStyle()),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.semantics { heading() },
            )
            server?.let { s ->
                val host = s.url.removePrefix("https://").removePrefix("http://").trimEnd('/')
                val label = if (s.name.isNotBlank() && s.name != host) stringResource(R.string.settings_account_on, s.name, host) else host
                Text(label, style = MaterialTheme.typography.bodyMedium, color = scheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            if (unreachable) {
                Text(
                    stringResource(R.string.account_server_unreachable),
                    style = MaterialTheme.typography.bodySmall,
                    color = scheme.error,
                    modifier = Modifier.padding(top = 4.dp).testTag("account.unreachable"),
                )
            }
        }

        if (syncBadge != null) {
            Spacer(Modifier.height(8.dp))
            SyncStatusBadge(syncBadge, onClick = onSyncDetails)
        }

        Spacer(Modifier.height(16.dp))

        // Quick-access pair: Listening stats and Devices on lifted connected tiles.
        Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(ListItemDefaults.SegmentedGap)) {
            AccountTile(
                label = stringResource(R.string.account_stats),
                icon = HocketIcons.Outlined.BarChart,
                shape = RoundedCornerShape(topStart = SegmentOuter, bottomStart = SegmentOuter, topEnd = SegmentInner, bottomEnd = SegmentInner),
                onClick = onStats,
                modifier = Modifier.weight(1f).fillMaxHeight().testTag("account.stats"),
            )
            AccountTile(
                label = stringResource(R.string.account_devices),
                icon = HocketIcons.Outlined.Devices,
                shape = RoundedCornerShape(topEnd = SegmentOuter, bottomEnd = SegmentOuter, topStart = SegmentInner, bottomStart = SegmentInner),
                onClick = onDevices,
                modifier = Modifier.weight(1f).fillMaxHeight().testTag("account.devices"),
            )
        }

        Spacer(Modifier.height(12.dp))

        val offline = offlineMode.bool ?: false
        val transparentItem = ListItemDefaults.colors(containerColor = Color.Transparent)
        SegmentedGroup(Modifier.fillMaxWidth()) {
            // Offline mode within reach: the core then reports offline, which the top bar shows.
            Segment(0, 2, color = menuRowColor()) {
                ListItem(
                    leadingContent = { Icon(HocketIcons.Outlined.CloudOff, null) },
                    headlineContent = { Text(stringResource(R.string.settings_offline_mode)) },
                    supportingContent = { Text(stringResource(R.string.account_offline_mode_body)) },
                    trailingContent = { Switch(checked = offline, onCheckedChange = null) },
                    colors = transparentItem,
                    modifier = Modifier
                        .toggleable(value = offline, role = Role.Switch, onValueChange = { offlineMode.setBool(it) })
                        .testTag("account.offlineMode"),
                )
            }
            Segment(1, 2, color = menuRowColor()) {
                ListItem(
                    leadingContent = { Icon(HocketIcons.Filled.Settings, null) },
                    headlineContent = { Text(stringResource(R.string.account_settings)) },
                    trailingContent = { Icon(HocketIcons.Filled.ChevronRight, null) },
                    colors = transparentItem,
                    modifier = Modifier.clickable(onClick = onSettings).testTag("account.settings"),
                )
            }
        }
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun SyncStatusBadge(summary: SyncBadgeSummary, onClick: () -> Unit) {
    val scheme = MaterialTheme.colorScheme
    val (container, content) = when (summary.tone) {
        SyncBadgeTone.Active -> scheme.primaryContainer to scheme.onPrimaryContainer
        SyncBadgeTone.Error -> scheme.errorContainer to scheme.onErrorContainer
        SyncBadgeTone.Idle -> scheme.secondaryContainer to scheme.onSecondaryContainer
    }
    val openLabel = stringResource(R.string.account_sync_open)
    Surface(
        onClick = onClick,
        shape = CircleShape,
        color = container,
        contentColor = content,
        modifier = Modifier
            .minimumInteractiveComponentSize()
            .semantics { onClick(label = openLabel, action = null) }
            .testTag("account.sync"),
    ) {
        Row(
            Modifier.heightIn(min = 38.dp).padding(start = 14.dp, end = 10.dp, top = 8.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            when {
                summary.spinning -> LoadingIndicator(modifier = Modifier.size(20.dp), color = content)
                summary.tone == SyncBadgeTone.Error -> Icon(HocketIcons.Filled.ErrorOutline, null, Modifier.size(18.dp))
                else -> Icon(HocketIcons.Filled.Sync, null, Modifier.size(18.dp))
            }
            Text(
                summary.label,
                style = MaterialTheme.typography.labelLarge,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
            Icon(HocketIcons.Filled.ChevronRight, null, Modifier.size(18.dp))
        }
    }
}

@Composable
private fun AccountTile(label: String, icon: ImageVector, shape: Shape, onClick: () -> Unit, modifier: Modifier) {
    Surface(
        onClick = onClick,
        shape = shape,
        color = menuRowColor(),
        contentColor = MaterialTheme.colorScheme.onSurface,
        modifier = modifier,
    ) {
        Column(
            Modifier.padding(horizontal = 12.dp, vertical = 16.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterVertically),
        ) {
            Icon(icon, null, tint = MaterialTheme.colorScheme.primary)
            Text(label, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
        }
    }
}

@Composable
private fun AccountSyncSubPage(onBack: () -> Unit) {
    Column(Modifier.fillMaxWidth()) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(start = 12.dp, end = 16.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = onBack, modifier = Modifier.testTag("account.sync.back")) {
                Icon(HocketIcons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.action_back))
            }
            Text(
                stringResource(R.string.account_sync_title),
                style = MaterialTheme.typography.titleMedium,
                color = MaterialTheme.colorScheme.onSurface,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(start = 4.dp).semantics { heading() }.testTag("account.sync.title"),
            )
        }
        SyncStatusContent()
    }
}
