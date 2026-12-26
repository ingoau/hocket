package app.hocket.core.client

import app.hocket.core.Commands
import app.hocket.core.CoreHandle
import app.hocket.core.CoreKind
import app.hocket.core.Queries
import app.hocket.core.QueueWindows
import app.hocket.core.api.*
import android.util.Log
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.onSubscription

/** Identifies a track list for the page cache. */
data class TrackListKey(val serverId: ServerId, val sort: SortOrder, val descending: Boolean, val filter: FilterNode? = null)
/** An album list's pages; [exclude] (the pins a list shows first) is left out of them and their total. */
data class AlbumListKey(val serverId: ServerId, val sort: SortOrder, val descending: Boolean, val artistId: ArtistId? = null, val genre: String? = null, val exclude: List<AlbumId> = emptyList())
/** An artist list's pages; [exclude] (the pins a list shows first) is left out of them and their total. */
data class ArtistListKey(val serverId: ServerId, val sort: SortOrder = SortOrder.Default, val descending: Boolean = false, val exclude: List<ArtistId> = emptyList())
data class PlaylistTracksKey(val playlistId: PlaylistId)

/** The handoff picker as the UI sees it. */
data class HandoffPicker(val open: Boolean = false, val targets: List<DeviceInfo> = emptyList())

/** What kind of ids a selection holds, so toolbar actions can be queried for the right target. */
enum class SelectionKind { Tracks, Albums, Artists, Playlists, QueueItems }

/** A room diagnostics collection this recent is reused rather than asked again (the room's limit is one per 10 s). */
const val REUSE_ROOM_COLLECTION_MS = 15_000.0

/**
 * The app-side view of the core: forwards commands and queries, folds the event stream into
 * StateFlows for each snapshot piece, extrapolates position, caches list pages and holds the
 * multi-selection. No business logic lives here — every rule is the core's; this only shapes state
 * for Compose.
 *
 * One instance for the process, owned by the Application, across core restarts ([onCoreStopped]). Screens read the StateFlows with
 * `collectAsStateWithLifecycle` so the position ticker (a `WhileSubscribed` flow) runs only while a
 * screen that shows position is resumed.
 */
class CoreClient(
    val core: CoreHandle,
    parentScope: CoroutineScope,
    /** Wall-clock milliseconds: what the core's samples (`takenAt`) are stamped against. */
    val now: () -> Double = { System.currentTimeMillis().toDouble() },
) {
    /**
     * Everything this client runs (the event collector, derived flows, the position ticker, page
     * fetches), cancelled together by [close]: a client that is replaced must not
     * leave its coroutines, and through them itself and its caches, behind in the app's scope.
     */
    private val scope = CoroutineScope(parentScope.coroutineContext + SupervisorJob(parentScope.coroutineContext[kotlinx.coroutines.Job]))
    val kind: CoreKind get() = core.kind

    // -- snapshot pieces ---------------------------------------------------------------------------
    private val _account = MutableStateFlow<AccountInfo?>(null)
    /** The account this install is signed in to; null before setup and after logging out. */
    val account: StateFlow<AccountInfo?> = _account.asStateFlow()
    private val _session = MutableStateFlow<SessionDocument?>(null)
    val session: StateFlow<SessionDocument?> = _session.asStateFlow()
    private val _queue = MutableStateFlow(emptyQueue())
    /**
     * The queue view: the core's window around the pointer, extended with the rows the queue
     * screen paged in ([extendQueue]) with `Query.QueueRange`.
     */
    val queue: StateFlow<QueueView> = _queue.asStateFlow()
    /** The core's own window, as last sent. */
    private var queueBase: QueueView = emptyQueue()
    /** [queueBase] plus the pages fetched since it came (all current), where paging carries on from. */
    private var queueFetched: QueueView = emptyQueue()
    /** Rows wanted behind and ahead of the pointer ([extendQueue]); the core's window covers [QUEUE_WINDOW_SIDE] each way. */
    private var queueWant = QUEUE_WINDOW_SIDE to QUEUE_WINDOW_SIDE
    private var queuePaging: kotlinx.coroutines.Job? = null
    private val _transport = MutableStateFlow(emptyTransport())
    val transport: StateFlow<TransportState> = _transport.asStateFlow()
    private val _preview = MutableStateFlow<PreviewState?>(null)
    /** The song preview, or null when nothing is being previewed. */
    val preview: StateFlow<PreviewState?> = _preview.asStateFlow()
    /**
     * Latest stamp, including ~1 Hz ticks that do not republish [transport]. Written off the main
     * thread for those ticks (see [collector]); a flow so a paused [position] can wait on it.
     */
    private val _clock = MutableStateFlow(emptyTransport())
    private var clockTransport: TransportState
        get() = _clock.value
        set(value) { _clock.value = value }
    private val _nowPlaying = MutableStateFlow<QueueEntry?>(null)
    val nowPlaying: StateFlow<QueueEntry?> = _nowPlaying.asStateFlow()
    private val _connection = MutableStateFlow(emptyConnection())
    val connection: StateFlow<ConnectionState> = _connection.asStateFlow()
    private val _devices = MutableStateFlow<List<DeviceInfo>>(emptyList())
    val devices: StateFlow<List<DeviceInfo>> = _devices.asStateFlow()
    private val _handoff = MutableStateFlow(HandoffPicker())
    val handoffPicker: StateFlow<HandoffPicker> = _handoff.asStateFlow()
    private val _jobs = MutableStateFlow<List<Job>>(emptyList())
    val jobs: StateFlow<List<Job>> = _jobs.asStateFlow()
    private val _problems = MutableStateFlow<List<Problem>>(emptyList())
    val problems: StateFlow<List<Problem>> = _problems.asStateFlow()
    private val _undo = MutableStateFlow(emptyUndo())
    val undo: StateFlow<UndoState> = _undo.asStateFlow()
    private val _settings = MutableStateFlow<Map<String, Setting>>(emptyMap())
    val settings: StateFlow<Map<String, Setting>> = _settings.asStateFlow()
    private val _audio = MutableStateFlow(defaultAudioSettings())
    val audio: StateFlow<AudioSettings> = _audio.asStateFlow()
    private val _mediaSession = MutableStateFlow(emptyMediaSession())
    val mediaSession: StateFlow<MediaSessionState> = _mediaSession.asStateFlow()
    private val _resumeOffer = MutableStateFlow<ResumeOffer?>(null)
    val resumeOffer: StateFlow<ResumeOffer?> = _resumeOffer.asStateFlow()
    private val _sleepTimer = MutableStateFlow<SleepTimer?>(null)
    val sleepTimer: StateFlow<SleepTimer?> = _sleepTimer.asStateFlow()
    private val _network = MutableStateFlow<NetworkState?>(null)
    val network: StateFlow<NetworkState?> = _network.asStateFlow()
    private val _batterySaver = MutableStateFlow(app.hocket.core.Saver.OFF)
    /** Battery saver as engaged now; test a feature with [app.hocket.core.has]. */
    val batterySaver: StateFlow<BatterySaver> = _batterySaver.asStateFlow()
    private val _syncProgress = MutableStateFlow<SyncProgress?>(null)
    val syncProgress: StateFlow<SyncProgress?> = _syncProgress.asStateFlow()
    private val _savedQueues = MutableStateFlow<List<SavedQueue>>(emptyList())
    val savedQueues: StateFlow<List<SavedQueue>> = _savedQueues.asStateFlow()
    private val _stash = MutableStateFlow<List<StashItem>>(emptyList())
    /** The song stash, in order (#150). */
    val stash: StateFlow<List<StashItem>> = _stash.asStateFlow()
    private val _albumResumeRevision = MutableStateFlow(0)
    /** Bumped when album resume points change, so an open album page refetches. */
    val albumResumeRevision: StateFlow<Int> = _albumResumeRevision.asStateFlow()
    private val _albumResumes = MutableStateFlow<List<AlbumResumePoint>>(emptyList())
    /** Every album with a resume point (empty while resume is off), as the core last announced. */
    val albumResumes: StateFlow<List<AlbumResumePoint>> = _albumResumes.asStateFlow()
    private val _pins = MutableStateFlow<List<Pin>>(emptyList())
    val pins: StateFlow<List<Pin>> = _pins.asStateFlow()
    private val _artworkGeneration = MutableStateFlow(0L)
    val artworkGeneration = _artworkGeneration.asStateFlow()
    private val _storage = MutableStateFlow(StorageSummary(0.0, 0.0, 0.0))
    val storage: StateFlow<StorageSummary> = _storage.asStateFlow()
    private val _filters = MutableStateFlow<List<Filter>>(emptyList())
    val filters: StateFlow<List<Filter>> = _filters.asStateFlow()
    private val _outputDevices = MutableStateFlow<List<OutputDevice>>(emptyList())
    val outputDevices: StateFlow<List<OutputDevice>> = _outputDevices.asStateFlow()
    private val _playerNotice = MutableStateFlow<EventPlayerNoticeInner?>(null)
    /**
     * The player-bar notice: its stable [EventPlayerNoticeInner.code] (match on this; the UI has
     * its own strings), [EventPlayerNoticeInner.detail] and the core's English message. Null when
     * cleared.
     */
    val playerNotice: StateFlow<EventPlayerNoticeInner?> = _playerNotice.asStateFlow()
    private val _lyrics = MutableStateFlow<Map<TrackId, Lyrics?>>(emptyMap())
    /** Lyrics per track id as they arrive (`null` = fetched, none). */
    val lyrics: StateFlow<Map<TrackId, Lyrics?>> = _lyrics.asStateFlow()
    private val _lyricsGeneration = MutableStateFlow(0)
    /** Bumped when the core forgets its cached lyrics: any copy a screen holds of its own is stale. */
    val lyricsGeneration: StateFlow<Int> = _lyricsGeneration.asStateFlow()
    private val _started = MutableStateFlow(false)
    /** True once the first snapshot has arrived; screens show a loading indicator before that. */
    val started: StateFlow<Boolean> = _started.asStateFlow()
    private val _restarting = MutableStateFlow(false)
    /** The core has stopped ([onCoreStopped]) and the next one hasn't sent its state yet: the flows hold the last known one. */
    val restarting: StateFlow<Boolean> = _restarting.asStateFlow()

    // -- one-shot streams --------------------------------------------------------------------------
    private val _toasts = MutableSharedFlow<Toast>(extraBufferCapacity = 16)
    val toasts: SharedFlow<Toast> = _toasts.asSharedFlow()
    private val _searchResults = MutableSharedFlow<SearchResults>(extraBufferCapacity = 16)
    val searchResults: SharedFlow<SearchResults> = _searchResults.asSharedFlow()
    private val _errors = MutableSharedFlow<EventErrorInner>(extraBufferCapacity = 16)
    val errors: SharedFlow<EventErrorInner> = _errors.asSharedFlow()
    private val _accountUpdates = MutableSharedFlow<AccountInfo?>(extraBufferCapacity = 16)
    /**
     * Every `AccountChanged`, even one equal to the last ([account] skips those): a re-sign-in to the
     * same account (same id, same details) still answers here.
     */
    val accountUpdates: SharedFlow<AccountInfo?> = _accountUpdates.asSharedFlow()
    private val _ytmSignInFailed = MutableSharedFlow<String>(extraBufferCapacity = 16)
    /** `YtmSignInFailed`: a Google sign-in didn't go through; the core's words for setup to show. */
    val ytmSignInFailed: SharedFlow<String> = _ytmSignInFailed.asSharedFlow()
    private val _libraryChanged = MutableSharedFlow<EventLibraryChangedInner>(extraBufferCapacity = 16)
    val libraryChanged: SharedFlow<EventLibraryChangedInner> = _libraryChanged.asSharedFlow()
    private val _libraryItemsChanged = MutableSharedFlow<EventLibraryItemsChangedInner>(extraBufferCapacity = 16)
    /**
     * Ratings and loves as they stand now (set here, undone, or set on another signed-in device):
     * patch held copies with [LibraryPatches]. A `libraryChanged` follows for lists.
     */
    val libraryItemsChanged: SharedFlow<EventLibraryItemsChangedInner> = _libraryItemsChanged.asSharedFlow()
    private val _playlistChanged = MutableSharedFlow<EventPlaylistChangedInner>(extraBufferCapacity = 16)
    /** A playlist's row now (`null` = deleted), from here or another device. */
    val playlistChanged: SharedFlow<EventPlaylistChangedInner> = _playlistChanged.asSharedFlow()
    private val _libraryGeneration = MutableStateFlow(0)
    /**
     * Bumped on every `LibraryChanged` (which the core also sends after each `LibraryItemsChanged`
     * and `PlaylistChanged`). Key refetches on this rather than on [libraryChanged]'s last value:
     * two identical payloads in a row (rating the same track twice, the same change arriving from
     * another device) are equal and would not restart a `LaunchedEffect`.
     */
    val libraryGeneration: StateFlow<Int> = _libraryGeneration.asStateFlow()
    /** The latest `LibraryChanged` payloads, each with the [libraryGeneration] it bumped to. */
    private val libraryLog = ArrayDeque<Pair<Int, EventLibraryChangedInner>>()

    /**
     * The `LibraryChanged` payloads that moved [libraryGeneration] past [after] up to [upTo], in
     * order, or null when the log no longer reaches back that far (treat that as "anything changed").
     * Lets a screen skip a refetch for changes that cannot touch it, without missing any.
     */
    fun libraryChanges(after: Int, upTo: Int): List<EventLibraryChangedInner>? = synchronized(libraryLog) {
        val first = libraryLog.firstOrNull()?.first
        when {
            upTo <= after -> emptyList()
            first == null || first > after + 1 -> null
            else -> libraryLog.filter { it.first > after && it.first <= upTo }.map { it.second }
        }
    }
    private val _exports = MutableSharedFlow<Event>(extraBufferCapacity = 4)
    /** `NspExported` and `ConfigExported`, for the share sheet. */
    val exports: SharedFlow<Event> = _exports.asSharedFlow()
    private val _diagnosticsRequests = MutableSharedFlow<EventDiagnosticsRequestedInner>(extraBufferCapacity = 4)
    /** Another device in the Connect room asks for this one's diagnostics (developer mode is on here). */
    val diagnosticsRequests: SharedFlow<EventDiagnosticsRequestedInner> = _diagnosticsRequests.asSharedFlow()
    private val _roomDiagnostics = MutableStateFlow<RoomDiagnosticsStatus?>(null)
    /**
     * The newest room diagnostics collection, as it goes. [collectRoomDiagnostics] runs one at a
     * time, so this is always the one it is running (or ran last).
     */
    val roomDiagnostics: StateFlow<RoomDiagnosticsStatus?> = _roomDiagnostics.asStateFlow()
    private val _reportUpload = MutableStateFlow<ReportUploadStatus?>(null)
    /**
     * Where the "Save to Coordinator" report upload stands (`null`: none), from
     * `ReportUploadChanged` and a `Query.ReportUpload` when the core starts (an upload interrupted by
     * quitting resumes then). Drives the app-wide upload bar and the upload's foreground service.
     */
    val reportUpload: StateFlow<ReportUploadStatus?> = _reportUpload.asStateFlow()
    /** Bumped by every `ReportUploadChanged`, so a slower startup query never overwrites a newer event. */
    @Volatile private var reportUploadEvents = 0
    private var roomCollection: Deferred<String?>? = null
    /** The newest finished collection's text, and when it finished. */
    private var lastRoomCollection: Pair<String, Double>? = null
    private val _actionsChanged = MutableSharedFlow<String>(extraBufferCapacity = 4)
    val actionsChanged: SharedFlow<String> = _actionsChanged.asSharedFlow()

    // -- derived -----------------------------------------------------------------------------------
    val isPlaying: StateFlow<Boolean> = _transport.mapState(scope) { it.position.isPlaying }
    /** Buffering only: the mini player should not recompose on every transport stamp. */
    val buffering: StateFlow<Boolean> = _transport.mapState(scope) { it.buffering }
    val ownsTransport: StateFlow<Boolean> = _mediaSession.mapState(scope) { it.ownsTransport }
    /** Jobs that are still doing something: not finished, and not held back until the network allows them ([Job.waiting]). */
    val activeJobs: StateFlow<List<Job>> = _jobs.mapState(scope) { jobs -> jobs.filter { (it.state == JobState.Queued && it.waiting == null) || it.state == JobState.Running || it.state == JobState.Paused } }
    /** "Finished with problems" for the indicator. */
    val finishedWithProblems: StateFlow<Boolean> = _jobs.mapState(scope) { jobs -> jobs.any { it.state == JobState.Failed } }

    // -- position ----------------------------------------------------------------------------------
    /** Extrapolated position right now, for frame-driven consumers (lyrics via `withFrameNanos`). */
    fun positionNow(): Long {
        val duration = _nowPlaying.value?.track?.durationMs?.toLong()
        return PositionClock.extrapolate(clockTransport, now(), _connection.value.clockOffsetMs, duration)
    }

    /** What [positionNow] extrapolates from at one moment; hand it to [awaitPositionMayMove]. */
    class PositionMark internal constructor(internal val stamp: TransportState, internal val entry: QueueEntry?) {
        /** The position advances on its own (playing); otherwise it is frozen until a new stamp. */
        val moving: Boolean get() = stamp.position.isPlaying
    }

    fun positionMark(): PositionMark = PositionMark(_clock.value, _nowPlaying.value)

    /**
     * Returns at once while [mark]'s position moves. While it cannot (paused, stopped, nothing
     * loaded) suspends until a new stamp (a seek, play, a tick) or another track arrives after
     * [mark], so frame and timer loops sleep instead of re-reading a frozen position.
     */
    suspend fun awaitPositionMayMove(mark: PositionMark) {
        if (mark.moving) return
        combine(_clock, _nowPlaying) { t, e -> t !== mark.stamp || e !== mark.entry }.first { it }
    }

    /**
     * ~30 Hz position while subscribed and playing; nothing runs when no screen collects it, and a
     * paused player is not polled ([awaitPositionMayMove]). For smooth motion only: progress bars
     * use [progress]. Lyrics uses [positionNow] on its own frame loop.
     */
    val position: StateFlow<Long> = positionTicker(POSITION_TICK_MS)

    /**
     * Position at ~4 Hz, for progress bars and clocks (the mini player's line, the seek bar, the
     * playing queue's time): a quarter second on a track of minutes is about a pixel, and waking
     * the UI 30 times a second for it costs battery. Runs only while subscribed, like [position].
     */
    val progress: StateFlow<Long> = positionTicker(PROGRESS_TICK_MS)

    /**
     * Emits [positionNow] every [periodMs] while playing, and at once when the position jumps (a
     * seek, play or pause, another track) rather than at the next tick: a slow ticker would
     * otherwise show a seek up to a period late. Paused, it waits for the next stamp.
     */
    private fun positionTicker(periodMs: Long): StateFlow<Long> = flow {
        while (true) {
            val mark = positionMark()
            emit(positionNow())
            if (mark.moving) withTimeoutOrNull(periodMs) { awaitPositionJump(mark) }
            else awaitPositionMayMove(mark)
        }
    }.stateIn(scope, SharingStarted.WhileSubscribed(stopTimeoutMillis = 500), 0L)

    /**
     * Suspends until the position stops following [mark]: another track, play or pause, or a
     * stamp that puts it more than [POSITION_JUMP_MS] from where [mark] would (a seek). The
     * playing player's routine re-stamps (~1 Hz) agree with [mark] and do not count.
     */
    private suspend fun awaitPositionJump(mark: PositionMark) {
        combine(_clock, _nowPlaying) { t, e ->
            when {
                e !== mark.entry -> true
                t === mark.stamp -> false
                t.position.isPlaying != mark.stamp.position.isPlaying -> true
                else -> {
                    val at = now()
                    val offset = _connection.value.clockOffsetMs
                    val duration = e?.track?.durationMs?.toLong()
                    kotlin.math.abs(PositionClock.extrapolate(t, at, offset, duration) - PositionClock.extrapolate(mark.stamp, at, offset, duration)) > POSITION_JUMP_MS
                }
            }
        }.first { it }
    }

    // -- page caches -------------------------------------------------------------------------------
    val trackPages = PageCache<TrackListKey, Track>(scope) { key, offset, limit ->
        when (val r = query(Queries.tracks(key.serverId, Page(offset.toUInt(), limit.toUInt()), key.sort, key.descending, key.filter))) {
            is QueryResult.Tracks -> PageCache.Page(r.data.items, r.data.offset.toInt(), r.data.total.toInt())
            null -> unavailable() // leave the page absent; the next ensure() retries
            else -> PageCache.Page(emptyList(), offset, 0)
        }
    }
    val albumPages = PageCache<AlbumListKey, Album>(scope) { key, offset, limit ->
        when (val r = query(Queries.albums(key.serverId, Page(offset.toUInt(), limit.toUInt()), key.sort, key.descending, key.artistId, key.genre, key.exclude))) {
            is QueryResult.Albums -> PageCache.Page(r.data.items, r.data.offset.toInt(), r.data.total.toInt())
            null -> unavailable() // leave the page absent; the next ensure() retries
            else -> PageCache.Page(emptyList(), offset, 0)
        }
    }
    val artistPages = PageCache<ArtistListKey, Artist>(scope, pageSize = 100) { key, offset, limit ->
        when (val r = query(Queries.artists(key.serverId, Page(offset.toUInt(), limit.toUInt()), key.sort, key.descending, key.exclude))) {
            is QueryResult.Artists -> PageCache.Page(r.data.items, r.data.offset.toInt(), r.data.total.toInt())
            null -> unavailable() // leave the page absent; the next ensure() retries
            else -> PageCache.Page(emptyList(), offset, 0)
        }
    }
    val playlistTrackPages = PageCache<PlaylistTracksKey, Track>(scope) { key, offset, limit ->
        when (val r = query(Queries.playlistTracks(key.playlistId, Page(offset.toUInt(), limit.toUInt())))) {
            is QueryResult.Tracks -> PageCache.Page(r.data.items, r.data.offset.toInt(), r.data.total.toInt())
            null -> unavailable() // leave the page absent; the next ensure() retries
            else -> PageCache.Page(emptyList(), offset, 0)
        }
    }

    private fun unavailable(): Nothing = throw IllegalStateException("the core did not answer")

    // -- selection ---------------------------------------------------------------------------------
    private val _selection = MutableStateFlow(Selection())
    val selection: StateFlow<Selection> = _selection.asStateFlow()
    private val _selectionKind = MutableStateFlow(SelectionKind.Tracks)
    val selectionKind: StateFlow<SelectionKind> = _selectionKind.asStateFlow()

    /** Selected songs' references by id: the selection lists ids, commands name references. */
    private val selectedRefs = mutableMapOf<String, TrackRef>()

    /** Toggle a song in the selection (it remembers the song's account). */
    fun toggleSelected(track: TrackRef) {
        selectedRefs[track.id] = track
        toggleSelected(SelectionKind.Tracks, track.id)
    }

    private fun trackRefs(ids: List<String>): List<TrackRef> {
        val fallback = _account.value?.id.orEmpty()
        return ids.map { selectedRefs[it] ?: TrackRef(fallback, it) }
    }

    fun toggleSelected(kind: SelectionKind, id: String) {
        if (_selectionKind.value != kind && _selection.value.active) clearSelection()
        _selectionKind.value = kind
        _selection.update { it.toggle(id) }
        publishSelection()
    }

    /**
     * The list a screen shows selectable rows of, by query: a select-all over it (an inverted
     * selection) then names its rows as [Commands.rows], so actions cover rows not loaded. Null
     * clears it (only if it is still [list]'s, so a screen leaving doesn't clear its successor's).
     */
    private data class Listed(val kind: SelectionKind, val list: ListSource, val total: Int)
    private var listed: Listed? = null
    /**
     * The list [clearSelectionList] last let go of: a screen whose list changes (a filter, sort or
     * pin) clears the old one before it names the new one, and a select-all over the old one must
     * still not carry over to it.
     */
    private var letGo: Listed? = null

    fun setSelectionList(kind: SelectionKind, list: ListSource, total: Int) {
        val was = listed ?: letGo
        listed = Listed(kind, list, total)
        letGo = null
        // A select-all over the old list doesn't carry to a new one.
        if (was != null && was.list != list && _selectionKind.value == kind && _selection.value.inverted) clearSelection()
        else if (_selectionKind.value == kind && _selection.value.inverted) publishSelection()
    }

    fun clearSelectionList(list: ListSource) {
        val l = listed
        if (l?.list == list) {
            letGo = l
            listed = null
        }
    }

    /** Selects every row of the list a screen named with [setSelectionList]; false when none is named. */
    fun selectAllListed(): Boolean {
        val l = listed ?: return false
        selectAll(l.kind, l.total)
        return true
    }

    fun selectAll(kind: SelectionKind, total: Int) {
        _selectionKind.value = kind
        _selection.update { it.selectAll(total) }
        publishSelection()
    }

    /** Selects exactly [ids] (every row of a short, fully known list: the queue's upcoming entries). */
    fun selectIds(kind: SelectionKind, ids: Collection<String>) {
        if (_selectionKind.value != kind && _selection.value.active) clearSelection()
        _selectionKind.value = kind
        _selection.update { Selection(ids = ids.toSet(), total = it.total) }
        publishSelection()
    }

    /** Selects exactly these songs (an album's or a playlist's every song), remembering their sources. */
    fun selectTracks(tracks: Collection<TrackRef>) {
        tracks.forEach { selectedRefs[it.id] = it }
        selectIds(SelectionKind.Tracks, tracks.map { it.id })
    }

    /**
     * Applies [selection] for [kind], remembering any [tracks] references; no-op when unchanged.
     * Pass [publish] = false during high-frequency drag updates and call [publishSelectionNow] once
     * the gesture settles to avoid per-row IPC churn.
     */
    fun setSelection(kind: SelectionKind, selection: Selection, tracks: Collection<TrackRef> = emptyList(), publish: Boolean = true) {
        tracks.forEach { selectedRefs[it.id] = it }
        if (_selectionKind.value == kind && _selection.value == selection) return
        _selectionKind.value = kind
        _selection.value = selection
        if (publish) publishSelection()
    }

    /** Publishes the current selection snapshot to the core (e.g. when a drag-select gesture ends). */
    fun publishSelectionNow() = publishSelection()

    fun setSelectionTotal(total: Int) = _selection.update { it.withTotal(total) }

    fun clearSelection() {
        if (_selection.value.active) {
            _selection.update { it.clear() }
            publishSelection()
        }
    }

    /** The core snapshots the selection alongside commands so undo can restore it. */
    private fun publishSelection() {
        val target = if (!_selection.value.active) ActionTarget.None else selectionTarget()
        dispatch(Commands.setSelection(target))
    }

    /**
     * The selection as an action target (`Query.Actions`, commands). A select-all (inverted) over
     * the list named by [setSelectionList] is that list's rows less the ones unticked, resolved by
     * the core ([ActionTarget.None] with no list named: its ids are the unticked rows); anything
     * else names its ids.
     */
    fun selectionTarget(): ActionTarget {
        val sel = _selection.value
        val ids = sel.ids.toList()
        val l = listed
        if (sel.inverted) {
            // Its ids are the rows left out: without the list they belong to there is nothing to name.
            return if (l != null && l.kind == _selectionKind.value) Commands.rows(l.list, exclude = ids) else ActionTarget.None
        }
        return when (_selectionKind.value) {
            SelectionKind.Tracks -> Commands.tracks(trackRefs(ids))
            SelectionKind.Albums -> Commands.albums(ids)
            SelectionKind.Artists -> Commands.artists(ids)
            SelectionKind.Playlists -> Commands.playlists(ids)
            SelectionKind.QueueItems -> Commands.queueItems(ids)
        }
    }

    // -- plumbing ----------------------------------------------------------------------------------
    /**
     * Folds the core's events into the flows above. Position ticks (which only move [positionNow]'s
     * stamp) and events this client ignores are settled on the core's event thread, before the hop
     * to [scope]'s (main) thread: during playback that is ~1 Hz of main-looper wakeups saved, with
     * the screen on or off, for as long as the service keeps the core.
     */
    /**
     * Completes once [collector] is subscribed to [Core.events]. That flow keeps no replay, so a
     * snapshot (or `Started`) emitted before then would be lost and the client would wait for one
     * forever (a cold start stuck behind the splash, then the loading screen): [requestSnapshot]
     * waits for it. Declared before [collector], which may subscribe during construction.
     */
    private val subscribed = CompletableDeferred<Unit>()

    private val collector: kotlinx.coroutines.Job = scope.launch {
        var seen: TransportState? = null
        core.events
            .onSubscription { subscribed.complete(Unit) }
            .filter { event ->
                when (event) {
                    is Event.TransportChanged -> {
                        val next = event.data.transport
                        val prev = seen
                        seen = next
                        if (prev != null && prev.isPositionTick(next)) {
                            clockTransport = next
                            false
                        } else {
                            true
                        }
                    }
                    is Event.Backend, is Event.Log, is Event.ShortcutsChanged -> false
                    else -> true
                }
            }
            .flowOn(Dispatchers.Unconfined)
            .collect(::onEvent)
    }

    fun dispatch(command: Command) = core.dispatch(command)

    /** Saves a report on the coordinator (`docs/reports.md`); progress arrives on [reportUpload]. */
    fun startReportUpload(note: String, bundle: String, attachments: List<ReportAttachment>) =
        dispatch(Command.StartReportUpload(CommandStartReportUploadInner(note, bundle, attachments)))

    /** Tries the failed report upload again, from where it stopped. */
    fun retryReportUpload() = dispatch(Command.RetryReportUpload)

    /** Forgets the report upload, cancelling it if it is still running. */
    fun dismissReportUpload() = dispatch(Command.DismissReportUpload)

    private var stashEvents = 0

    /** The snapshot carries no stash: ask, unless an event answers first. */
    private fun refreshStash() {
        val seen = stashEvents
        scope.launch {
            val result = query(Query.Stash) as? QueryResult.StashItems ?: return@launch
            if (stashEvents == seen) _stash.value = result.data
        }
    }

    /** Asks where the report upload stands (core start, snapshots), unless an event answers first. */
    private fun refreshReportUpload() {
        val seen = reportUploadEvents
        scope.launch {
            val result = query(Query.ReportUpload) as? QueryResult.ReportUpload ?: return@launch
            if (reportUploadEvents == seen) _reportUpload.value = result.data
        }
    }

    /**
     * `Query.RoomDiagnostics`, one at a time: a call while one runs joins it. It runs in the
     * client's scope, so a caller that stops waiting (a page that closes) leaves it to finish for
     * the next one rather than starting a second collection alongside. The room turns away a
     * second request within 10 s (the core then answers with the collection before), so unless
     * [force]d (Refresh) a collection that recent is reused. Only the room's answers count: "not
     * collected" (developer mode off, Connect not running) is asked again next time.
     */
    suspend fun collectRoomDiagnostics(force: Boolean = false): String? {
        val running = synchronized(this) {
            roomCollection?.takeIf { it.isActive }?.let { return@synchronized it }
            val last = lastRoomCollection
            if (!force && last != null && now() - last.second < REUSE_ROOM_COLLECTION_MS) return last.first
            scope.async {
                val text = (query(Query.RoomDiagnostics) as? QueryResult.Text)?.data
                if (text != null && !text.startsWith("Other devices: not collected")) synchronized(this@CoreClient) { lastRoomCollection = text to now() }
                text
            }.also { roomCollection = it }
        }
        return running.await()
    }

    /**
     * Async request/response, failing soft: `null` when the core cannot answer (it has shut down or
     * been freed while a screen was still composing, the release build's dead core, a query the core
     * rejects). Screens run this from composition coroutines (`LaunchedEffect`, `produceState`),
     * where a throw would crash the app; every caller already treats a missing result as "nothing".
     * Cancellation still propagates.
     */
    suspend fun query(query: Query): QueryResult? = try {
        core.query(query)
    } catch (e: CancellationException) {
        throw e
    } catch (e: Exception) {
        // The query type only: a payload can hold search text or ids.
        Log.w(TAG, "query ${query::class.simpleName} failed: ${e.javaClass.simpleName}")
        _queryFailures.value += 1
        null
    }

    /**
     * [id]'s lyrics as the core has them cached; null has it look for some, which come through
     * [lyrics]. What it has replaces a "none" there: that may be from while the server was out of
     * reach, and the core says nothing when it finds the lyrics later, ahead of playing the song.
     */
    suspend fun lyricsOf(id: TrackId): Lyrics? {
        val none = _lyrics.value.let { it.containsKey(id) && it[id] == null }
        val doc = (query(Queries.lyrics(id)) as? QueryResult.LyricsResult)?.data
        if (none && doc != null) _lyrics.update { if (it.containsKey(id) && it[id] == null) it + (id to doc) else it }
        return doc
    }

    private val _queryFailures = MutableStateFlow(0)
    /** How many queries failed soft (diagnostics and tests). */
    val queryFailures: StateFlow<Int> = _queryFailures.asStateFlow()

    /** Ask the core to re-emit everything. Call on (re)attach; sent once this client is listening. */
    fun requestSnapshot() {
        if (subscribed.isCompleted) dispatch(Command.RequestSnapshot)
        else scope.launch { subscribed.await(); dispatch(Command.RequestSnapshot) }
    }

    /** One `Query.Artwork` in flight, shared by everyone asking for its cover and size meanwhile. */
    private class ArtworkLookup(val result: Deferred<String?>) { var waiters = 0 }
    private val artworkLookups = HashMap<String, ArtworkLookup>()

    /**
     * Resolves artwork at one of the fixed sizes to a local path, or null. Concurrent asks for the
     * same cover and size (the mini player, a queue row and the now-playing page all showing one
     * cover) share one query; it is cancelled, and the core drops its fetch, only once every asker
     * has left. [display]: only shown, so a cached copy a little larger does ([Queries.artwork]).
     */
    suspend fun artworkPath(id: String?, size: Int, display: Boolean = false): String? {
        if (id.isNullOrEmpty()) return null
        val key = "${_artworkGeneration.value}@$id@$size/$display"
        val lookup = synchronized(artworkLookups) {
            artworkLookups.getOrPut(key) {
                ArtworkLookup(scope.async(start = kotlinx.coroutines.CoroutineStart.LAZY) { (query(Queries.artwork(id, size, display)) as? QueryResult.Path)?.data })
            }.also { it.waiters++ }
        }
        lookup.result.start()
        try {
            return lookup.result.await()
        } finally {
            synchronized(artworkLookups) {
                if (--lookup.waiters == 0) {
                    if (artworkLookups[key] === lookup) artworkLookups.remove(key)
                    if (!lookup.result.isCompleted) lookup.result.cancel()
                }
            }
        }
    }

    suspend fun actions(surface: String, target: ActionTarget): List<ActionDescriptor> =
        (query(Queries.actions(surface, target)) as? QueryResult.Actions)?.data ?: emptyList()

    /** An item menu's rows in display order ([Queries.menu]); empty when the core can't answer. */
    suspend fun menu(target: ActionTarget, screen: MenuScreen = MenuScreen.List, appItems: List<String> = emptyList(), extras: Int = 0): MenuLayout =
        (query(Queries.menu(target, screen, appItems, extras)) as? QueryResult.Menu)?.data ?: MenuLayout(emptyList())

    /** Every customisable item menu row with its tier ([Queries.menuItems]). */
    suspend fun menuItems(): List<MenuItemInfo> = (query(Queries.menuItems()) as? QueryResult.MenuItems)?.data ?: emptyList()

    fun applySnapshot(s: Snapshot) {
        _account.value = s.account
        _session.value = s.session
        setQueue(s.queue)
        clockTransport = s.transport
        _transport.value = s.transport
        _nowPlaying.value = s.queue.current
        _connection.value = s.connection
        _devices.value = s.devices
        _jobs.value = s.jobs
        _problems.value = s.problems
        _undo.value = s.undo
        _settings.value = s.settings.associateBy { it.key }
        _audio.value = s.audio
        _mediaSession.value = s.mediaSession
        _resumeOffer.value = s.resumeOffer
        _sleepTimer.value = s.sleepTimer
        _network.value = s.network
        _batterySaver.value = s.batterySaver
        _syncProgress.value = s.syncProgress
        s.session?.let { _savedQueues.value = it.savedQueues }
        _started.value = true
        _restarting.value = false
    }

    /**
     * The core behind [core] has stopped (the playback service's idle stop) and another will take
     * its place ([app.hocket.core.RestartableCore]). What it was doing has ended with it; everything
     * else stays as it was, for screens to keep showing.
     */
    fun onCoreStopped() {
        if (!_started.value) return
        _restarting.value = true
        _jobs.value = emptyList()
        _syncProgress.value = null
        reportUploadEvents++
        _reportUpload.value = null
        _preview.value = null
        _playerNotice.value = null
        val last = clockTransport
        if (last.position.isPlaying) {
            val stopped = last.copy(position = last.position.copy(positionMs = positionNow().toUInt(), takenAt = now(), isPlaying = false))
            clockTransport = stopped
            _transport.value = stopped
        }
    }

    /**
     * The next core is attached: ask it for its state, and have screens refetch what they show, as
     * a change it made before this client was listening went unseen.
     */
    fun onCoreRestarted() {
        requestSnapshot()
        trackPages.invalidate()
        albumPages.invalidate()
        artistPages.invalidate()
        playlistTrackPages.invalidate()
        _account.value?.let { onEvent(Event.LibraryChanged(EventLibraryChangedInner(it.id, emptyList(), emptyList()))) }
    }

    fun onEvent(event: Event) {
        when (event) {
            // `Started` once per core; `Snapshot` on every RequestSnapshot (UI attach, service reconnect).
            is Event.Started -> { applySnapshot(event.data.snapshot); refreshReportUpload(); refreshStash() }
            is Event.Snapshot -> { applySnapshot(event.data.snapshot); refreshReportUpload(); refreshStash() }
            is Event.AccountChanged -> { _account.value = event.data.account; _accountUpdates.tryEmit(event.data.account) }
            is Event.SyncProgress -> _syncProgress.value = event.data.progress
            is Event.LibraryChanged -> {
                val sid = event.data.server_id
                val tables = event.data.tables
                if ("artwork" in tables) {
                    _artworkGeneration.value++
                    if (tables.size == 1) return
                }
                val ids = event.data.ids
                val all = tables.isEmpty()
                if (all || "tracks" in tables) {
                    if (!all && ids.isNotEmpty() && tables.all { it == "tracks" || it == "play_history" }) {
                        val idSet = ids.toHashSet()
                        trackPages.invalidateMatching(
                            keyPredicate = { it.serverId == sid },
                            invalidateAllForKey = { k ->
                                // Filtered lists (e.g. Available offline, Loved, Smart filters) or
                                // play-count/rating sorts can add/remove/reorder rows on a track update.
                                k.filter != null || k.sort == SortOrder.PlayCount || k.sort == SortOrder.Rating
                            },
                            pageMatches = { items -> items.any { it.id in idSet } },
                        )
                    } else {
                        trackPages.invalidate { it.serverId == sid }
                    }
                }
                if (all || "albums" in tables) albumPages.invalidate { it.serverId == sid }
                if (all || "artists" in tables) artistPages.invalidate { it.serverId == sid }
                if (all || "playlists" in tables) playlistTrackPages.invalidate()
                // Logged before the bump, so whoever sees the new generation finds its payload.
                synchronized(libraryLog) {
                    val gen = _libraryGeneration.value + 1
                    libraryLog.addLast(gen to event.data)
                    if (libraryLog.size > LIBRARY_LOG) libraryLog.removeFirst()
                    _libraryGeneration.value = gen
                }
                _libraryChanged.tryEmit(event.data)
            }
            is Event.LibraryItemsChanged -> {
                val items = event.data.items
                // The core re-emits these when the item is queued; patching now keeps the player
                // and the queue in step with the rows that change below.
                queueBase = LibraryPatches.queue(queueBase, items)
                queueFetched = LibraryPatches.queue(queueFetched, items)
                _queue.update { prev ->
                    val next = LibraryPatches.queue(prev, items)
                    if (next === prev) prev else next
                }
                _nowPlaying.update { e -> e?.let { LibraryPatches.entry(it, items) } }
                _libraryItemsChanged.tryEmit(event.data)
            }
            is Event.PlaylistChanged -> {
                val id = event.data.playlist_id
                playlistTrackPages.invalidate { it.playlistId == id }
                _playlistChanged.tryEmit(event.data)
            }
            is Event.SearchResults -> _searchResults.tryEmit(event.data.results)
            is Event.SessionChanged -> {
                _session.value = event.data.document
                _savedQueues.value = event.data.document.savedQueues
            }
            is Event.QueueChanged -> {
                setQueue(event.data.queue)
                _nowPlaying.value = event.data.queue.current
            }
            is Event.TransportChanged -> {
                val next = event.data.transport
                val prev = clockTransport
                clockTransport = next
                if (!prev.isPositionTick(next)) _transport.value = next
            }
            is Event.PreviewChanged -> _preview.value = event.data.preview
            is Event.NowPlayingChanged -> _nowPlaying.value = event.data.entry
            is Event.SavedQueuesChanged -> _savedQueues.value = event.data.queues
            is Event.StashChanged -> { stashEvents++; _stash.value = event.data.items }
            is Event.AlbumResumesChanged -> { _albumResumes.value = event.data.points; _albumResumeRevision.value++ }
            is Event.UndoChanged -> _undo.value = event.data.state
            is Event.Toast -> _toasts.tryEmit(event.data.toast)
            is Event.PlayerNotice -> _playerNotice.value = event.data.takeIf { it.message != null || it.code != null }
            is Event.JobsChanged -> _jobs.value = event.data.jobs
            is Event.ProblemsChanged -> _problems.value = event.data.problems
            is Event.ConnectionChanged -> _connection.value = event.data.state
            // The core announces every SetNetworkState change (and replays it on attach).
            is Event.NetworkChanged -> _network.value = event.data.network
            is Event.BatterySaverChanged -> _batterySaver.value = event.data.saver
            is Event.DevicesChanged -> _devices.value = event.data.devices
            is Event.HandoffPickerChanged -> _handoff.value = HandoffPicker(event.data.open, event.data.targets)
            is Event.ResumeOfferChanged -> _resumeOffer.value = event.data.offer
            is Event.LyricsChanged -> _lyrics.update { prev ->
                val next = LinkedHashMap<TrackId, Lyrics?>(prev.size + 1)
                for ((id, doc) in prev) if (id != event.data.track_id) next[id] = doc
                next[event.data.track_id] = event.data.lyrics
                // Never the playing track's: other songs' come in too (a song's details show them).
                val playing = _nowPlaying.value?.track?.id
                while (next.size > LYRICS_CACHE_CAP) next.remove(next.keys.first { it != playing })
                next
            }
            // The core refetches the playing track's lyrics after this (a LyricsChanged).
            Event.LyricsCacheCleared -> { _lyrics.value = emptyMap(); _lyricsGeneration.value++ }
            is Event.PinsChanged -> _pins.value = event.data.pins
            is Event.StorageChanged -> _storage.value = event.data.storage
            is Event.FiltersChanged -> _filters.value = event.data.filters
            is Event.SettingChanged -> _settings.update { it + (event.data.setting.key to event.data.setting) }
            is Event.AudioSettingsChanged -> _audio.value = event.data.settings
            is Event.OutputDevicesChanged -> _outputDevices.value = event.data.devices
            is Event.SleepTimerChanged -> _sleepTimer.value = event.data.timer
            is Event.ShortcutsChanged -> Unit // desktop only
            is Event.ActionsChanged -> _actionsChanged.tryEmit(event.data.surface)
            is Event.NspExported, is Event.ConfigExported -> _exports.tryEmit(event)
            is Event.DiagnosticsRequested -> _diagnosticsRequests.tryEmit(event.data)
            is Event.RoomDiagnosticsChanged -> _roomDiagnostics.value = event.data.status
            is Event.ReportUploadChanged -> { reportUploadEvents++; _reportUpload.value = event.data.status }
            // Who owns transport after a handoff, and voice search waiting for playback, follow this
            // (not only snapshots). The core sends it on real changes, never on position reports.
            is Event.MediaSession -> _mediaSession.value = event.data.state
            is Event.Backend -> Unit // consumed by the playback service
            is Event.Error -> _errors.tryEmit(event.data)
            is Event.Log -> Unit
            // CoreHost answers the JS host (a hidden WebView); the core toasts an expired sign-in itself
            // (and sends YtmSignInFailed when setup was waiting for it).
            is Event.YtmJsRequest, is Event.YtmSignInExpired -> Unit
            is Event.YtmSignInFailed -> _ytmSignInFailed.tryEmit(event.data.message)
            // Setup here follows the account itself (AccountChanged).
            is Event.YtmSignedIn -> Unit
            // CoreHost keeps it with the stored login.
            is Event.LanKeyDerived -> Unit
        }
    }

    /**
     * A new window from the core. Rows paged in beyond it stay on screen while they still fit: the
     * list keeps its shape, or only the pointer moved (same total, the rows both hold line up).
     * They are refetched right away, as an edit may have moved them. Otherwise the old rows stay
     * until the refetched pages are published, so the list never shrinks to the core's window
     * under the user's scroll position.
     */
    private fun setQueue(base: QueueView) {
        queueBase = base
        queueFetched = base
        val prev = _queue.value
        val paged = QueueWindows.missing(base, queueWant.first, queueWant.second) != null
        _queue.value = when {
            !paged || prev === base -> base
            QueueWindows.sameShape(prev, base) -> QueueWindows.merge(base, prev)
            else -> QueueWindows.realign(base, prev) ?: prev
        }
        pageQueue()
    }

    /**
     * Have [queue] reach at least [before] rows behind the pointer and [after] ahead of it, paging
     * them in from the core; the queue screen calls this as it scrolls near either loaded end.
     */
    fun extendQueue(before: Int, after: Int) {
        val (b, a) = queueWant
        if (before <= b && after <= a) return
        queueWant = maxOf(b, before) to maxOf(a, after)
        pageQueue()
    }

    /** Back to the core's window alone (the queue screen closed). */
    fun resetQueueWindow() {
        queueWant = QUEUE_WINDOW_SIDE to QUEUE_WINDOW_SIDE
    }

    /** Page in what [queueWant] still lacks, carrying on from the pages already fetched for this window. */
    private fun pageQueue() {
        val base = queueBase
        val (before, after) = queueWant
        queuePaging?.cancel()
        if (QueueWindows.missing(queueFetched, before, after) == null) return
        queuePaging = scope.launch {
            var view = queueFetched
            while (true) {
                val (start, count) = QueueWindows.missing(view, before, after) ?: break
                val page = (query(Commands.queueRange(start, count)) as? QueryResult.Queue)?.data ?: break
                // A newer window from the core cancels this; it may already have replaced the base.
                if (queueBase !== base) return@launch
                val merged = QueueWindows.merge(view, page)
                if (merged === view) break
                view = merged
                queueFetched = view
            }
            _queue.value = view
        }
    }

    /** Stops following the core: the flows keep their last values and nothing here runs any more. */
    fun close() {
        scope.cancel()
    }

    companion object {
        private const val TAG = "CoreClient"
        /** Rows the core's queue window carries on each side of the pointer. */
        const val QUEUE_WINDOW_SIDE = 100
        /** `LibraryChanged` payloads [libraryChanges] keeps: far more than a screen falls behind while shown. */
        const val LIBRARY_LOG = 64
        fun emptyQueue() = QueueView(null, null, emptyList(), 0u, 0u, 0u, null, 0u, 0u, null, false, RepeatMode.Off, false)
        fun emptyTransport() = TransportState(TransportLease(null, 0u, 0.0), PositionStamp(0u, 0.0, 1.0, false), false, 0u, 1.0)
        fun emptyConnection() = ConnectionState(ConnectionTier.Local, false, null, joinKey = false, clockOffsetMs = 0.0, roundTripMs = null, peerCount = 0u, error = null)
        fun emptyUndo() = UndoState(false, null, false, null, emptyList())
        fun emptyMediaSession() = MediaSessionState(null, false, PositionStamp(0u, 0.0, 1.0, false), false, RepeatMode.Off, 1.0, false, emptyList(), true)
        fun defaultAudioSettings() = AudioSettings(ReplayGainMode.Auto, 0.0, false, EqSettings(false, 0.0, emptyList(), null), true, null, false)
        /** Lyrics documents kept in memory (now playing + a short history). */
        const val LYRICS_CACHE_CAP = 12
        /** [position]'s period while playing (~30 Hz). */
        const val POSITION_TICK_MS = 32L
        /** [progress]'s period while playing (~4 Hz). */
        const val PROGRESS_TICK_MS = 250L
        /** A re-stamp that moves the position further than this is a jump (a seek): tickers show it at once. */
        const val POSITION_JUMP_MS = 300L
    }
}

private fun <T, R> StateFlow<T>.mapState(scope: CoroutineScope, transform: (T) -> R): StateFlow<R> {
    val out = MutableStateFlow(transform(value))
    scope.launch { collect { out.value = transform(it) } }
    return out.asStateFlow()
}
