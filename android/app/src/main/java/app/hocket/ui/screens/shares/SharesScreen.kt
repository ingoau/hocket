package app.hocket.ui.screens.shares

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.Build
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.MediumFlexibleTopAppBar
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.navigation.NavHostController
import app.hocket.R
import app.hocket.core.ArtworkSizes
import app.hocket.core.Queries
import app.hocket.core.api.AccountKind
import app.hocket.core.api.NetworkKind
import app.hocket.core.api.PublicShare
import app.hocket.core.api.Query
import app.hocket.core.api.QueryResult
import app.hocket.core.api.ShareContents
import app.hocket.share.ShareActions
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.components.Artwork
import app.hocket.ui.components.ConfirmDialog
import app.hocket.ui.components.EmptyState
import app.hocket.ui.components.ListArtCorner
import app.hocket.ui.components.LocalAppSnackbar
import app.hocket.ui.components.SectionHeader
import app.hocket.ui.components.formatAgoPhrase
import app.hocket.ui.components.maxWidthListPadding
import app.hocket.ui.components.segmentedListColors
import app.hocket.ui.icons.HocketIcons
import app.hocket.ui.nav.BottomContentInset
import kotlinx.coroutines.launch
import java.text.DateFormat
import java.time.Instant
import java.time.ZoneId
import java.time.temporal.ChronoUnit
import java.util.Date

private const val DAY = 86_400_000.0

/** How far "Extend" pushes an expiry, in days, and what each says. */
private val EXTENSIONS = listOf(7 to R.string.shares_extend_week, 30 to R.string.shares_extend_month, 365 to R.string.shares_extend_year)

/** Whether [s] has expired by [now]. A link without an expiry never does. */
internal fun isExpired(s: PublicShare, now: Double): Boolean = s.expires?.let { it <= now } ?: false

/** The expiry [days] after [expires], or after now when it has passed. A link that never expires isn't offered "Extend": Navidrome can't take an expiry away. */
internal fun extendedExpiry(expires: Double, days: Int, now: Double): Double = maxOf(expires, now) + days * DAY

/** Calendar days from [now] to [at], in local time (tomorrow at any hour is 1). */
internal fun daysUntil(at: Double, now: Double, zone: ZoneId = ZoneId.systemDefault()): Long {
    fun day(ms: Double) = Instant.ofEpochMilli(ms.toLong()).atZone(zone).toLocalDate()
    return ChronoUnit.DAYS.between(day(now), day(at))
}

/** Live links first (the newest first, as the core sends them), then the expired ones. */
internal fun splitShares(shares: List<PublicShare>, now: Double): Pair<List<PublicShare>, List<PublicShare>> = shares.partition { !isExpired(it, now) }

/** What the link plays: `Title – Artist`, the album's, or the first song's title and how many more. */
@Composable
private fun shareContents(s: PublicShare): String = when {
    s.title.isEmpty() -> stringResource(R.string.shares_nothing)
    s.contents == ShareContents.Songs && s.others > 0u -> stringResource(R.string.shares_and_more, s.title, s.others.toInt())
    s.artist != null -> "${s.title} – ${s.artist}"
    else -> s.title
}

/** The row's name: the link's description, else what it plays. */
@Composable
private fun shareName(s: PublicShare): String = s.description.ifEmpty { shareContents(s) }

@Composable
private fun expiryText(s: PublicShare, now: Double): String {
    val at = s.expires ?: return stringResource(R.string.shares_never_expires)
    val date = DateFormat.getDateInstance(DateFormat.MEDIUM).format(Date(at.toLong()))
    if (at <= now) return stringResource(R.string.shares_expired_on, date)
    val days = daysUntil(at, now).toInt()
    return when {
        days <= 0 -> stringResource(R.string.shares_expires_today)
        days == 1 -> stringResource(R.string.shares_expires_tomorrow)
        days < 31 -> pluralStringResource(R.plurals.shares_expires_in_days, days, days)
        else -> stringResource(R.string.shares_expires_on, date)
    }
}

@Composable
private fun visitsText(s: PublicShare): String {
    if (s.visitCount == 0u) return stringResource(R.string.shares_not_opened)
    val count = pluralStringResource(R.plurals.shares_opened, s.visitCount.toInt(), s.visitCount.toInt())
    return s.lastVisited?.let { stringResource(R.string.shares_opened_last, count, formatAgoPhrase(it)) } ?: count
}

/** Puts [url] on the clipboard; false when the system refused it. */
private fun copy(context: Context, url: String): Boolean = runCatching {
    (context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager).setPrimaryClip(ClipData.newPlainText(context.getString(R.string.shares_title), url))
}.isSuccess

/** The account's public Navidrome links: copy, share, describe, extend or revoke each (Query.Shares). */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun SharesScreen(nav: NavHostController) {
    val client = LocalCoreClient.current
    val context = LocalContext.current
    val snackbar = LocalAppSnackbar.current
    val scope = rememberCoroutineScope()
    val account by client.account.collectAsStateWithLifecycle()
    val network by client.network.collectAsStateWithLifecycle()
    val offline = network?.kind == NetworkKind.Offline
    val supported = account?.kind != AccountKind.YoutubeMusic
    var shares by remember { mutableStateOf<List<PublicShare>?>(null) }
    var failed by remember { mutableStateOf(false) }
    var loading by remember { mutableStateOf(false) }
    var reload by remember { mutableIntStateOf(0) }
    // A change on its way: another waits for it (two extends would both start from the same
    // expiry), and a list read before it started is stale when it lands.
    var busy by remember { mutableStateOf(false) }
    var changes by remember { mutableIntStateOf(0) }
    var describing by remember { mutableStateOf<PublicShare?>(null) }
    var revoking by remember { mutableStateOf<PublicShare?>(null) }
    var revokeIds by remember { mutableStateOf<List<String>?>(null) }
    val copied = stringResource(R.string.shares_copied)
    val changeFailed = stringResource(R.string.shares_change_failed)
    val loadFailed = stringResource(R.string.shares_failed_title)

    LaunchedEffect(offline, supported, reload) {
        if (offline || !supported) return@LaunchedEffect
        loading = true
        failed = false
        val before = changes
        val r = client.query(Queries.shares) as? QueryResult.Shares
        if (changes == before) {
            if (r != null) shares = r.data
            else { failed = true; if (shares != null) snackbar?.showOnce(loadFailed) }
        }
        loading = false
    }

    /** Send a change that answers with the list after it, then say how it went. */
    fun change(q: Query, done: String, failure: String = changeFailed) {
        if (busy) return
        busy = true
        changes++
        scope.launch {
            val r = client.query(q) as? QueryResult.Shares
            busy = false
            if (r != null) shares = r.data
            snackbar?.showOnce(if (r != null) done else failure)
            // It may have gone through before the list could be read back: show what the server has.
            if (r == null) reload++
        }
    }
    val saved = stringResource(R.string.shares_saved)
    val revoked = stringResource(R.string.shares_revoked)

    val scroll = TopAppBarDefaults.exitUntilCollapsedScrollBehavior()
    Scaffold(
        modifier = Modifier.nestedScroll(scroll.nestedScrollConnection).testTag("shares.screen"),
        topBar = {
            app.hocket.ui.components.HeaderScrim(scroll) {
                app.hocket.ui.components.ContentWidthTopBar { insets ->
                    MediumFlexibleTopAppBar(
                        windowInsets = insets, colors = app.hocket.ui.components.clearTopBarColors(),
                        title = { Text(stringResource(R.string.shares_title), style = app.hocket.ui.brand.brandTitleStyle(), maxLines = 1, modifier = Modifier.semantics { heading() }) },
                        navigationIcon = { IconButton(onClick = { nav.popBackStack() }) { Icon(HocketIcons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.action_back)) } },
                        actions = { IconButton(onClick = { reload++ }, enabled = !offline && supported && !loading && !busy, modifier = Modifier.testTag("shares.refresh")) { Icon(HocketIcons.Filled.Refresh, stringResource(R.string.shares_refresh)) } },
                        scrollBehavior = scroll,
                    )
                }
            }
        },
    ) { padding ->
        val top = Modifier.padding(top = padding.calculateTopPadding())
        val list = shares
        when {
            !supported -> { EmptyState(stringResource(R.string.shares_title), stringResource(R.string.shares_unsupported_body), top); return@Scaffold }
            list == null && offline -> { EmptyState(stringResource(R.string.shares_offline_title), stringResource(R.string.shares_offline_body), top); return@Scaffold }
            list == null && failed -> { EmptyState(stringResource(R.string.shares_failed_title), stringResource(R.string.shares_failed_body), top.testTag("shares.failed"), stringResource(R.string.action_retry)) { reload++ }; return@Scaffold }
            list == null -> { Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { LoadingIndicator() }; return@Scaffold }
            list.isEmpty() -> { EmptyState(stringResource(R.string.shares_empty_title), stringResource(R.string.shares_empty_body), top.testTag("shares.empty")); return@Scaffold }
        }
        val now = System.currentTimeMillis().toDouble()
        val (active, expired) = splitShares(list.orEmpty(), now)
        val actions = ShareRowActions(
            // Android 13 and later confirm a copy themselves.
            copy = { if (copy(context, it.url) && Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) snackbar?.showOnce(copied) },
            share = { ShareActions.sendText(context, it.url) },
            open = { ShareActions.openInBrowser(context, it.url) },
            describe = { describing = it },
            extend = { s, days -> s.expires?.let { e -> change(Queries.updateShare(s.id, s.description, extendedExpiry(e, days, System.currentTimeMillis().toDouble())), saved) } },
            revoke = { revoking = it },
            canChange = !offline && !busy,
        )
        BoxWithConstraints(Modifier.fillMaxSize()) {
            LazyColumn(Modifier.fillMaxSize().testTag("shares.list"), contentPadding = maxWidthListPadding(maxWidth, padding.calculateTopPadding(), BottomContentInset)) {
                if (list.orEmpty().any { it.visitCount == 0u }) {
                    item(key = "revoke.unopened") {
                        TextButton(
                            onClick = { revokeIds = list.orEmpty().filter { it.visitCount == 0u }.map { it.id } },
                            enabled = actions.canChange && !loading,
                            modifier = Modifier.padding(horizontal = 16.dp).testTag("shares.revokeUnopened"),
                        ) {
                            Icon(HocketIcons.Outlined.Delete, null)
                            Text(stringResource(R.string.shares_revoke_unopened), Modifier.padding(start = 8.dp))
                        }
                    }
                }
                shareRows("active", active, now, actions)
                if (expired.isNotEmpty()) {
                    item(key = "expired.header") { SectionHeader(stringResource(R.string.shares_expired_heading), Modifier.testTag("shares.expiredHeader")) }
                    shareRows("expired", expired, now, actions)
                }
            }
        }
    }

    describing?.let { s ->
        DescriptionDialog(s.description, onConfirm = { d -> if (d != s.description) change(Queries.updateShare(s.id, d), saved) }, onDismiss = { describing = null })
    }
    revokeIds?.let { ids ->
        val done = stringResource(R.string.shares_unopened_done)
        val failure = stringResource(R.string.shares_unopened_failed)
        ConfirmDialog(
            pluralStringResource(R.plurals.shares_revoke_unopened_confirm, ids.size, ids.size),
            stringResource(R.string.shares_revoke_action),
            onConfirm = { if (!offline && supported) change(Queries.revokeUnopenedShares(ids), done, failure) },
            onDismiss = { revokeIds = null },
        )
    }
    revoking?.let { s ->
        ConfirmDialog(stringResource(R.string.shares_revoke_confirm, shareName(s)), stringResource(R.string.shares_revoke_action), onConfirm = { change(Queries.deleteShare(s.id), revoked) }, onDismiss = { revoking = null })
    }
}

private class ShareRowActions(
    val copy: (PublicShare) -> Unit,
    val share: (PublicShare) -> Unit,
    val open: (PublicShare) -> Unit,
    val describe: (PublicShare) -> Unit,
    val extend: (PublicShare, Int) -> Unit,
    val revoke: (PublicShare) -> Unit,
    /** Offline, or another change on its way: what needs the server waits. */
    val canChange: Boolean,
)

private fun LazyListScope.shareRows(group: String, shares: List<PublicShare>, now: Double, actions: ShareRowActions) {
    itemsIndexed(shares, key = { _, s -> "$group.${s.id}" }) { i, s -> ShareRow(s, i, shares.size, now, actions) }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun ShareRow(s: PublicShare, index: Int, count: Int, now: Double, actions: ShareRowActions) {
    var menu by remember { mutableStateOf(false) }
    val name = shareName(s)
    val expired = isExpired(s, now)
    val what = when {
        s.description.isNotEmpty() -> shareContents(s)
        s.contents == ShareContents.Song -> null
        else -> pluralStringResource(R.plurals.shares_songs, s.songCount.toInt(), s.songCount.toInt())
    }
    SegmentedListItem(
        onClick = { menu = true },
        shapes = ListItemDefaults.segmentedShapes(index, count), colors = segmentedListColors(),
        modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = if (index > 0) ListItemDefaults.SegmentedGap else 0.dp).testTag("shares.row.${s.id}"),
        leadingContent = {
            Artwork(s.coverArt, ArtworkSizes.THUMB, null, Modifier.size(52.dp).alpha(if (expired) 0.5f else 1f), RoundedCornerShape(ListArtCorner))
        },
        supportingContent = {
            androidx.compose.foundation.layout.Column {
                if (what != null) Text(what, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(
                    expiryText(s, now) + stringResource(R.string.dot_separator) + visitsText(s), maxLines = 2, overflow = TextOverflow.Ellipsis,
                    color = if (expired) MaterialTheme.colorScheme.error else androidx.compose.ui.graphics.Color.Unspecified,
                )
            }
        },
        trailingContent = {
            Row {
                IconButton(onClick = { actions.copy(s) }, shapes = IconButtonDefaults.shapes(), modifier = Modifier.testTag("shares.copy.${s.id}")) { Icon(HocketIcons.Filled.ContentCopy, stringResource(R.string.shares_copy_named, name)) }
                Box {
                    IconButton(onClick = { menu = true }, shapes = IconButtonDefaults.shapes(), modifier = Modifier.testTag("shares.more.${s.id}")) { Icon(HocketIcons.Filled.MoreVert, stringResource(R.string.action_more_for, name)) }
                    DropdownMenu(expanded = menu, onDismissRequest = { menu = false }, shape = RoundedCornerShape(16.dp)) {
                        DropdownMenuItem(text = { Text(stringResource(R.string.shares_share)) }, leadingIcon = { Icon(HocketIcons.Filled.Share, null) }, onClick = { menu = false; actions.share(s) })
                        DropdownMenuItem(text = { Text(stringResource(R.string.shares_open)) }, leadingIcon = { Icon(HocketIcons.Filled.OpenInNew, null) }, onClick = { menu = false; actions.open(s) })
                        DropdownMenuItem(text = { Text(stringResource(R.string.shares_edit_description)) }, leadingIcon = { Icon(HocketIcons.Outlined.Edit, null) }, enabled = actions.canChange, onClick = { menu = false; actions.describe(s) }, modifier = Modifier.testTag("shares.describe"))
                        // A link that never expires keeps that: Navidrome can't take an expiry away.
                        if (s.expires != null) {
                            HorizontalDivider()
                            EXTENSIONS.forEach { (days, label) ->
                                DropdownMenuItem(text = { Text(stringResource(label)) }, leadingIcon = { Icon(HocketIcons.Filled.Schedule, null) }, enabled = actions.canChange, onClick = { menu = false; actions.extend(s, days) }, modifier = Modifier.testTag("shares.extend.$days"))
                            }
                        }
                        HorizontalDivider()
                        DropdownMenuItem(text = { Text(stringResource(R.string.shares_revoke), color = if (actions.canChange) MaterialTheme.colorScheme.error else androidx.compose.ui.graphics.Color.Unspecified) }, leadingIcon = { Icon(HocketIcons.Outlined.Delete, null, tint = if (actions.canChange) MaterialTheme.colorScheme.error else androidx.compose.ui.graphics.Color.Unspecified) }, enabled = actions.canChange, onClick = { menu = false; actions.revoke(s) }, modifier = Modifier.testTag("shares.revoke"))
                    }
                }
            }
        },
    ) { Text(name, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis) }
}

/** The link's description; an empty one clears it. */
@Composable
private fun DescriptionDialog(initial: String, onConfirm: (String) -> Unit, onDismiss: () -> Unit) {
    var text by remember { mutableStateOf(initial) }
    AlertDialog(onDismissRequest = onDismiss, title = { Text(stringResource(R.string.shares_edit_description)) },
        text = { OutlinedTextField(value = text, onValueChange = { text = it }, label = { Text(stringResource(R.string.shares_description_label)) }, singleLine = true, modifier = Modifier.testTag("shares.descriptionField")) },
        confirmButton = { TextButton(onClick = { onConfirm(text.trim()); onDismiss() }, modifier = Modifier.testTag("shares.descriptionSave")) { Text(stringResource(R.string.action_save)) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_cancel)) } })
}
