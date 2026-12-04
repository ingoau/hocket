package app.hocket.ui.components

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.LinearWavyProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import app.hocket.R
import app.hocket.core.Commands
import app.hocket.core.SettingKeys
import app.hocket.core.api.AccountInfo
import app.hocket.core.api.Job
import app.hocket.core.api.JobKind
import app.hocket.core.api.JobState
import app.hocket.core.api.JobWait
import app.hocket.core.api.Problem
import app.hocket.core.api.SyncProgress
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.icons.HocketIcons
import app.hocket.ui.screens.settings.setting

/** Tone of the account sheet's sync status badge. */
enum class SyncBadgeTone { Idle, Active, Error }

/** Compact summary shown in the account sheet's sync status badge. */
data class SyncBadgeSummary(
    val label: String,
    val tone: SyncBadgeTone,
    val spinning: Boolean,
)

/**
 * Activity status shared between the top-bar account button and the account sheet's sync badge,
 * ignoring historical library-sync failures superseded by a newer successful sync and excluding
 * paused or network-waiting jobs from the running count.
 */
data class AccountActivityStatus(
    val runningCount: Int,
    val hasProblems: Boolean,
)

fun accountActivityStatus(
    server: AccountInfo?,
    jobs: List<Job>,
    problems: List<Problem>,
): AccountActivityStatus {
    val lastSyncJob = jobs.filter { it.kind == JobKind.LibrarySync }.maxByOrNull { it.createdAt }
    val runningSync = if (lastSyncJob != null && (lastSyncJob.state == JobState.Running || (lastSyncJob.state == JobState.Queued && lastSyncJob.waiting == null))) 1 else 0
    val unsuccessfulSync = lastSyncJob?.takeIf { it.state == JobState.Failed && it.updatedAt > (server?.lastSync ?: 0.0) }
    val otherRunning = jobs.count { it.kind != JobKind.LibrarySync && (it.state == JobState.Running || (it.state == JobState.Queued && it.waiting == null)) }
    val otherFailed = jobs.any { it.kind != JobKind.LibrarySync && it.state == JobState.Failed }
    return AccountActivityStatus(
        runningCount = runningSync + otherRunning,
        hasProblems = problems.isNotEmpty() || unsuccessfulSync != null || otherFailed,
    )
}

/**
 * Derives the account sheet's compact sync badge state from the core's account, jobs, problems
 * and live sync progress, matching [SyncRow] and [accountActivityStatus] so button, badge and
 * detail sub-page always agree.
 */
@Composable
fun syncBadgeSummary(
    server: AccountInfo?,
    jobs: List<Job>,
    problems: List<Problem>,
    progress: SyncProgress?,
): SyncBadgeSummary? {
    val lastSyncJob = jobs.filter { it.kind == JobKind.LibrarySync }.maxByOrNull { it.createdAt }
    val activeSync = lastSyncJob?.takeIf { it.state == JobState.Running || it.state == JobState.Queued || it.state == JobState.Paused }
    val otherActive = jobs.filter { it.kind != JobKind.LibrarySync && (it.state == JobState.Running || (it.state == JobState.Queued && it.waiting == null)) }
    val otherFailed = jobs.filter { it.kind != JobKind.LibrarySync && it.state == JobState.Failed }
    val unsuccessful = lastSyncJob?.takeIf { (it.state == JobState.Failed || it.state == JobState.Cancelled) && it.updatedAt > (server?.lastSync ?: 0.0) }
    val live = progress?.takeIf { !it.finished && server != null && it.serverId == server.id && (activeSync?.state == JobState.Running || activeSync?.state == JobState.Paused) }
    val total = live?.total?.takeIf { it > 0u }
    if (server == null && activeSync == null && otherActive.isEmpty() && otherFailed.isEmpty() && problems.isEmpty()) return null

    return when {
        activeSync?.state == JobState.Paused -> SyncBadgeSummary(stringResource(R.string.sync_paused), SyncBadgeTone.Idle, spinning = false)
        activeSync?.waiting != null -> SyncBadgeSummary(waitingText(activeSync.waiting!!), SyncBadgeTone.Idle, spinning = false)
        activeSync != null && live != null && total != null && live.phase == "tracks" -> SyncBadgeSummary(
            "${stringResource(R.string.sync_phase, live.phase)}${stringResource(R.string.dot_separator)}${stringResource(R.string.sync_progress, live.done.toInt(), total.toInt())}",
            SyncBadgeTone.Active,
            spinning = true,
        )
        activeSync != null && live != null -> SyncBadgeSummary(stringResource(R.string.sync_phase, live.phase), SyncBadgeTone.Active, spinning = true)
        activeSync != null -> SyncBadgeSummary(stringResource(R.string.sync_waiting), SyncBadgeTone.Active, spinning = true)
        otherActive.isNotEmpty() -> SyncBadgeSummary(
            pluralStringResource(R.plurals.jobs_notification_many, otherActive.size, otherActive.size),
            SyncBadgeTone.Active,
            spinning = true,
        )
        unsuccessful?.state == JobState.Failed -> SyncBadgeSummary(
            stringResource(R.string.sync_failed_when, formatAgoPhrase(unsuccessful.updatedAt)),
            SyncBadgeTone.Error,
            spinning = false,
        )
        problems.isNotEmpty() -> SyncBadgeSummary(
            pluralStringResource(R.plurals.account_sync_problems, problems.size, problems.size),
            SyncBadgeTone.Error,
            spinning = false,
        )
        otherFailed.isNotEmpty() -> SyncBadgeSummary(
            pluralStringResource(R.plurals.account_sync_problems, otherFailed.size, otherFailed.size),
            SyncBadgeTone.Error,
            spinning = false,
        )
        unsuccessful != null -> SyncBadgeSummary(
            stringResource(R.string.sync_cancelled_when, formatAgoPhrase(unsuccessful.updatedAt)),
            SyncBadgeTone.Idle,
            spinning = false,
        )
        server?.lastSync != null -> SyncBadgeSummary(
            stringResource(R.string.sync_synced_when, formatAgoPhrase(server.lastSync!!)),
            SyncBadgeTone.Idle,
            spinning = false,
        )
        else -> SyncBadgeSummary(stringResource(R.string.sync_not_synced), SyncBadgeTone.Idle, spinning = false)
    }
}

/**
 * Sync status, active/recent jobs and problems, rendered inside the account sheet's Sync sub-page
 * as connected M3 Expressive cards on [menuRowColor]. Rendered in a [Column] (not a LazyColumn) so
 * the sheet's animated height glide measures its true content height.
 */
@Composable
fun SyncStatusContent(modifier: Modifier = Modifier) {
    val client = LocalCoreClient.current
    val jobs by client.jobs.collectAsStateWithLifecycleCompat()
    val problems by client.problems.collectAsStateWithLifecycleCompat()
    val sync by client.syncProgress.collectAsStateWithLifecycleCompat()
    val server by client.account.collectAsStateWithLifecycleCompat()
    // Library syncs are summarised by the sync row (latest run only), not listed one row per run.
    val lastSyncJob = jobs.filter { it.kind == JobKind.LibrarySync }.maxByOrNull { it.createdAt }
    val others = jobs.filter { it.kind != JobKind.LibrarySync }
    Column(modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        server?.let {
            Surface(shape = RoundedCornerShape(SegmentOuter), color = menuRowColor(), modifier = Modifier.fillMaxWidth().testTag("account.sync.card")) {
                SyncRow(it, lastSyncJob, sync)
            }
        }
        if (server == null && others.isEmpty() && problems.isEmpty()) {
            EmptyState(stringResource(R.string.empty_jobs_title), stringResource(R.string.empty_jobs_body))
        }
        if (others.isNotEmpty()) {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                GroupLabel(stringResource(R.string.jobs_activity_title), color = MaterialTheme.colorScheme.primary)
                others.forEachIndexed { i, job ->
                    Segment(i, others.size, color = menuRowColor()) { JobRow(job) }
                }
            }
        }
        if (problems.isNotEmpty()) {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                GroupLabel(
                    stringResource(R.string.problems_title),
                    color = MaterialTheme.colorScheme.error,
                    action = {
                        TextButton(onClick = { client.dispatch(app.hocket.core.api.Command.DismissAllProblems) }) {
                            Text(stringResource(R.string.problems_dismiss_all))
                        }
                    },
                )
                problems.forEachIndexed { i, p ->
                    Segment(i, problems.size, color = menuRowColor()) {
                        Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp, top = 12.dp, bottom = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                            Icon(HocketIcons.Filled.ErrorOutline, null, tint = MaterialTheme.colorScheme.error)
                            Spacer(Modifier.size(12.dp))
                            Column(Modifier.weight(1f)) {
                                Text(p.summary, style = MaterialTheme.typography.bodyLarge)
                                p.detail?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
                            }
                            if (p.retryable) IconButton(onClick = { client.dispatch(Commands.retryProblem(p.id)) }) { Icon(HocketIcons.Filled.Refresh, stringResource(R.string.action_retry)) }
                            IconButton(onClick = { client.dispatch(Commands.dismissProblem(p.id)) }) { Icon(HocketIcons.Filled.Close, stringResource(R.string.action_dismiss)) }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun JobRow(job: Job) {
    val client = LocalCoreClient.current
    Column(Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp, top = 10.dp, bottom = 10.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(job.label, style = MaterialTheme.typography.bodyLarge)
                val state = when (job.state) {
                    JobState.Queued -> job.waiting?.let { waitingText(it) } ?: stringResource(R.string.jobs_state_queued)
                    JobState.Running -> stringResource(R.string.jobs_state_running)
                    JobState.Paused -> stringResource(R.string.jobs_state_paused)
                    JobState.Done -> stringResource(R.string.jobs_state_done)
                    JobState.Failed -> stringResource(R.string.jobs_state_failed)
                    JobState.Cancelled -> stringResource(R.string.jobs_state_cancelled)
                }
                val progress = job.total?.let { stringResource(R.string.jobs_progress, job.done.toInt(), it.toInt()) } ?: job.done.toString()
                val failed = if (job.failed > 0u) stringResource(R.string.dot_separator) + stringResource(R.string.jobs_failed, job.failed.toInt()) else ""
                Text("$state${stringResource(R.string.dot_separator)}$progress$failed", style = MaterialTheme.typography.bodySmall,
                    color = if (job.state == JobState.Failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant)
            }
            when (job.state) {
                JobState.Running -> {
                    IconButton(onClick = { client.dispatch(Commands.pauseJob(job.id)) }) { Icon(HocketIcons.Filled.Pause, stringResource(R.string.jobs_pause)) }
                    if (job.cancellable) IconButton(onClick = { client.dispatch(Commands.cancelJob(job.id)) }) { Icon(HocketIcons.Filled.Cancel, stringResource(R.string.action_cancel)) }
                }
                JobState.Paused, JobState.Queued -> {
                    // A job waiting for the network starts by itself; there is nothing to resume.
                    if (job.waiting == null) IconButton(onClick = { client.dispatch(Commands.resumeJob(job.id)) }) { Icon(HocketIcons.Filled.PlayArrow, stringResource(R.string.jobs_resume)) }
                    if (job.cancellable) IconButton(onClick = { client.dispatch(Commands.cancelJob(job.id)) }) { Icon(HocketIcons.Filled.Cancel, stringResource(R.string.action_cancel)) }
                }
                JobState.Failed, JobState.Cancelled -> IconButton(onClick = { client.dispatch(Commands.retryJob(job.id)) }) { Icon(HocketIcons.Filled.Refresh, stringResource(R.string.action_retry)) }
                JobState.Done -> Icon(HocketIcons.Filled.CheckCircle, stringResource(R.string.jobs_done), tint = MaterialTheme.colorScheme.primary, modifier = Modifier.padding(12.dp))
            }
        }
        if (job.state == JobState.Running || job.state == JobState.Paused) {
            val total = job.total?.toFloat()?.takeIf { it > 0f }
            if (total != null) LinearWavyProgressIndicator(progress = { job.done.toFloat() / total }, modifier = Modifier.fillMaxWidth().padding(top = 6.dp, end = 8.dp))
            else LinearWavyProgressIndicator(modifier = Modifier.fillMaxWidth().padding(top = 6.dp, end = 8.dp))
        }
    }
}

/**
 * The server's sync as one row (design D): what it is doing or when it last finished, the library
 * size or live count beneath, one action at the end, and a thin progress line while it runs.
 */
@Composable
private fun SyncRow(server: AccountInfo, job: Job?, progress: SyncProgress?) {
    val client = LocalCoreClient.current
    val active = job?.takeIf { it.state == JobState.Running || it.state == JobState.Queued || it.state == JobState.Paused }
    // lastSync is only stamped on success, so a failed or cancelled run newer than it is the latest word.
    val unsuccessful = job?.takeIf { (it.state == JobState.Failed || it.state == JobState.Cancelled) && it.updatedAt > (server.lastSync ?: 0.0) }
    // A failed or cancelled run never reports finished, so its last progress lingers: only a job
    // that is running (or paused, for its count) owns it, and a queued one hasn't started yet.
    val live = progress?.takeIf { !it.finished && it.serverId == server.id && (active?.state == JobState.Running || active?.state == JobState.Paused) }
    val total = live?.total?.takeIf { it > 0u }
    val last = server.lastSync
    val error = MaterialTheme.colorScheme.error
    val headline = when {
        active?.state == JobState.Paused -> stringResource(R.string.sync_paused)
        active?.waiting != null -> waitingText(active.waiting!!)
        active != null && live != null -> stringResource(R.string.sync_phase, live.phase)
        active != null -> stringResource(R.string.sync_waiting)
        unsuccessful?.state == JobState.Failed -> stringResource(R.string.sync_failed_when, formatAgoPhrase(unsuccessful.updatedAt))
        unsuccessful != null -> stringResource(R.string.sync_cancelled_when, formatAgoPhrase(unsuccessful.updatedAt))
        last != null -> stringResource(R.string.sync_synced_when, formatAgoPhrase(last))
        else -> stringResource(R.string.sync_not_synced)
    }
    val tracks = server.lastSyncTracks?.toInt()
    val supporting = when {
        // Other phases report against the track total too, so only tracks get a count.
        active != null && live != null && total != null && live.phase == "tracks" -> stringResource(R.string.sync_progress, live.done.toInt(), total.toInt())
        // After a failure the last good run's size would read as the failed run's.
        active == null && unsuccessful == null && tracks != null -> pluralStringResource(R.plurals.sync_server_tracks, tracks, server.name, tracks)
        else -> server.name
    }
    Column(Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp, top = 8.dp, bottom = 8.dp)) {
        Row(Modifier.heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f).padding(vertical = 4.dp).semantics(mergeDescendants = true) {}) {
                Text(headline, style = MaterialTheme.typography.titleMedium, color = if (unsuccessful?.state == JobState.Failed) error else MaterialTheme.colorScheme.onSurface)
                Text(supporting, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            when {
                active == null && unsuccessful?.state == JobState.Failed -> TextButton(onClick = { client.dispatch(Commands.retryJob(unsuccessful.id)) }) { Text(stringResource(R.string.action_retry)) }
                active == null -> IconButton(onClick = { client.dispatch(Commands.syncLibrary(full = false)) }) {
                    Icon(HocketIcons.Filled.Sync, stringResource(R.string.settings_sync_now), tint = MaterialTheme.colorScheme.primary)
                }
                active.state == JobState.Paused -> TextButton(onClick = { client.dispatch(Commands.resumeJob(active.id)) }) { Text(stringResource(R.string.jobs_resume)) }
                active.cancellable -> TextButton(onClick = { client.dispatch(Commands.cancelJob(active.id)) }) { Text(stringResource(R.string.action_cancel), color = error) }
            }
        }
        // Nothing moves while the run waits for the network, so no progress line then.
        if (active != null && active.waiting == null) {
            // Other phases report against the track total too (albums by album offset), so only tracks get a fraction.
            val fraction = if (live != null && total != null && live.phase == "tracks") (live.done.toFloat() / total.toFloat()).coerceIn(0f, 1f) else null
            val line = Modifier.fillMaxWidth().padding(top = 4.dp, end = 8.dp, bottom = 4.dp).height(3.dp)
            when {
                fraction != null -> LinearProgressIndicator(progress = { fraction }, modifier = line, gapSize = 0.dp, drawStopIndicator = {})
                active.state == JobState.Paused -> LinearProgressIndicator(progress = { 0f }, modifier = line, gapSize = 0.dp, drawStopIndicator = {})
                else -> LinearProgressIndicator(modifier = line, gapSize = 0.dp)
            }
        }
    }
}

/**
 * What a job held back by the core ([Job.waiting]) waits for: Wi-Fi, a connection, or (offline only
 * because offline mode is on) the user turning offline mode off.
 */
@Composable
fun waitingText(wait: JobWait): String = when (wait) {
    JobWait.Metered -> stringResource(R.string.jobs_waiting_wifi)
    JobWait.Offline ->
        if (setting(SettingKeys.NETWORK_OFFLINE_MODE).bool == true) stringResource(R.string.jobs_waiting_offline_mode)
        else stringResource(R.string.jobs_waiting_connection)
}
