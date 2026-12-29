package app.hocket.core.fake

import app.hocket.core.Commands
import app.hocket.core.Saver
import app.hocket.core.CoreHandle
import app.hocket.core.CoreKind
import app.hocket.core.ActionIds
import app.hocket.core.HocketJson
import app.hocket.core.PlaylistFolders
import app.hocket.core.SettingKeys
import app.hocket.core.SwipeOptions
import app.hocket.core.api.*
import app.hocket.core.toSummary
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.builtins.MapSerializer
import kotlinx.serialization.builtins.serializer
import kotlin.random.Random

/**
 * An in-process Kotlin stand-in for the Rust core.
 *
 * It keeps just enough of the session model to make every screen work against realistic state:
 * a flat queue list with a pointer, the "Next in queue" group, shuffle, repeat and autoplay; transport with position
 * stamps (extrapolated by the client, exactly like the real core); saved queues; a snapshot undo
 * stack; jobs that progress; problems; pins; filters; scoped settings; lyrics; devices, the
 * handoff picker and a dormant resume offer. Every command is applied on a single dispatcher and
 * every change is announced with the same events the real core emits.
 *
 * It never emits [Event.Backend] — playback is simulated by advancing the stamp to the track end.
 * It is not the reducer; it is a plausible imitation for previews, UI tests and running without the
 * native library.
 */
class FakeCore(
    parentScope: CoroutineScope? = null,
    seed: Long = 42L,
    val library: FakeLibrary = FakeLibrary(seed),
    /** Start with a configured server (previews) or on the setup screen. */
    startWithServer: Boolean = true,
    /** Start with something playing. */
    startPlaying: Boolean = true,
    /** Disable timers (track-end advance, job progress, handoff readiness) for deterministic tests. */
    private val timers: Boolean = true,
    private val now: () -> Double = { System.currentTimeMillis().toDouble() },
    private val dispatcher: CoroutineDispatcher = Dispatchers.Default.limitedParallelism(1),
    /**
     * Whether this device holds the transport lease at start. False is a cold start with a restored
     * queue (nobody plays until Play takes the lease), as after Stop.
     */
    leaseHeld: Boolean = true,
    /** Another device holding the lease at start, in place of [leaseHeld]: a listed one, or one that is gone but whose lease has not lapsed. */
    staleLeaseOwner: DeviceId? = null,
) : CoreHandle {
    override val kind: CoreKind = CoreKind.Fake
    private val scope = CoroutineScope((parentScope?.coroutineContext ?: SupervisorJob()) + dispatcher + SupervisorJob())
    private val _events = MutableSharedFlow<Event>(extraBufferCapacity = 1024)
    override val events: SharedFlow<Event> = _events.asSharedFlow()
    private val rng = Random(seed)
    private val serverId = library.serverId
    val deviceId = "fake-device"

    // -- state -------------------------------------------------------------------------------------
    /** The one account (null before setup and after logging out). */
    private var account: AccountInfo? = null
    /** Changes not yet sent to the server, as the core's outbox would count them (tests set it). */
    var unsentChanges: Int = 0
    /** Tests: `SignOutPreview` fails (the client answers null), as a core that can't count would. */
    var signOutPreviewFails: Boolean = false
    private var context: QueueContext? = null
    private var contextTracks: List<TrackId> = emptyList()
    /** The queue: one flat list with a pointer ("Queue model" in docs/design.md). */
    private val list = ArrayList<QueueItem>()
    /** Index of the current entry; `list.size` when nothing is current. */
    private var ptr = 0
    private val current: QueueItem? get() = list.getOrNull(ptr)
    private val history: List<QueueItem> get() = list.subList(0, ptr.coerceAtMost(list.size))
    private val upcoming: List<QueueItem> get() = if (ptr + 1 >= list.size) emptyList() else list.subList(ptr + 1, list.size)
    /** Entries in the "Next in queue" group: the `queued` run right after the current one. */
    private val groupCount: Int get() = if (current == null) 0 else upcoming.takeWhile { it.queued == true }.size
    private var shuffle = false
    private var repeat = RepeatMode.Off
    private var autoplay = true
    private var queueSection = true
    private var revision = 0u
    private var stamp = PositionStamp(0u, now(), 1.0, false)
    /** Each device's own volume and mute; the control drives the device playing (as the core). */
    private val volumes = mutableMapOf<String, Pair<Double, Boolean>>()
    private fun volumeTarget(): String = transportOwner ?: deviceId
    private fun volumeOf(id: String): Pair<Double, Boolean> = volumes[id] ?: ((if (id == deviceId) 1.0 else 0.6) to false)
    private var buffering = false
    private var transportOwner: DeviceId? = staleLeaseOwner ?: if (leaseHeld) deviceId else null
    private var epoch = 1u
    private var playedMs = 0L
    private val savedQueues = ArrayList<SavedQueue>()
    private data class HistoryStep(val entry: UndoEntry, val inverse: () -> Unit, val forward: (() -> Unit)?)
    private val undoStack = ArrayList<HistoryStep>()
    private val redoStack = ArrayList<HistoryStep>()
    private val jobs = ArrayList<Job>()
    private val problems = ArrayList<Problem>()
    private val pins = ArrayList<Pin>()
    private val filters = ArrayList<Filter>()
    private val settings = LinkedHashMap<String, Setting>()
    private val defaults = HashMap<String, String>()
    private var audio = AudioSettings(ReplayGainMode.Auto, 0.0, false, EqSettings(false, 0.0, defaultBands(), null), true, null, false)
    private var transitions = TransitionSettings(TransitionMode.Off, 6.0, MixStyle.Seamless)
    private var sleepTimer: SleepTimer? = null
    private var network: NetworkState? = null
    /** What the platform last reported (`SetNetworkState`); [network] is it unless offline mode is on. */
    private var platformNetwork: NetworkState? = null
    private var powerSave = false
    private var batterySaver = Saver.OFF
    private var started = false
    private var syncProgress: SyncProgress? = null
    private var connection = ConnectionState(ConnectionTier.Lan, true, null, joinKey = false, clockOffsetMs = 0.0, roundTripMs = 12.0, peerCount = 2u, error = null)
    private val devices = ArrayList<DeviceInfo>()
    private var pickerOpen = false
    private var resumeOffer: ResumeOffer? = null
    /** The current player notice (code, detail and the core's English message); null when cleared. */
    private var playerNotice: EventPlayerNoticeInner? = null
    private var selection: ActionTarget = ActionTarget.None
    private val actionOrders = HashMap<String, List<String>>()
    private val lyricsOffsets = HashMap<TrackId, Int>()
    private var externalLyrics = false
    private var autoplaySettings = AutoplaySettings(listOf(AutoplayProvider.SonicSimilarity, AutoplayProvider.SimilarSongs, AutoplayProvider.TopSongs, AutoplayProvider.Random), 5u, 0.6, 50u, null)
    private var savedQueueCap = 10
    /** The song stash (#150): entry id → track id, in order; no sync on one fake device. */
    private val stash = mutableListOf<Pair<String, TrackId>>()
    private val stashRemoved = mutableMapOf<String, Pair<Int, TrackId>>()
    private var warnThreshold: Double? = 4.0 * 1024 * 1024 * 1024
    private val playHistory = ArrayList<PlayHistoryEntry>()
    private var keyCounter = 0
    private var idCounter = 0
    private var advanceJob: kotlinx.coroutines.Job? = null
    /** The AutoMix transition playing out, as [beginTransition] started it. */
    private var mix: MixSim? = null
    /** Set while [handOverTransition] moves to the incoming item, so that move keeps [mix]. */
    private var handingOver = false

    private class MixSim(val fromKey: QueueKey, val toKey: QueueKey, val fromCover: String?, val toCover: String?, val fadeMs: Long, var elapsedMs: Long, var at: Double, var handedOver: Boolean = false)
    private var storage = StorageSummary(
        downloadsBytes = 1.8e9, cacheBytes = 6.4e8, imagesBytes = 1.2e8, lyricsBytes = 4.8e6, warnThresholdBytes = warnThreshold, freeBytes = 2.4e10,
        partialCacheBytes = 9.6e7, cacheBudgetBytes = AUTO_CACHE_BUDGET, cacheBudgetAuto = true,
        servedFromDiskBytes = 3.1e9, fetchedBytes = 5.2e9, dataSavedBytes = 2.7e9,
    )
    private val primed = java.util.concurrent.CopyOnWriteArrayList<String>()

    @Volatile var lastRefresh: RefreshOptions? = null
        private set

    /** The last `MoveQueueItem` received (for tests). */
    @Volatile var lastQueueMove: CommandMoveQueueItemInner? = null
        private set

    /** `album:<id>` / `track:<id>` for every PrimeAlbum / PrimeTrack received, in order (for tests). */
    val primeRequests: List<String> get() = primed.toList()

    /** Files to answer `Query.Artwork` with (id, size); none by default, so the id's gradient stands in. */
    @Volatile var artworkFile: ((String, Int) -> String?)? = null

    init {
        devices += DeviceInfo(deviceId, "This phone", Platform.Android, "0.1.0", true, false, now(), true)
        devices += DeviceInfo("laptop", "Laptop", Platform.Linux, "0.1.0", false, false, now() - 20_000, false)
        devices += DeviceInfo("living-room", "Living room", Platform.MacOs, "0.1.0", false, false, now() - 60_000, false)
        // The registry's keys, scopes and defaults (settings/registry.rs).
        fun def(key: String, value: String, scope: SettingScope) { settings[key] = Setting(key, value, scope, now()) }
        def(SettingKeys.QUEUE_SECTION, "true", SettingScope.AccountSynced)
        def(SettingKeys.QUEUE_SAVED_CAP, "10", SettingScope.AccountSynced)
        def(SettingKeys.TRANSCODING_PROFILES, "{\"default\":{\"format\":null,\"maxBitRate\":null,\"cannotDecode\":[]},\"metered\":{\"format\":\"opus\",\"maxBitRate\":128,\"cannotDecode\":[]}}", SettingScope.DeviceLocal)
        def(SettingKeys.LYRICS_EXTERNAL_ENABLED, "false", SettingScope.AccountSynced)
        def(SettingKeys.LYRICS_EXTERNAL_PROVIDER, "\"lrclib\"", SettingScope.AccountSynced)
        def(SettingKeys.LYRICS_DEFAULT_OFFSET_MS, "0", SettingScope.DeviceLocal)
        def(SettingKeys.LYRICS_PLAYER_LINE, "false", SettingScope.DeviceLocal)
        def(SettingKeys.SHARE_SEPARATOR, "\"newline\"", SettingScope.AccountSynced)
        def(SettingKeys.SHARE_LABELS, "false", SettingScope.AccountSynced)
        def(SettingKeys.RATINGS_LOVE_BRIDGE_ENABLED, "false", SettingScope.AccountSynced)
        def(SettingKeys.RATINGS_LOVE_BRIDGE_THRESHOLD, "4", SettingScope.AccountSynced)
        def(SettingKeys.BATTERY_AUTO_ENGAGE, "true", SettingScope.DeviceLocal)
        def(SettingKeys.MEDIA_EXTERNAL_CONTROL, "false", SettingScope.DeviceLocal)
        def(SettingKeys.BATTERY_LYRICS_FPS, "30", SettingScope.DeviceLocal)
        def(SettingKeys.BATTERY_LEVEL, "\"off\"", SettingScope.DeviceLocal)
        def(SettingKeys.BATTERY_AUTO_LEVEL, "\"medium\"", SettingScope.DeviceLocal)
        def(SettingKeys.BATTERY_CUSTOM, Saver.customValue(Saver.preset(SaverLevel.Medium)), SettingScope.DeviceLocal)
        def(SettingKeys.DISPLAY_ANIMATED_BACKGROUND, "true", SettingScope.DeviceLocal)
        def(SettingKeys.DISPLAY_LYRICS_FPS, "30", SettingScope.DeviceLocal)
        def(SettingKeys.DISPLAY_THEME, "\"system\"", SettingScope.DeviceLocal)
        def(SettingKeys.DISPLAY_IMMERSIVE_ARTWORK, "\"automatic\"", SettingScope.DeviceLocal)
        def(SettingKeys.DISPLAY_PLAYER_RATING, "false", SettingScope.AccountSynced)
        def(SettingKeys.DISPLAY_ALBUM_TRACK_ARTISTS, "false", SettingScope.AccountSynced)
        def(SettingKeys.PLAYBACK_RESUME_ALBUMS, "true", SettingScope.AccountSynced)
        def(SettingKeys.DISPLAY_FLOATING_NAV_BAR, "true", SettingScope.DeviceLocal)
        def(SettingKeys.DISPLAY_ACCENT, "null", SettingScope.DeviceLocal)
        def(SettingKeys.DISPLAY_DYNAMIC_COLOUR, "true", SettingScope.DeviceLocal)
        def(SettingKeys.MENU_OVERRIDES, "{}", SettingScope.AccountSynced)
        def(SettingKeys.ACTIONS_ORDER_SIDEBAR, "[]", SettingScope.AccountSynced)
        def(SettingKeys.NAV_MOBILE_BAR, "[]", SettingScope.AccountSynced)
        def(SettingKeys.HOME_SECTIONS, "[]", SettingScope.AccountSynced)
        def(SettingKeys.LIBRARY_PINS, "[]", SettingScope.AccountSynced)
        def(SettingKeys.SWIPE_PLAYER_UP, "\"queue\"", SettingScope.AccountSynced)
        def(SettingKeys.SWIPE_QUICK_MENUS, "true", SettingScope.AccountSynced)
        def(SettingKeys.ACTIONS_ORDER_MEDIA_SESSION, "[]", SettingScope.AccountSynced)
        def(SettingKeys.SYNC_ENABLED, "true", SettingScope.DeviceLocal)
        def(SettingKeys.DEVELOPER_MODE, "false", SettingScope.DeviceLocal)
        def(SettingKeys.CONNECT_HEADPHONE_HANDOFF, "true", SettingScope.DeviceLocal)
        def(SettingKeys.CONNECT_COORDINATOR_URL, "null", SettingScope.DeviceLocal)
        def(SettingKeys.CONNECT_LAN_DISCOVERY, "true", SettingScope.DeviceLocal)
        def(SettingKeys.CONNECT_ALLOW_INSECURE_COORDINATOR, "false", SettingScope.DeviceLocal)
        def(SettingKeys.STORAGE_WARN_THRESHOLD_BYTES, "4294967296.0", SettingScope.DeviceLocal)
        // null: an automatic budget; any number (2 GiB included) is the user's.
        def(SettingKeys.STORAGE_CACHE_MAX_BYTES, "null", SettingScope.DeviceLocal)
        def(SettingKeys.STORAGE_PREFETCH_ON_MOBILE_DATA, "false", SettingScope.DeviceLocal)
        def(SettingKeys.DOWNLOADS_TRANSCODE, "false", SettingScope.DeviceLocal)
        def(SettingKeys.DOWNLOADS_WIFI_ONLY, "true", SettingScope.DeviceLocal)
        def(SettingKeys.SCROBBLE_ENABLED, "true", SettingScope.AccountSynced)
        def(SettingKeys.SCROBBLE_NOW_PLAYING, "true", SettingScope.AccountSynced)
        def(SettingKeys.LIBRARY_SYNC_INTERVAL_MINUTES, "60", SettingScope.DeviceLocal)
        def(SettingKeys.LIBRARY_FULL_RECONCILE_DAYS, "7", SettingScope.DeviceLocal)
        def(SettingKeys.SEARCH_INCLUDE_SERVER, "true", SettingScope.AccountSynced)
        def(SettingKeys.LIBRARY_PLAYLIST_FOLDERS, "false", SettingScope.AccountSynced)
        def(SettingKeys.NETWORK_OFFLINE_MODE, "false", SettingScope.DeviceLocal)
        def(SettingKeys.NETWORK_DATA_SAVER, "true", SettingScope.DeviceLocal)
        SwipeOptions.DEFAULTS.forEach { (key, id) -> def(key, "\"$id\"", SettingScope.AccountSynced) }
        settings.forEach { (k, v) -> defaults[k] = v.value }
        filters += Filter("f-loved", "Loved, not played lately", FilterNode.All(listOf(
            FilterNode.Rule(FilterRule(FilterField.Loved, FilterOp.IsTrue, FilterValue.Bool(true))),
            FilterNode.Rule(FilterRule(FilterField.LastPlayed, FilterOp.NotInTheLast, FilterValue.Days(30u))),
        )), SortOrder.Random, false, 100u)
        filters += Filter("f-offline", "Downloaded flac", FilterNode.All(listOf(
            FilterNode.Rule(FilterRule(FilterField.Downloaded, FilterOp.IsTrue, FilterValue.Bool(true))),
            FilterNode.Rule(FilterRule(FilterField.FileType, FilterOp.Is, FilterValue.Text("flac"))),
        )), SortOrder.Title, false, null)
        // The core's built-in (see filters::default_filters).
        filters += Filter(BUILTIN_AVAILABLE_OFFLINE, "Available offline", FilterNode.All(listOf(
            FilterNode.Rule(FilterRule(FilterField.AvailableOffline, FilterOp.IsTrue, FilterValue.Bool(true))),
        )), SortOrder.Artist, false, null)
        pins += Pin(PinTarget.Playlist(PinTargetPlaylistInner("pl0")), "Late night", library.playlist("pl0")?.coverArt, 18u, 18u, 4.1e8, now() - 5 * 86_400_000.0, false, 0u, PinState.Done, null)
        pins += Pin(PinTarget.Album(PinTargetAlbumInner("al3")), library.album("al3")?.name ?: "Album", "al3", 9u, 6u, 2.2e8, now() - 3_600_000.0, false, 0u, PinState.Downloading, null)
        problems += Problem("p1", "job-sync-old", "Couldn't fetch artwork for 3 albums", "HTTP 502 from the server while fetching cover art.", now() - 900_000.0, true)
        jobs += Job("job-sync-old", JobKind.ArtworkPrefetch, "Artwork prefetch", JobState.Failed, 412u, 415u, 3u, now() - 1_200_000.0, now() - 1_150_000.0, false)
        library.tracks.filter { it.playCount > 0u }.take(40).forEachIndexed { i, t ->
            playHistory += PlayHistoryEntry(t.toSummary(), now() - i * 3_600_000.0 * 5, t.durationMs, true, if (i % 3 == 0) "laptop" else deviceId)
        }
        if (startWithServer) {
            // Last synced an hour ago.
            account = fakeAccount("https://music.example.net", "ada", "music.example.net", capabilities(), lastSync = now() - 3_600_000.0,
                lastSyncTracks = library.tracks.size.toUInt())
            if (startPlaying) {
                val album = library.albums[5]
                setContext(QueueContext(serverId, ContextKind.Album(ContextKindAlbumInner(album.id)), album.name, SortOrder.Default), library.albumTracks(album.id).map { it.id }, 2, false)
                // Some history, a "Next in queue" entry, an added entry later on and an autoplay tail so
                // the queue timeline has every kind of row.
                list.add(ptr + 1, QueueItem(newKey(), ref(library.tracks[300].id), QueueSource.Inserted, false, added = true, queued = true))
                list += QueueItem(newKey(), ref(library.tracks[301].id), QueueSource.Inserted, false, added = true, queued = false)
                renumber()
                stamp = PositionStamp(42_000u, now(), 1.0, true)
                scheduleAdvance()
                savedQueues += savedQueueFor(library.playlists[1], pinned = true)
                savedQueues += savedQueueFor(library.playlists[3], pinned = false)
                resumeOffer = ResumeOffer("Laptop", library.tracks[77].toSummary(), 93_000u, now() - 1_800_000.0)
            }
        }
    }

    // -- CoreHandle --------------------------------------------------------------------------------
    override fun dispatch(command: Command) {
        scope.launch { handle(command) }
    }

    override suspend fun query(query: Query): QueryResult = withContext(dispatcher) {
        if (query is Query.RoomDiagnostics) QueryResult.Text(roomDiagnostics()) else answer(query)
    }

    /**
     * As the native core's `Query::RoomDiagnostics`, played out over about two seconds (at once
     * without timers): the coordinator (when connected to one) sends its version and log, the
     * laptop its bundle, and the living room declines, with `RoomDiagnosticsChanged` along the way.
     */
    private var roomDiagnosticsAsked = 0

    private suspend fun roomDiagnostics(): String {
        val requestId = "room-diag-${++roomDiagnosticsAsked}"
        val unavailable = when {
            settings[SettingKeys.DEVELOPER_MODE]?.value != "true" -> RoomDiagnosticsUnavailable.DeveloperModeOff
            !connection.connected -> RoomDiagnosticsUnavailable.NotConnected
            else -> null
        }
        if (unavailable != null) {
            emit(Event.RoomDiagnosticsChanged(EventRoomDiagnosticsChangedInner(RoomDiagnosticsStatus(requestId = requestId, done = true, elapsedMs = 0.0, unavailable = unavailable, roomAnswered = false, coordinator = null, coordinatorLog = false, devices = emptyList()))))
            return "Other devices: not collected (${if (unavailable == RoomDiagnosticsUnavailable.DeveloperModeOff) "developer mode is off on this device" else "Connect is not running"}).\n"
        }
        val others = devices.filter { !it.isSelf }
        val viaCoordinator = connection.tier == ConnectionTier.Coordinator
        val started = now()
        fun source(id: String, name: String, state: DiagnosticsSourceState, received: Int, parts: Int, reason: String? = null) =
            DiagnosticsSourceStatus(id, name, state, received.toUInt(), parts.toUInt(), (received * 131_072).toUInt(), reason)
        fun status(step: Int) = RoomDiagnosticsStatus(
            requestId = requestId, done = step >= 4, elapsedMs = now() - started, unavailable = null, roomAnswered = step >= 1,
            coordinator = if (viaCoordinator && step >= 1) source("coordinator", "Coordinator", if (step >= 2) DiagnosticsSourceState.Received else DiagnosticsSourceState.Receiving, if (step >= 2) 2 else 1, 2) else null,
            coordinatorLog = viaCoordinator && step >= 2,
            reportUpload = viaCoordinator && step >= 2,
            devices = if (step < 1) emptyList() else others.mapIndexed { i, d ->
                when {
                    i % 2 == 1 -> if (step >= 2) source(d.id, d.name, DiagnosticsSourceState.Declined, 0, 1, "developer mode is off on this device") else source(d.id, d.name, DiagnosticsSourceState.Waiting, 0, 0)
                    step >= 3 -> source(d.id, d.name, DiagnosticsSourceState.Received, 3, 3)
                    step >= 2 -> source(d.id, d.name, DiagnosticsSourceState.Receiving, 1, 3)
                    else -> source(d.id, d.name, DiagnosticsSourceState.Waiting, 0, 0)
                }
            },
        )
        for (step in 0..4) {
            if (step > 0 && timers) delay(500)
            emit(Event.RoomDiagnosticsChanged(EventRoomDiagnosticsChangedInner(status(step))))
        }
        val sections = others.mapIndexed { i, d ->
            "Device: ${d.name} (${d.id})\n" + if (i % 2 == 1) "(declined: developer mode is off on this device)\n" else "(the fake core's stand-in for ${d.name}'s bundle)\n"
        }
        val coordinator = if (viaCoordinator) "Coordinator\nhocket-coordinator (fake)\nProcess log (last 60 minutes)\n" else ""
        return "Other devices in the Connect room (${(others.size + 1) / 2} of ${others.size} sent a bundle)\n\n" + coordinator + sections.joinToString("\n")
    }

    // -- report upload -----------------------------------------------------------------------------
    private var reportUpload: ReportUploadStatus? = null
    private var reportUploadJob: kotlinx.coroutines.Job? = null

    private fun setReportUpload(status: ReportUploadStatus?) {
        reportUpload = status
        emit(Event.ReportUploadChanged(EventReportUploadChangedInner(status)))
    }

    /**
     * As the native core's report upload, without a network: the note, bundle and attachments are
     * "sent" over about three seconds (at once without timers) and saved as [FAKE_REPORT_ID].
     * Ignored while one is uploading, like the core.
     */
    private fun startReportUpload(c: CommandStartReportUploadInner) {
        if (reportUpload?.state == ReportUploadState.Uploading) return
        val total = c.bundle.length.toDouble() + c.note.length + c.attachments.size * 400_000.0
        runReportUpload(total, 0.0, now())
    }

    private fun runReportUpload(total: Double, from: Double, startedAt: Double) {
        reportUploadJob?.cancel()
        reportUploadJob = scope.launch {
            val steps = 10
            for (i in 0..steps) {
                val sent = from + (total - from) * i / steps
                setReportUpload(ReportUploadStatus(ReportUploadState.Uploading, sent, total, if (i > 0) FAKE_REPORT_ID else null, null, null, startedAt))
                if (timers) delay(300)
            }
            setReportUpload(ReportUploadStatus(ReportUploadState.Done, total, total, FAKE_REPORT_ID, null, null, startedAt))
        }
    }

    override fun close() {
        scope.cancel()
    }

    /**
     * Serves [trackId]'s lyrics from an OpenSubsonic `getLyricsBySongId` answer (e.g. Navidrome's
     * `enhanced=true` document), adapted the way the real core adapts a server answer
     * ([EnhancedLyrics]); announces them with `LyricsChanged`. Returns what is now served.
     */
    fun serveServerLyrics(trackId: TrackId, openSubsonicJson: String): Lyrics? {
        val lyrics = EnhancedLyrics.adaptList(trackId, EnhancedLyrics.parseOpenSubsonic(openSubsonicJson))
        scope.launch {
            library.lyricsByTrack[trackId] = lyrics
            emit(Event.LyricsChanged(EventLyricsChangedInner(trackId, lyricsFor(trackId))))
        }
        return lyrics
    }

    /** Test helper: replace the jobs, sync progress and/or the account, announced as the core would. */
    fun stageSync(jobs: List<Job>? = null, progress: SyncProgress? = null, account: AccountInfo? = null) {
        scope.launch {
            jobs?.let { this@FakeCore.jobs.clear(); this@FakeCore.jobs += it; emitJobs() }
            progress?.let { syncProgress = it; emit(Event.SyncProgress(EventSyncProgressInner(it))) }
            account?.let { this@FakeCore.account = it; emitAccount() }
        }
    }

    /** Test helper: replace the problems list, announced as the core would. */
    fun stageProblems(list: List<Problem>) {
        scope.launch { problems.clear(); problems += list; emitProblems() }
    }

    /** Test helper: apply a command and wait for it. */
    suspend fun dispatchAndWait(command: Command) = withContext(dispatcher) { handle(command) }

    private fun emit(event: Event) {
        _events.tryEmit(event)
    }

    // -- snapshot ----------------------------------------------------------------------------------
    private fun snapshot() = Snapshot(
        account = account, session = sessionDocument(), queue = queueView(), transport = transport(), connection = connection,
        devices = devices.toList(), jobs = jobs.toList(), problems = problems.toList(), undo = undoState(), settings = settings.values.toList(),
        audio = audio, mediaSession = mediaSessionState(), resumeOffer = resumeOffer, sleepTimer = sleepTimer, network = network,
        batterySaver = batterySaver, syncProgress = syncProgress,
    )

    private fun sessionDocument() = SessionDocument(1u, "fake-session", "$serverId:ada", revision, now(), context, history.toList(), current,
        upcoming.toList(), shuffle, repeat, autoplay, transport(), shownSaved(), null, null)

    private fun transport(): TransportState {
        val target = volumeTarget()
        val (level, muted) = volumeOf(target)
        return TransportState(TransportLease(transportOwner, epoch, now() + 20_000), stamp, buffering, playedMs.toUInt(), level, muted, target, transition = mixTransition())
    }

    /** Before playing or pausing: the transition's clock up to now, from where it goes on (or holds). */
    private fun syncMix() {
        val m = mix ?: return
        m.elapsedMs = mixElapsed(m); m.at = now()
    }

    private fun mixElapsed(m: MixSim): Long =
        (if (stamp.isPlaying) m.elapsedMs + (now() - m.at).toLong().coerceAtLeast(0) else m.elapsedMs).coerceAtMost(m.fadeMs)

    /** As the core's `active_transition_api`: gone once the outgoing tail has faded out after handover. */
    private fun mixTransition(): ActiveTransition? {
        val m = mix ?: return null
        val elapsed = mixElapsed(m)
        if (m.handedOver && elapsed >= m.fadeMs) return null
        return ActiveTransition(m.fromKey, m.toKey, m.fromCover, m.toCover, 0u, m.fadeMs.toUInt(), elapsed.toUInt(), now(), stamp.isPlaying)
    }

    /**
     * Test helper: starts an AutoMix transition into the next item, the way the core reports one
     * once the backend starts mixing: the fade runs over [fadeMs] of output, and the next item
     * becomes the one playing at [handOverTransition]. The fake plays no audio, so it never starts
     * one on its own. Does nothing when nothing follows the current item.
     */
    fun beginTransition(fadeMs: Long = 8_000) {
        scope.launch {
            val from = current ?: return@launch
            val to = list.getOrNull(ptr + 1) ?: return@launch
            mix = MixSim(from.key, to.key, library.track(from.trackId)?.coverArt, library.track(to.trackId)?.coverArt, fadeMs, 0, now())
            emitTransport()
        }
    }

    /** Test helper: the handover of a transition [beginTransition] started; the incoming item takes over. */
    fun handOverTransition() {
        scope.launch {
            val m = mix ?: return@launch
            m.elapsedMs = mixElapsed(m); m.at = now(); m.handedOver = true
            handingOver = true
            try { advance(natural = true) } finally { handingOver = false }
            emitQueue(); emitTransport()
        }
    }

    /** Test helper: ends a transition once its outgoing tail has faded out. */
    fun endTransition() {
        scope.launch {
            if (mix == null) return@launch
            mix = null
            emitTransport()
        }
    }

    private fun entry(item: QueueItem, inGroup: Boolean = false): QueueEntry? =
        library.track(item.trackId)?.let { QueueEntry(item, it.toSummary(), inGroup, item.source is QueueSource.Autoplay) }

    /** As the core's `derive_range`: rows `start until start + count` with exact totals. */
    private fun queueView(start: Int = ptr - QUEUE_VIEW_SIDE, count: Int = 2 * QUEUE_VIEW_SIDE + 1): QueueView {
        val from = start.coerceIn(0, list.size)
        val to = (from + count.coerceAtLeast(0)).coerceAtMost(list.size)
        val hasCurrent = current != null
        val group = groupCount
        val entries = (from until to).mapNotNull { i -> entry(list[i], hasCurrent && i > ptr && i <= ptr + group) }
        val wrapNext = list.firstOrNull()?.takeIf { repeat == RepeatMode.All && upcoming.isEmpty() && hasCurrent }?.let { entry(it) }
        val back = list.getOrNull(ptr - 1)?.let { entry(it) } ?: list.lastOrNull()?.takeIf { repeat == RepeatMode.All && ptr == 0 && list.size > 1 }?.let { entry(it) }
        return QueueView(context?.label, currentSaved()?.id, entries, from.toUInt(), list.size.toUInt(), ptr.coerceAtMost(list.size).toUInt(), ptr.takeIf { hasCurrent }?.toUInt(),
            group.toUInt(), upcoming.size.toUInt(), current?.let { entry(it) }, shuffle, repeat, autoplay, wrapNext, back)
    }

    /** Like the core's autoplay: with little left to play, similar songs are appended to the list. */
    private fun topUpAutoplay() {
        if (!autoplay || repeat != RepeatMode.Off || current == null || upcoming.size >= 3) return
        val seed = currentTrack() ?: library.tracks[0]
        for (i in 0 until 3 - upcoming.size) {
            val t = library.tracks[(seed.id.drop(1).toInt() * 31 + (list.size + i) * 97) % library.tracks.size]
            list += QueueItem(newKey(), ref(t.id), QueueSource.Autoplay(QueueSourceAutoplayInner(AutoplayProvider.SonicSimilarity, "Similar to ${seed.title}", 0.93 - i * 0.07)), false, ordinal = list.size.toUInt())
        }
    }

    /** With shuffle off the unshuffled order is the list order. */
    private fun renumber() {
        if (shuffle) return
        for (i in list.indices) if (list[i].ordinal != i.toUInt()) list[i] = list[i].copy(ordinal = i.toUInt())
    }

    private fun undoState() = UndoState(undoStack.isNotEmpty(), undoStack.lastOrNull()?.entry?.label, redoStack.isNotEmpty(), redoStack.lastOrNull()?.entry?.label, undoStack.asReversed().map { it.entry })

    private fun mediaSessionState(): MediaSessionState {
        val t = current?.let { library.track(it.trackId) }
        return MediaSessionState(
            metadata = t?.let { MediaSessionMetadata(it.title, it.artist, it.album, it.durationMs, null, it.id, it.serverId, it.loved, it.rating, stash.any { s -> s.second == it.id }) },
            isPlaying = stamp.isPlaying, position = stamp, shuffle = shuffle, repeat = repeat, volume = volumeOf(volumeTarget()).first, muted = volumeOf(volumeTarget()).second,
            actions = orderedMediaActions(), ownsTransport = transportOwner == deviceId,
        )
    }

    private fun orderedMediaActions(): List<MediaSessionAction> {
        val base = listOf(MediaSessionAction.Play, MediaSessionAction.Pause, MediaSessionAction.Next, MediaSessionAction.Previous, MediaSessionAction.Seek, MediaSessionAction.Stop)
        val custom = (actionOrders["mediaSession"]?.takeIf { it.isNotEmpty() } ?: ActionIds.MEDIA_SESSION).mapNotNull {
            when (it) { ActionIds.LOVE -> MediaSessionAction.Love; ActionIds.SHUFFLE -> MediaSessionAction.Shuffle; ActionIds.REPEAT -> MediaSessionAction.Repeat; ActionIds.RATE -> MediaSessionAction.Rate; ActionIds.STASH -> MediaSessionAction.Stash; else -> null }
        }
        return base + custom
    }

    /** As the reducer after every op: history to [HISTORY_CAP], then the list to [MAX_QUEUE_LEN] (oldest history first, then the far end). */
    private fun capQueue() {
        val trimmed = (ptr - HISTORY_CAP).coerceAtLeast(0)
        val excess = trimmed + minOf(list.size - trimmed - MAX_QUEUE_LEN, ptr - trimmed).coerceAtLeast(0)
        if (excess > 0) { list.subList(0, excess).clear(); ptr -= excess }
        while (list.size > MAX_QUEUE_LEN) list.removeAt(list.size - 1)
    }

    private fun emitQueue() {
        capQueue()
        topUpAutoplay()
        renumber()
        revision++
        emit(Event.QueueChanged(EventQueueChangedInner(queueView())))
        emit(Event.NowPlayingChanged(EventNowPlayingChangedInner(current?.let(::entry))))
        emit(Event.SessionChanged(EventSessionChangedInner(sessionDocument())))
        emitMedia()
        // A queue change can move, start or end the playing album's place.
        emitAlbumResumes()
    }

    private fun emitTransport() {
        emit(Event.TransportChanged(EventTransportChangedInner(transport())))
        emitMedia()
        // Paused, the playing album's place is where it would resume.
        if (!stamp.isPlaying) emitAlbumResumes()
    }

    private fun emitMedia() = emit(Event.MediaSession(EventMediaSessionInner(mediaSessionState())))
    private fun emitUndo() = emit(Event.UndoChanged(EventUndoChangedInner(undoState())))
    private fun emitJobs() = emit(Event.JobsChanged(EventJobsChangedInner(jobs.toList())))
    private fun emitProblems() = emit(Event.ProblemsChanged(EventProblemsChangedInner(problems.toList())))
    private fun emitSaved() {
        emit(Event.SavedQueuesChanged(EventSavedQueuesChangedInner(shownSaved())))
        emitAlbumResumes()
    }
    private fun emitAlbumResumes() = emit(Event.AlbumResumesChanged(EventAlbumResumesChangedInner(albumResumePoints())))

    /**
     * Where an album was left, read from its queue as the core's `album_resume::point` does: none when
     * it isn't an album, autoplay took over, or the album's last track to come is (nearly) over.
     */
    private fun resumePoint(ctx: QueueContext?, history: List<QueueItem>, cur: QueueItem?, upcoming: List<QueueItem>, trackCount: Int, positionMs: Long, updatedAt: Double): AlbumResumePoint? {
        val albumId = (ctx?.kind as? ContextKind.Album)?.data?.id ?: return null
        if (cur == null || cur.source is QueueSource.Autoplay) return null
        val src = cur.source
        val index = if (src is QueueSource.Context) src.data.index.toInt()
        else history.asReversed().firstNotNullOfOrNull { (it.source as? QueueSource.Context)?.data?.index?.toInt() } ?: 0
        val duration = library.track(cur.track.id)?.durationMs?.toLong() ?: 0L
        val more = upcoming.any { it.source is QueueSource.Context }
        val kept = history.isNotEmpty() || upcoming.isNotEmpty()
        val last = !more && (kept || index + 1 >= trackCount)
        if (src is QueueSource.Context) {
            if (last && duration > 0 && positionMs + 5_000 >= duration) return null
        } else if (last && history.any { it.source is QueueSource.Context }) {
            // Songs added after the album's last track: the album itself is done.
            return null
        }
        return AlbumResumePoint(ctx.source, albumId, cur.track.id, index.toUInt(), positionMs.toUInt(), duration.toUInt(), updatedAt)
    }
    private fun savedPoint(q: SavedQueue) = resumePoint(q.context, q.history, q.current, q.upcoming, q.trackCount.toInt(), q.positionMs.toLong(), q.lastInteractedAt)
    private fun livePoint() = resumePoint(context, history, current, upcoming, contextTracks.size, positionNow(), now())
    private fun playingAlbum(): String? = (context?.kind as? ContextKind.Album)?.data?.id
    private fun resumesEnabled() = settings[SettingKeys.PLAYBACK_RESUME_ALBUMS]?.value?.trim() != "false"
    /** The shown saved queue an album resumes from: its most recently left one with something to resume. */
    private fun resumeQueue(albumId: String): SavedQueue? =
        shownSaved().filter { (it.context.kind as? ContextKind.Album)?.data?.id == albumId && savedPoint(it) != null }.maxByOrNull { it.lastInteractedAt }
    private fun albumResumePoint(albumId: String): AlbumResumePoint? = when {
        !resumesEnabled() -> null
        playingAlbum() == albumId -> livePoint()
        else -> resumeQueue(albumId)?.let(::savedPoint)
    }
    /** Every album the shown saved queues (and the playing album) can resume, most recently left first. */
    private fun albumResumePoints(): List<AlbumResumePoint> {
        if (!resumesEnabled()) return emptyList()
        val out = LinkedHashMap<String, AlbumResumePoint>()
        for (q in shownSaved()) {
            val p = savedPoint(q) ?: continue
            if ((out[p.albumId]?.updatedAt ?: Double.NEGATIVE_INFINITY) < p.updatedAt) out[p.albumId] = p
        }
        // The playing album is read from the playing queue, even when it has nothing left to resume.
        playingAlbum()?.let { out.remove(it) }
        livePoint()?.let { out[it.albumId] = it }
        return out.values.sortedByDescending { it.updatedAt }
    }

    /** Tests: a saved queue of [albumId] left on its track [index], [positionMs] in, at [at]. */
    fun saveAlbumQueue(albumId: String, index: Int, positionMs: UInt, at: Double = now()) {
        val tracks = library.albumTracks(albumId).map { it.id }
        val items = tracks.mapIndexed { i, id -> QueueItem(newKey(), ref(id), QueueSource.Context(QueueSourceContextInner(i.toUInt())), false, ordinal = i.toUInt()) }
        val ctx = Commands.albumContext(serverId, albumId, library.album(albumId)?.name ?: "").copy(tracks = emptyList())
        savedQueues.removeAll { it.context.kind == ctx.kind }
        savedQueues.add(0, SavedQueue(newId("sq"), ctx, ctx.label, items.take(index), items[index], items.drop(index + 1), false, RepeatMode.Off,
            positionMs, false, at, at, at, tracks.size.toUInt(), library.album(albumId)?.coverArt))
        emitSaved()
    }
    /** As the core: pinned queues and the [savedQueueCap] most recent unpinned ones (the document keeps up to [SAVED_KEPT]). */
    private fun shownSaved(): List<SavedQueue> {
        val recent = savedQueues.filter { !it.pinned }.sortedByDescending { it.lastInteractedAt }.take(savedQueueCap.coerceAtLeast(0)).toSet()
        return savedQueues.filter { it.pinned || it in recent }
    }
    /**
     * Like the core (`Pin::settle_state`): where each pin stands, with the downloads' hold. The fake's
     * jobs fetch every track not done, failed or paused.
     */
    private fun shownPins(): List<Pin> {
        val hold = holdFor(JobKind.Download)
        return pins.map { p ->
            val paused = p.pausedCount?.toInt() ?: 0
            val coming = p.comingCount?.toInt() ?: (p.trackCount.toInt() - p.downloadedCount.toInt() - p.failedCount.toInt() - paused)
            when {
                p.trackCount == 0u -> p.copy(state = PinState.Done, waiting = null)
                coming > 0 && hold != null -> p.copy(state = PinState.Waiting, waiting = hold)
                coming > 0 -> p.copy(state = PinState.Downloading, waiting = null)
                paused > 0 -> p.copy(state = PinState.Paused, waiting = null)
                else -> p.copy(state = if (p.failedCount > 0u) PinState.Failed else PinState.Done, waiting = null)
            }
        }
    }

    private fun emitPins() {
        emit(Event.PinsChanged(EventPinsChangedInner(shownPins())))
        storage = storage.copy(downloadsBytes = pins.sumOf { it.bytes }, warnThresholdBytes = warnThreshold)
        emit(Event.StorageChanged(EventStorageChangedInner(storage)))
    }
    private fun emitDevices() = emit(Event.DevicesChanged(EventDevicesChangedInner(devices.toList())))
    private fun emitLibrary(ids: List<String>, table: String = "tracks") = emit(Event.LibraryChanged(EventLibraryChangedInner(serverId, listOf(table), ids)))
    private fun stashItems(): List<StashItem> = stash.mapNotNull { (id, t) -> library.track(t)?.let { StashItem(id, 0.0, it) } }
    private fun emitStash() = emit(Event.StashChanged(EventStashChangedInner(stashItems())))
    private fun stashAdd(trackIds: List<TrackId>) {
        val fresh = trackIds.distinct().filter { t -> stash.none { it.second == t } && library.track(t) != null }
        fresh.forEach { stash.add(newId("stash") to it) }
        if (fresh.isNotEmpty()) {
            emitStash()
            emitMedia()
        }
        toast(when (fresh.size) { 0 -> "Already in the stash"; 1 -> "Stashed 1 song"; else -> "Stashed ${fresh.size} songs" })
    }

    private fun toast(message: String, actionLabel: String? = null, action: Command? = null, duration: Int = 5000) =
        emit(Event.Toast(EventToastInner(Toast(newId("toast"), message, actionLabel, action?.let { HocketJson.encodeCommand(it) }, duration.toUInt()))))

    // -- helpers -----------------------------------------------------------------------------------
    private fun newKey() = "k${keyCounter++}"
    private fun newId(prefix: String) = "$prefix-${idCounter++}"
    private fun currentTrack(): Track? = current?.let { library.track(it.trackId) }
    private fun positionNow(): Long {
        val base = stamp.positionMs.toLong()
        if (!stamp.isPlaying) return base
        return base + ((now() - stamp.takenAt) * stamp.rate).toLong().coerceAtLeast(0)
    }

    private fun capabilities(meetsFloor: Boolean = true) = ServerCapabilities(if (meetsFloor) "0.63.1" else "0.58.0", true,
        listOf("transcodeOffset", "formPost", "songLyrics", "sonicSimilarity"), true, true, true, true, false, true, true, meetsFloor)

    private fun pushUndo(label: String, forward: (() -> Unit)? = null, inverse: () -> Unit) {
        undoStack += HistoryStep(UndoEntry(newId("undo"), label, deviceId, now(), null), inverse, forward)
        if (undoStack.size > 50) undoStack.removeAt(0)
        redoStack.clear()
        emitUndo()
    }

    /** Playing something new replaces the whole list (group and history included). */
    /** [startIndex] null: no song chosen, so a shuffle starts anywhere (as the core does). */
    private fun setContext(ctx: QueueContext, tracks: List<TrackId>, startIndex: Int?, shuffled: Boolean) {
        context = ctx.copy(tracks = tracks.map(::ref))
        contextTracks = tracks
        list.clear()
        tracks.forEachIndexed { i, id -> list += QueueItem(newKey(), ref(id), QueueSource.Context(QueueSourceContextInner(i.toUInt())), false, ordinal = i.toUInt()) }
        val start = (startIndex ?: 0).coerceIn(0, (tracks.size - 1).coerceAtLeast(0))
        shuffle = shuffled
        ptr = if (shuffled && list.isNotEmpty()) {
            if (startIndex == null) {
                list.shuffle(rng)
            } else {
                val first = list.removeAt(start)
                list.shuffle(rng)
                list.add(0, first)
            }
            0
        } else start
        playedMs = 0
    }

    /** [keepMix]: pausing or resuming, which holds a transition's clock (see [syncMix]) rather than cutting it. */
    private fun startPlayback(positionMs: Long = 0, play: Boolean = true, keepMix: Boolean = false) {
        // Anything else but the handover itself (a seek, a skip) cuts the transition.
        if (!handingOver && !keepMix) mix = null
        stamp = PositionStamp(positionMs.toUInt(), now(), 1.0, play)
        buffering = false
        scheduleAdvance()
    }

    private fun scheduleAdvance() {
        advanceJob?.cancel()
        if (!timers || !stamp.isPlaying) return
        val t = currentTrack() ?: return
        val remaining = (t.durationMs.toLong() - positionNow()).coerceAtLeast(50)
        advanceJob = scope.launch {
            delay(remaining)
            recordPlay()
            if (repeat == RepeatMode.One) startPlayback(0) else advance(natural = true)
            emitQueue(); emitTransport()
        }
    }

    private fun recordPlay() {
        val t = currentTrack() ?: return
        library.updateTrack(t.id) { it.copy(playCount = it.playCount + 1u, lastPlayed = now()) }
        playHistory.add(0, PlayHistoryEntry(t.toSummary(), now(), t.durationMs, true, deviceId))
    }

    /** Next: the pointer moves one along; at the end Repeat All wraps and autoplay extends the list. */
    private fun advance(natural: Boolean) {
        val wasPlaying = stamp.isPlaying || natural
        if (current != null && ptr + 1 >= list.size) topUpAutoplay()
        val moved = when {
            ptr + 1 < list.size -> { ptr++; true }
            repeat == RepeatMode.All && list.isNotEmpty() -> { ptr = 0; true }
            else -> false
        }
        playedMs = 0
        if (!moved) { stamp = PositionStamp(0u, now(), 1.0, false); advanceJob?.cancel() } else startPlayback(0, wasPlaying)
    }

    private fun previous(restartFromPosition: Boolean = true) {
        // The core's rule (handlers::session::previous with session::previous_should_restart): from
        // 3 s into a track some device plays (here or another), or with nothing before it, Previous
        // restarts the track. PreviousTrack ([restartFromPosition] false) only for nothing before it.
        if (restartFromPosition && transportOwner != null && positionNow() >= 3_000) { startPlayback(0, stamp.isPlaying); return }
        when {
            ptr > 0 -> ptr = (ptr - 1).coerceAtMost(list.size - 1)
            repeat == RepeatMode.All && list.size > 1 -> ptr = list.size - 1
        }
        startPlayback(0, stamp.isPlaying)
    }

    private enum class Placement { Next, Group, Later }

    /** [keys] ahead of the pointer taken out to move, the others (history, the current one) copied; then new entries for [trackIds]. */
    private fun takeForQueueing(trackIds: List<TrackId>, keys: List<QueueKey>): List<QueueItem> {
        val items = ArrayList<QueueItem>()
        for (k in keys) {
            val i = list.indexOfFirst { it.key == k }
            if (i < 0) continue
            if (current != null && i > ptr) items += list.removeAt(i) else items += QueueItem(newKey(), ref(list[i].trackId), QueueSource.Inserted, false, added = true)
        }
        trackIds.forEach { items += QueueItem(newKey(), ref(it), QueueSource.Inserted, false, added = true) }
        return items
    }

    /**
     * Play next / add to queue / play later: [keys] still ahead of the pointer move, the others
     * (history, the current one) are copied; [trackIds] are new entries.
     */
    private fun place(trackIds: List<TrackId>, keys: List<QueueKey>, placement: Placement) {
        val items = takeForQueueing(trackIds, keys)
        // Off, no new group is started: Play next inserts after the current song unqueued, but a
        // group already there (a Connect peer's, or from before) stays attached and Play next joins it.
        val hasGroup = groupCount > 0
        val queued = when (placement) { Placement.Next -> queueSection || hasGroup; Placement.Group -> true; Placement.Later -> false }
        val placed = items.mapIndexed { n, it -> it.copy(added = true, queued = queued, ordinal = (list.size + n).toUInt()) }
        val wasEmpty = current == null
        val at = when {
            wasEmpty -> list.size
            placement == Placement.Next -> ptr + 1
            placement == Placement.Group -> ptr + 1 + groupCount
            else -> list.size
        }
        list.addAll(at, placed)
        if (wasEmpty) ptr = at
    }

    private fun savedQueueFor(p: Playlist, pinned: Boolean): SavedQueue {
        val ctx = QueueContext(serverId, ContextKind.Playlist(ContextKindPlaylistInner(p.id)), p.name, SortOrder.Default)
        return SavedQueue(newId("sq"), ctx, p.name, emptyList(), null, emptyList(), false, RepeatMode.Off, 12_000u, pinned, now() - 86_400_000.0, now() - 3_600_000.0, now(), p.songCount, p.coverArt)
    }

    /** The saved queue holding the playing context (the core's `QueueView.savedQueueId`); a pinned one first. */
    private fun currentSaved(): SavedQueue? {
        val kind = context?.kind ?: return null
        return savedQueues.firstOrNull { it.context.kind == kind && it.pinned } ?: savedQueues.firstOrNull { it.context.kind == kind }
    }

    /** Snapshots the playing queue; [pinning] saves it even when nothing has been played from it yet. */
    private fun saveOutgoingQueue(pinning: Boolean = false) {
        val ctx = context ?: return
        if (contextTracks.size < 2 || (!pinning && history.isEmpty() && playedMs == 0L && positionNow() < 5_000)) return
        val key = ctx.kind
        savedQueues.removeAll { it.context.kind == key && !it.pinned }
        val summaryCtx = if (ctx.kind is ContextKind.AdHoc) ctx else ctx.copy(tracks = emptyList())
        savedQueues.add(0, SavedQueue(newId("sq"), summaryCtx, ctx.label, history.toList(), current, upcoming.toList(), shuffle, repeat,
            positionNow().toUInt(), false, now(), now(), now(), contextTracks.size.toUInt(), currentTrack()?.coverArt))
        val unpinned = savedQueues.filter { !it.pinned }
        if (unpinned.size > SAVED_KEPT) unpinned.sortedBy { it.lastInteractedAt }.take(unpinned.size - SAVED_KEPT).forEach { savedQueues.remove(it) }
        emitSaved()
    }

    private fun resolveContext(ctx: QueueContext): List<TrackId> = when (val k = ctx.kind) {
        is ContextKind.Album -> library.albumTracks(k.data.id).map { it.id }
        is ContextKind.Artist -> library.artistAlbums(k.data.id).flatMap { library.albumTracks(it.id) }.map { it.id }
        is ContextKind.Playlist -> library.playlistTracks[k.data.id]?.toList() ?: emptyList()
        is ContextKind.Genre -> library.sorted(library.genreTracks(k.data.name), ctx.sort, false).map { it.id }
        is ContextKind.Filter -> evaluateFilter(k.data.filter).map { it.id }
        is ContextKind.AdHoc -> ctx.tracks?.map { it.id } ?: emptyList()
        ContextKind.Autoplay -> emptyList()
    }

    // -- filters -----------------------------------------------------------------------------------
    private val localOnly = setOf(FilterField.Downloaded, FilterField.Cached, FilterField.AvailableOffline, FilterField.LocalPlayCount, FilterField.LocalLastPlayed, FilterField.InPlaylist)

    private fun fields(node: FilterNode): List<FilterField> = when (node) {
        is FilterNode.Rule -> listOf(node.data.field)
        is FilterNode.All -> node.data.flatMap(::fields)
        is FilterNode.Any -> node.data.flatMap(::fields)
    }

    private fun evaluateFilter(f: Filter): List<Track> {
        val matched = library.tracks.filter { matches(it, f.root) }
        val sorted = library.sorted(matched, f.sort, f.descending)
        return f.limit?.let { sorted.take(it.toInt()) } ?: sorted
    }

    private fun matches(t: Track, node: FilterNode): Boolean = when (node) {
        is FilterNode.All -> node.data.all { matches(t, it) }
        is FilterNode.Any -> node.data.any { matches(t, it) }
        is FilterNode.Rule -> ruleMatches(t, node.data)
    }

    private fun ruleMatches(t: Track, r: FilterRule): Boolean {
        val text: String? = when (r.field) {
            FilterField.Title -> t.title; FilterField.Album -> t.album; FilterField.Artist -> t.artist; FilterField.AlbumArtist -> t.albumArtist
            FilterField.Genre -> t.genre; FilterField.FileType -> t.suffix; FilterField.Comment -> t.comment; FilterField.Key -> t.sonic?.key
            FilterField.Mood -> t.sonic?.mood; FilterField.FilePath -> t.path; else -> null
        }
        val number: Double? = when (r.field) {
            FilterField.Year -> t.year?.toDouble(); FilterField.PlayCount, FilterField.LocalPlayCount -> t.playCount.toDouble(); FilterField.Rating -> t.rating.toDouble()
            FilterField.Duration -> t.durationMs.toDouble() / 1000; FilterField.BitRate -> t.bitRate?.toDouble(); FilterField.DiscNumber -> t.discNumber?.toDouble()
            FilterField.TrackNumber -> t.trackNumber?.toDouble(); FilterField.Bpm -> t.sonic?.bpm; FilterField.Energy -> t.sonic?.energy; else -> null
        }
        val bool: Boolean? = when (r.field) {
            FilterField.Loved -> t.loved; FilterField.HasCoverArt -> t.coverArt != null; FilterField.Compilation -> false
            FilterField.Downloaded -> t.offline == OfflineState.Downloaded; FilterField.Cached -> t.offline == OfflineState.Cached
            FilterField.AvailableOffline -> t.offline == OfflineState.Downloaded || t.offline == OfflineState.Cached
            FilterField.Lyrics -> library.lyricsByTrack[t.id] != null; else -> null
        }
        val date: Double? = when (r.field) {
            FilterField.DateAdded, FilterField.DateModified -> t.created; FilterField.LastPlayed, FilterField.LocalLastPlayed -> t.lastPlayed; else -> null
        }
        val v = r.value
        return when (r.op) {
            FilterOp.Is -> when (v) { is FilterValue.Text -> text.equals(v.data, true); is FilterValue.Number -> number == v.data; is FilterValue.List -> text != null && v.data.any { it.equals(text, true) }; else -> false }
            FilterOp.IsNot -> !ruleMatches(t, r.copy(op = FilterOp.Is))
            FilterOp.Contains -> v is FilterValue.Text && text?.contains(v.data, true) == true
            FilterOp.NotContains -> v is FilterValue.Text && text?.contains(v.data, true) != true
            FilterOp.StartsWith -> v is FilterValue.Text && text?.startsWith(v.data, true) == true
            FilterOp.EndsWith -> v is FilterValue.Text && text?.endsWith(v.data, true) == true
            FilterOp.Gt -> v is FilterValue.Number && number != null && number > v.data
            FilterOp.Lt -> v is FilterValue.Number && number != null && number < v.data
            FilterOp.InTheRange -> v is FilterValue.Range && number != null && number >= v.data.low && number <= v.data.high
            FilterOp.Before -> v is FilterValue.Date && date != null && date < parseDate(v.data)
            FilterOp.After -> v is FilterValue.Date && date != null && date > parseDate(v.data)
            FilterOp.InTheLast -> v is FilterValue.Days && date != null && date > now() - v.data.toDouble() * 86_400_000
            FilterOp.NotInTheLast -> v is FilterValue.Days && (date == null || date <= now() - v.data.toDouble() * 86_400_000)
            FilterOp.IsTrue -> bool == true
            FilterOp.IsFalse -> bool == false
        }
    }

    private fun parseDate(s: String): Double = runCatching {
        val (y, m, d) = s.split("-").map { it.toInt() }
        // Days since epoch, good enough for a fake.
        ((y - 1970) * 365.25 + (m - 1) * 30.44 + d) * 86_400_000.0
    }.getOrDefault(0.0)

    private fun nsp(f: Filter): String {
        fun node(n: FilterNode): String = when (n) {
            is FilterNode.All -> "{\"all\":[${n.data.joinToString(",", transform = ::node)}]}"
            is FilterNode.Any -> "{\"any\":[${n.data.joinToString(",", transform = ::node)}]}"
            is FilterNode.Rule -> "{\"${n.data.op.string}\":{\"${n.data.field.string}\":${value(n.data.value)}}}"
        }
        return "{\"name\":\"${f.name}\",${node(f.root).drop(1).dropLast(1)},\"sort\":\"${f.sort.string}\",\"order\":\"${if (f.descending) "desc" else "asc"}\"${f.limit?.let { ",\"limit\":$it" } ?: ""}}"
    }

    private fun value(v: FilterValue): String = when (v) {
        is FilterValue.Text -> "\"${v.data}\""; is FilterValue.Number -> v.data.toString(); is FilterValue.Range -> "[${v.data.low},${v.data.high}]"
        is FilterValue.Date -> "\"${v.data}\""; is FilterValue.Bool -> v.data.toString(); is FilterValue.Days -> v.data.toString(); is FilterValue.List -> v.data.joinToString(",", "[", "]") { "\"$it\"" }
    }

    // -- commands ----------------------------------------------------------------------------------
    private fun handle(c: Command) {
        // Like the real core: a transport command takes the output back from a preview, without
        // giving back what the preview paused (the command is what was asked for).
        // Playing the song being previewed carries it on from the preview (the real core hands it
        // over to the main player): where the preview had got to, for the play below.
        handedOver = preview?.takeIf { c is Command.PlayContext || c is Command.PlayTracks }?.let { it.trackId to previewPositionMs(it).toLong() }
        if (preview != null && endsPreview(c)) previewStop(false)
        when (c) {
            Command.Start, Command.RequestSnapshot -> {
                // Like the real core: `Started` exactly once per instance, `Snapshot` for every later
                // re-emit (RequestSnapshot, or a repeated Start), so one-time work keyed on `Started`
                // (the credential replay) never runs twice.
                if (c == Command.Start && !started) {
                    started = true
                    emit(Event.Started(EventStartedInner(snapshot())))
                } else {
                    emit(Event.Snapshot(EventSnapshotInner(snapshot())))
                }
                emit(Event.SavedQueuesChanged(EventSavedQueuesChangedInner(shownSaved())))
                // As the real core does with every snapshot (actor.rs).
                emitAlbumResumes()
                emit(Event.PinsChanged(EventPinsChangedInner(shownPins())))
                emit(Event.StorageChanged(EventStorageChangedInner(storage)))
                emit(Event.FiltersChanged(EventFiltersChangedInner(filters.toList())))
                emit(Event.PlayerNotice(playerNotice ?: EventPlayerNoticeInner()))
                emit(Event.NetworkChanged(EventNetworkChangedInner(network)))
                emit(Event.BatterySaverChanged(EventBatterySaverChangedInner(batterySaver)))
                emit(Event.HandoffPickerChanged(EventHandoffPickerChangedInner(pickerOpen, devices.filter { !it.isSelf })))
            }
            Command.Shutdown -> advanceJob?.cancel()
            Command.FirstScreenReady -> Unit
            is Command.SetNetworkState -> {
                platformNetwork = c.data.state
                applyNetwork()
            }
            is Command.SetVisibility -> Unit
            Command.RetryFailedFetches -> Unit
            is Command.SetPowerSave -> if (powerSave != c.data.enabled) { powerSave = c.data.enabled; refreshBatterySaver() }

            is Command.SignIn -> signIn(c.data.setup)
            Command.SignOut -> signOut()
            Command.ProbeAccount -> emitAccount()
            is Command.RefreshFromServer -> {
                lastRefresh = c.data
                if (c.data.library) startSync(true)
                if (c.data.artwork) emitLibrary(emptyList(), "artwork")
            }
            is Command.SyncLibrary -> startSync(c.data.full)
            is Command.SetTranscodingProfile -> {
                // Like the core: one JSON map keyed by network id, "default" when none.
                val map = settings[SettingKeys.TRANSCODING_PROFILES]?.value?.let { runCatching { HocketJson.json.decodeFromString(MapSerializer(String.serializer(), TranscodingProfile.serializer()), it) }.getOrNull() }?.toMutableMap() ?: mutableMapOf()
                map[c.data.network_id ?: "default"] = c.data.profile
                setSetting(SettingKeys.TRANSCODING_PROFILES, HocketJson.json.encodeToString(MapSerializer(String.serializer(), TranscodingProfile.serializer()), map))
            }

            Command.Play -> if (current != null && !stamp.isPlaying) {
                // As the core: playing here takes the lease when nobody holds it.
                if (transportOwner == null) { transportOwner = deviceId; epoch++ }
                syncMix(); startPlayback(positionNow(), true, keepMix = true); emitTransport()
            }
            Command.Pause -> if (stamp.isPlaying) { playedMs += now().toLong() - stamp.takenAt.toLong(); syncMix(); startPlayback(positionNow(), false, keepMix = true); emitTransport() }
            Command.TogglePlay -> handle(if (stamp.isPlaying) Command.Pause else Command.Play)
            // As the core: Stop releases the lease (nobody holds it until Play).
            Command.Stop -> { mix = null; stamp = PositionStamp(0u, now(), 1.0, false); advanceJob?.cancel(); if (transportOwner == deviceId) { transportOwner = null; epoch++ }; emitTransport() }
            Command.Next -> { advance(natural = false); emitQueue(); emitTransport() }
            Command.Previous -> { previous(); emitQueue(); emitTransport() }
            Command.PreviousTrack -> { previous(restartFromPosition = false); emitQueue(); emitTransport() }
            is Command.SeekTo -> { startPlayback(c.data.position_ms.toLong(), stamp.isPlaying); emitTransport() }
            is Command.SeekBy -> { startPlayback((positionNow() + c.data.delta_ms).coerceAtLeast(0), stamp.isPlaying); emitTransport() }
            is Command.SetVolume -> { volumes[volumeTarget()] = c.data.volume.coerceIn(0.0, 1.0) to false; emitTransport() }
            is Command.SetMuted -> { volumes[volumeTarget()] = volumeOf(volumeTarget()).first to c.data.muted; emitTransport() }
            is Command.PreviewStart -> previewStart(c.data.track.id, c.data.clip == true)
            Command.PreviewToggle -> previewToggle()
            is Command.PreviewSeek -> previewSeek(c.data.position_ms)
            Command.PreviewStop -> previewStop(true)

            is Command.ResumeAlbum -> {
                val id = c.data.album_id
                val q = resumeQueue(id)?.takeIf { resumesEnabled() }
                when {
                    playingAlbum() == id -> handle(Command.Play)
                    q != null -> restoreSaved(q.id)
                    else -> handle(Commands.playContext(Commands.albumContext(serverId, id, library.album(id)?.name ?: "")))
                }
            }
            is Command.ClearAlbumResume -> {
                // Start over: the album's saved queues go, and with them its place.
                savedQueues.removeAll { (it.context.kind as? ContextKind.Album)?.data?.id == c.data.album_id }
                emitSaved(); emitQueue()
            }
            is Command.PlayContext -> {
                val a = c.data.args
                val before = captureSession()
                if (a.saveOutgoing != false) saveOutgoingQueue()
                val resolved = resolveContext(a.context)
                setContext(a.context, resolved, a.startIndex?.toInt(), a.shuffle)
                startPlayback(handedOverAt(a.startPositionMs?.toLong() ?: 0), true)
                pushUndo("Play ${a.context.label}") { restoreSession(before) }
                emitQueue(); emitTransport()
            }
            is Command.PlayTracks -> {
                val before = captureSession()
                saveOutgoingQueue()
                setContext(QueueContext(serverId, ContextKind.AdHoc(ContextKindAdHocInner(c.data.label)), c.data.label, SortOrder.Default, c.data.tracks), c.data.tracks.map { it.id }, c.data.start_index.toInt(), c.data.shuffle)
                startPlayback(handedOverAt(c.data.start_position_ms?.toLong() ?: 0), true)
                pushUndo("Play ${c.data.label}") { restoreSession(before) }
                emitQueue(); emitTransport()
            }
            is Command.PlayNext -> queueCommand(c.data.tracks.map { it.id }, c.data.keys.orEmpty(), Placement.Next)
            is Command.AddToQueue -> queueCommand(c.data.tracks.map { it.id }, c.data.keys.orEmpty(), Placement.Group)
            is Command.PlayLater -> queueCommand(c.data.tracks.map { it.id }, c.data.keys.orEmpty(), Placement.Later)
            is Command.JumpToQueueItem -> jumpTo(c.data.key)
            is Command.RemoveQueueItems -> {
                val before = captureSession()
                val keys = c.data.keys.toSet()
                val wasCurrent = current?.key in keys
                ptr -= list.subList(0, ptr.coerceAtMost(list.size)).count { it.key in keys }
                list.removeAll { it.key in keys }
                ptr = ptr.coerceIn(0, list.size)
                if (wasCurrent) { playedMs = 0; if (current != null) startPlayback(0, stamp.isPlaying) else { stamp = PositionStamp(0u, now(), 1.0, false); advanceJob?.cancel() } }
                pushUndo(if (keys.size == 1) "Remove from queue" else "Remove ${keys.size} from queue") { restoreSession(before) }
                emitQueue(); emitTransport()
            }
            is Command.MoveQueueItem -> { lastQueueMove = c.data; moveItem(c.data.key, c.data.after, c.data.in_group) }
            is Command.InsertTracks -> insertItems(c.data.tracks.map { it.id }, c.data.keys.orEmpty(), c.data.after, c.data.in_group)
            Command.ClearQueue -> { val before = captureSession(); while (list.size > ptr + 1) list.removeAt(list.size - 1); pushUndo("Clear queue") { restoreSession(before) }; toast("Queue cleared", "Undo", Command.Undo); emitQueue() }
            Command.ClearQueueGroup -> clearGroup(stash = false)
            Command.StashQueueGroup -> clearGroup(stash = true)
            is Command.SetShuffle -> {
                val before = captureSession()
                if (c.data.enabled != shuffle) {
                    // Only the entries after the group move; turning it off restores their order.
                    val from = (ptr + 1 + groupCount).coerceAtMost(list.size)
                    val rest = list.subList(from, list.size)
                    val reordered = if (c.data.enabled) rest.shuffled(rng) else rest.sortedBy { it.ordinal ?: UInt.MAX_VALUE }
                    rest.clear(); rest.addAll(reordered)
                    shuffle = c.data.enabled
                }
                pushUndo(if (c.data.enabled) "Shuffle on" else "Shuffle off") { restoreSession(before) }
                emitQueue()
            }
            is Command.SetRepeat -> { repeat = c.data.mode; emitQueue() }
            is Command.SetAutoplay -> { autoplay = c.data.enabled; emitQueue() }
            is Command.SkipUnavailable -> {
                val t = currentTrack()
                playerNotice = t?.let { EventPlayerNoticeInner("Couldn't play ${it.title}, skipped", PlayerNoticeCode.CouldNotPlaySkipped, it.title) }
                emit(Event.PlayerNotice(playerNotice ?: EventPlayerNoticeInner()))
                advance(false); emitQueue(); emitTransport()
            }

            is Command.RestoreSavedQueue -> restoreSaved(c.data.id)
            is Command.PinSavedQueue -> { val i = savedQueues.indexOfFirst { it.id == c.data.id }; if (i >= 0) { savedQueues[i] = savedQueues[i].copy(pinned = c.data.pinned, updatedAt = now()); emitSaved() } }
            is Command.DeleteSavedQueue -> { savedQueues.removeAll { it.id == c.data.id }; emitSaved(); emitQueue() }
            is Command.PinCurrentQueue -> {
                if (c.data.pinned && currentSaved() == null) saveOutgoingQueue(pinning = true)
                val i = currentSaved()?.let { savedQueues.indexOf(it) } ?: -1
                if (i >= 0 && savedQueues[i].pinned != c.data.pinned) savedQueues[i] = savedQueues[i].copy(pinned = c.data.pinned, updatedAt = now())
                emitSaved(); emitQueue()
            }
            Command.ClearSavedQueues -> { savedQueues.removeAll { !it.pinned }; emitSaved(); emitQueue() }
            is Command.RenameQueue -> {
                val label = c.data.label.trim()
                if (label.isNotEmpty()) {
                    val id = c.data.saved_queue_id
                    if (id == null) { context = context?.copy(label = label); emitQueue() }
                    else { val i = savedQueues.indexOfFirst { it.id == id }; if (i >= 0) { savedQueues[i] = savedQueues[i].copy(label = label, context = savedQueues[i].context.copy(label = label), updatedAt = now()); emitSaved() } }
                }
            }
            is Command.SaveQueueAsPlaylist -> {
                val ids = c.data.saved_queue_id?.let { id -> savedQueues.firstOrNull { it.id == id }?.let { resolveContext(it.context) } } ?: list.map { it.trackId }
                createPlaylist(c.data.name, ids)
                toast("Saved as playlist “${c.data.name}”")
            }
            is Command.SetSavedQueueCap -> { savedQueueCap = c.data.cap.toInt(); setSetting(SettingKeys.QUEUE_SAVED_CAP, savedQueueCap.toString()); emitSaved() }

            is Command.StashAdd -> stashAdd(c.data.tracks.map { it.id })
            is Command.StashRemove -> {
                val ids = c.data.entry_ids.toSet()
                val gone = stash.withIndex().filter { it.value.first in ids }
                if (gone.isNotEmpty()) {
                    gone.forEach { stashRemoved[it.value.first] = it.index to it.value.second }
                    stash.removeAll { it.first in ids }
                    emitStash()
                    emitMedia()
                    toast(if (gone.size == 1) "Removed 1 song from the stash" else "Removed ${gone.size} songs from the stash", "Undo", Command.StashRestore(CommandStashRestoreInner(gone.map { it.value.first })))
                }
            }
            is Command.StashMove -> {
                val from = stash.indexOfFirst { it.first == c.data.entry_id }
                if (from >= 0) { val e = stash.removeAt(from); stash.add(c.data.to_index.toInt().coerceIn(0, stash.size), e); emitStash() }
            }
            Command.StashClear -> if (stash.isNotEmpty()) {
                val ids = stash.map { it.first }
                stash.forEachIndexed { i, e -> stashRemoved[e.first] = i to e.second }
                stash.clear()
                emitStash()
                toast("Stash cleared", "Undo", Command.StashRestore(CommandStashRestoreInner(ids)))
            }
            is Command.StashRestore -> {
                val back = c.data.entry_ids.mapNotNull { id -> stashRemoved.remove(id)?.let { id to it } }.sortedBy { it.second.first }
                back.forEach { (id, at) -> if (stash.none { it.second == at.second }) stash.add(at.first.coerceIn(0, stash.size), id to at.second) }
                if (back.isNotEmpty()) emitStash()
            }

            Command.Undo -> undo()
            Command.Redo -> redo()
            is Command.UndoEntry -> {
                val idx = undoStack.indexOfFirst { it.entry.id == c.data.id }
                if (idx >= 0) { while (undoStack.size > idx) undo(emitToast = false); toast("Undone") }
            }
            Command.RestoreSelection -> toast("Selection restored")

            is Command.SetRating -> setRating(c.data.targets, c.data.rating.toInt())
            is Command.SetLoved -> setLoved(c.data.targets, c.data.loved)
            // One library on one account: no local saved list to keep.
            is Command.SetInLibrary -> Unit
            is Command.SetArtistLoved -> { library.updateArtist(c.data.artist_id) { it.copy(loved = c.data.loved) }; emitLibrary(listOf(c.data.artist_id), "artists") }
            is Command.CreatePlaylist -> { createPlaylist(c.data.name, c.data.tracks.map { it.id }); toast("Created “${c.data.name}”") }
            is Command.DeletePlaylist -> { library.playlists.removeAll { it.id == c.data.playlist_id }; library.playlistTracks.remove(c.data.playlist_id); emitLibrary(listOf(c.data.playlist_id), "playlists"); toast("Playlist deleted") }
            is Command.RenamePlaylist -> {
                val i = library.playlists.indexOfFirst { it.id == c.data.playlist_id }
                if (i >= 0) library.playlists[i] = library.playlists[i].copy(name = c.data.name, comment = c.data.comment ?: library.playlists[i].comment, public = c.data.public ?: library.playlists[i].public)
                emitLibrary(listOf(c.data.playlist_id), "playlists")
            }
            is Command.EditPlaylists -> {
                val prior = mutableMapOf<String, List<String>>()
                for (edit in c.data.edits) {
                    val id = when (edit) {
                        is Command.PlaylistAdd -> edit.data.playlist_id
                        is Command.PlaylistRemove -> edit.data.playlist_id
                        else -> continue
                    }
                    val list = library.playlistTracks.getOrPut(id) { mutableListOf() }
                    if (library.playlists.none { it.id == id && !it.isSmart }) continue
                    if (id !in prior) prior[id] = list.toList()
                    when (edit) {
                        is Command.PlaylistAdd -> list.addAll(edit.data.at_index?.toInt()?.coerceAtMost(list.size) ?: list.size, edit.data.tracks.map { it.id })
                        is Command.PlaylistRemove -> edit.data.indices.sortedDescending().forEach { if (it.toInt() in list.indices) list.removeAt(it.toInt()) }
                    }
                    library.refreshPlaylist(id)
                }
                val after = prior.keys.associateWith { library.playlistTracks.getValue(it).toList() }
                if (prior == after) return
                fun restore(snapshot: Map<String, List<String>>) {
                    for ((id, tracks) in snapshot) {
                        val list = library.playlistTracks.getValue(id)
                        list.clear()
                        list.addAll(tracks)
                        library.refreshPlaylist(id)
                    }
                    emitLibrary(prior.keys.toList(), "playlists")
                }
                pushUndo("Edit playlists", forward = { restore(after) }) { restore(prior) }
                emitLibrary(prior.keys.toList(), "playlists")
            }
            is Command.PlaylistAdd -> {
                val list = library.playlistTracks.getOrPut(c.data.playlist_id) { mutableListOf() }
                val prior = list.toList()
                val at = c.data.at_index?.toInt()?.coerceIn(0, list.size) ?: list.size
                list.addAll(at, c.data.tracks.map { it.id })
                library.refreshPlaylist(c.data.playlist_id)
                pushUndo("Add to playlist") { list.clear(); list.addAll(prior); library.refreshPlaylist(c.data.playlist_id); emitLibrary(listOf(c.data.playlist_id), "playlists") }
                emitLibrary(listOf(c.data.playlist_id), "playlists")
            }
            is Command.PlaylistRemove -> {
                val list = library.playlistTracks[c.data.playlist_id] ?: return
                val prior = list.toList()
                c.data.indices.map { it.toInt() }.sortedDescending().forEach { if (it in list.indices) list.removeAt(it) }
                library.refreshPlaylist(c.data.playlist_id)
                pushUndo("Remove from playlist") { list.clear(); list.addAll(prior); library.refreshPlaylist(c.data.playlist_id); emitLibrary(listOf(c.data.playlist_id), "playlists") }
                emitLibrary(listOf(c.data.playlist_id), "playlists")
            }
            is Command.PlaylistMove -> {
                val list = library.playlistTracks[c.data.playlist_id] ?: return
                val prior = list.toList()
                val from = c.data.from_index.toInt(); val to = c.data.to_index.toInt()
                if (from in list.indices && to in list.indices) { val item = list.removeAt(from); list.add(to, item) }
                pushUndo("Reorder playlist") { list.clear(); list.addAll(prior); emitLibrary(listOf(c.data.playlist_id), "playlists") }
                emitLibrary(listOf(c.data.playlist_id), "playlists")
            }
            is Command.PlaylistMoveRows -> {
                val list = library.playlistTracks[c.data.playlist_id] ?: return
                val prior = list.toList()
                val moving = c.data.indices.map { it.toInt() }.filter { it in prior.indices }.toSortedSet()
                val at = (0 until c.data.before.toInt().coerceAtMost(prior.size)).count { it !in moving }
                val rest = prior.filterIndexed { i, _ -> i !in moving }.toMutableList()
                rest.addAll(at, moving.map { prior[it] })
                list.clear(); list.addAll(rest)
                pushUndo("Reorder playlist") { list.clear(); list.addAll(prior); emitLibrary(listOf(c.data.playlist_id), "playlists") }
                emitLibrary(listOf(c.data.playlist_id), "playlists")
            }
            is Command.PlayList -> {
                val list = c.data.list
                if (list is ListSource.PlaylistTracks) {
                    val name = library.playlist(list.data.id)?.name.orEmpty()
                    handle(Commands.playContext(QueueContext(serverId, ContextKind.Playlist(ContextKindPlaylistInner(list.data.id)), name, SortOrder.Default, emptyList()), c.data.start_index?.toInt(), c.data.shuffle ?: false))
                    return
                }
                val tracks = trackRefsOf(resolveRows(ActionTarget.Rows(ActionTargetRowsInner(list, RowSelection(all = true)))))
                if (tracks.isEmpty()) return
                val label = when (list) { is ListSource.Albums -> "Albums"; is ListSource.Artists -> "Artists"; else -> "Songs" }
                // A row of an album or artist list starts at its first song, after the rows ahead's songs.
                val row = c.data.start_index?.toInt()
                val start = when {
                    row == null -> null
                    list is ListSource.Tracks || row == 0 -> row
                    else -> trackRefsOf(resolveRows(ActionTarget.Rows(ActionTargetRowsInner(list, RowSelection(ranges = listOf(RowRange(0u, row.toUInt()))))))).size
                }
                // No row chosen: a shuffle starts anywhere in the list, as the core does.
                handle(Commands.playContext(QueueContext(serverId, ContextKind.AdHoc(ContextKindAdHocInner(label)), label, SortOrder.Default, tracks), start?.coerceIn(0, tracks.size - 1), c.data.shuffle ?: false))
            }
            is Command.ReorderPlaylist -> {
                val list = library.playlistTracks[c.data.playlist_id] ?: return
                val prior = list.toList()
                list.clear(); list.addAll(c.data.track_ids)
                pushUndo("Reorder playlist") { list.clear(); list.addAll(prior); emitLibrary(listOf(c.data.playlist_id), "playlists") }
                emitLibrary(listOf(c.data.playlist_id), "playlists")
            }
            is Command.SortPlaylist -> {
                // The fake keeps ids only: shuffle shuffles, anything else orders by id.
                val list = library.playlistTracks[c.data.playlist_id] ?: return
                val prior = list.toList()
                val sorted = if (c.data.by == PlaylistSort.Shuffle) prior.shuffled() else prior.sorted().let { if (c.data.descending) it.reversed() else it }
                list.clear(); list.addAll(sorted)
                pushUndo("Sort playlist") { list.clear(); list.addAll(prior); emitLibrary(listOf(c.data.playlist_id), "playlists") }
                emitLibrary(listOf(c.data.playlist_id), "playlists")
            }
            is Command.RemovePlaylistDuplicates -> {
                val list = library.playlistTracks[c.data.playlist_id] ?: return
                val prior = list.toList()
                list.clear(); list.addAll(prior.distinct())
                library.refreshPlaylist(c.data.playlist_id)
                pushUndo("Remove duplicates") { list.clear(); list.addAll(prior); library.refreshPlaylist(c.data.playlist_id); emitLibrary(listOf(c.data.playlist_id), "playlists") }
                emitLibrary(listOf(c.data.playlist_id), "playlists")
            }
            is Command.DuplicatePlaylist -> {
                val p = library.playlists.firstOrNull { it.id == c.data.playlist_id } ?: return
                createPlaylist("${p.name.trimEnd()} copy", library.playlistTracks[p.id].orEmpty().toList())
                toast("Duplicated “${p.name}”")
            }
            is Command.MovePlaylistsToFolder -> {
                // As the core: blank segments drop out of the folder path.
                val folder = c.data.folder.map { it.trim() }.filter { it.isNotEmpty() }
                val label = if (c.data.playlist_ids.size == 1) "Move playlist" else "Move ${c.data.playlist_ids.size} playlists"
                renamePlaylists(label, c.data.playlist_ids.toSet()) { name -> PlaylistFolders.nameIn(folder, PlaylistFolders.segments(name).last().replace("/", "\\/")) }
            }
            is Command.RenamePlaylistFolder -> {
                val path = c.data.folder
                val newName = c.data.name.trim()
                if (path.isEmpty()) return
                if (newName.isEmpty()) { toast("Give the folder a name"); return }
                renamePlaylists("Rename folder", library.playlists.filter { PlaylistFolders.segments(it.name).dropLast(1).take(path.size) == path }.map { it.id }.toSet()) { name ->
                    val segs = PlaylistFolders.segments(name)
                    PlaylistFolders.nameIn(path.dropLast(1) + newName + segs.drop(path.size).dropLast(1), segs.last().replace("/", "\\/"))
                }
            }
            is Command.UngroupPlaylistFolder -> {
                val path = c.data.folder
                if (path.isEmpty()) return
                renamePlaylists("Ungroup folder", library.playlists.filter { PlaylistFolders.segments(it.name).dropLast(1).take(path.size) == path }.map { it.id }.toSet()) { name ->
                    val segs = PlaylistFolders.segments(name)
                    PlaylistFolders.nameIn(path.dropLast(1) + segs.drop(path.size).dropLast(1), segs.last().replace("/", "\\/"))
                }
            }
            is Command.SetPlaylistCover -> toast(if (c.data.path == null) "Cover removed" else "Cover changed")
            is Command.Scrobble -> Unit

            is Command.Pin -> pin(c.data.target, c.data.transcode)
            is Command.PrimeAlbum -> primed += "album:${c.data.album_id}"
            is Command.PrimeTrack -> primed += "track:${c.data.track.id}"
            is Command.Unpin -> { pins.removeAll { it.target == c.data.target }; emitPins(); toast("Download removed") }
            Command.ClearStreamCache -> { storage = storage.copy(cacheBytes = 0.0, partialCacheBytes = 0.0); emit(Event.StorageChanged(EventStorageChangedInner(storage))); toast("Stream cache cleared") }
            // The fake plays nothing through a backend: stream capabilities change nothing here.
            is Command.SetBackendCapabilities -> Unit
            is Command.SetRenderer, is Command.RendererFailed -> Unit
            is Command.SetStorageWarnThreshold -> { warnThreshold = c.data.bytes; emitPins() }

            is Command.CancelJob -> updateJob(c.data.id) { it.copy(state = JobState.Cancelled) }
            // Like the core: the retry answers the job's problems.
            is Command.RetryJob -> {
                updateJob(c.data.id) { it.copy(state = JobState.Running, failed = 0u) }
                if (problems.removeAll { it.jobId == c.data.id }) emitProblems()
                applyHolds()
                progressJob(c.data.id)
            }
            is Command.PauseJob -> updateJob(c.data.id) { it.copy(state = JobState.Paused) }
            is Command.ResumeJob -> { updateJob(c.data.id) { it.copy(state = JobState.Running) }; applyHolds(); progressJob(c.data.id) }
            is Command.RetryProblem -> { problems.removeAll { it.id == c.data.id }; emitProblems(); toast("Retrying") }
            is Command.DismissProblem -> { problems.removeAll { it.id == c.data.id }; emitProblems() }
            Command.DismissAllProblems -> { problems.clear(); emitProblems() }

            is Command.SaveFilter -> { filters.removeAll { it.id == c.data.filter.id }; filters += c.data.filter; emit(Event.FiltersChanged(EventFiltersChangedInner(filters.toList()))); toast("Filter saved") }
            is Command.DeleteFilter -> { filters.removeAll { it.id == c.data.id }; emit(Event.FiltersChanged(EventFiltersChangedInner(filters.toList()))) }
            is Command.CreateSmartPlaylist -> { createPlaylist(c.data.name, evaluateFilter(c.data.filter).map { it.id }, smart = true); toast("Smart playlist “${c.data.name}” created") }
            is Command.CreateStaticPlaylistFromFilter -> { createPlaylist(c.data.name, evaluateFilter(c.data.filter).map { it.id }); toast("Playlist “${c.data.name}” created") }
            is Command.ExportNsp -> emit(Event.NspExported(EventNspExportedInner(c.data.filter.id, nsp(c.data.filter), c.data.path)))
            is Command.SetAutoplaySettings -> { autoplaySettings = c.data.settings }

            is Command.SetLyricsOffset -> {
                lyricsOffsets[c.data.track_id] = c.data.offset_ms
                emit(Event.LyricsChanged(EventLyricsChangedInner(c.data.track_id, lyricsFor(c.data.track_id))))
            }
            is Command.SetExternalLyricsEnabled -> { externalLyrics = c.data.enabled; setSetting(SettingKeys.LYRICS_EXTERNAL_ENABLED, c.data.enabled.toString()) }
            is Command.FetchLyrics -> emit(Event.LyricsChanged(EventLyricsChangedInner(c.data.track_id, lyricsFor(c.data.track_id))))
            // The fake caches nothing (its lyrics are the library's): like the core, it announces the
            // clear and fetches the playing track's again.
            Command.ClearLyricsCache -> {
                emit(Event.LyricsCacheCleared)
                current?.trackId?.let { emit(Event.LyricsChanged(EventLyricsChangedInner(it, lyricsFor(it)))) }
            }

            is Command.SetSetting -> setSetting(c.data.key, c.data.value)
            is Command.ResetSetting -> settings[c.data.key]?.let { setSetting(c.data.key, defaults[c.data.key] ?: it.value) }
            is Command.SetSettingsSync -> setSetting(SettingKeys.SYNC_ENABLED, c.data.enabled.toString())
            is Command.ExportConfig -> emit(Event.ConfigExported(EventConfigExportedInner(configDocument(c.data.include_secrets))))
            is Command.AnswerDiagnosticsRequest -> Unit
            is Command.StartReportUpload -> startReportUpload(c.data)
            Command.RetryReportUpload -> reportUpload?.takeIf { it.state == ReportUploadState.Failed }?.let { runReportUpload(it.totalBytes, it.sentBytes, it.startedAt) }
            Command.DismissReportUpload -> { reportUploadJob?.cancel(); reportUploadJob = null; setReportUpload(null) }
            is Command.ImportConfig -> toast("Configuration restored")
            is Command.ApplySetupSettings -> applySetupSettings(c.data.settings)
            is Command.SetAudioSettings -> { audio = c.data.settings; emit(Event.AudioSettingsChanged(EventAudioSettingsChangedInner(audio))) }
            is Command.SetOutputDevice -> { audio = audio.copy(outputDevice = c.data.id); emit(Event.AudioSettingsChanged(EventAudioSettingsChangedInner(audio))) }
            Command.RefreshOutputDevices -> emit(Event.OutputDevicesChanged(EventOutputDevicesChangedInner(listOf(OutputDevice("default", "Phone speaker", true), OutputDevice("bt", "Headphones", false)))))

            // As the core: a different address forgets the join key (it belongs to the old coordinator).
            is Command.SetCoordinatorUrl -> {
                setSetting(SettingKeys.CONNECT_COORDINATOR_URL, c.data.url?.let { "\"$it\"" } ?: "null")
                val keep = connection.joinKey == true && c.data.url == connection.coordinatorUrl
                connection = connection.copy(coordinatorUrl = c.data.url, joinKey = keep, tier = if (c.data.url != null) ConnectionTier.Coordinator else ConnectionTier.Lan)
                emit(Event.ConnectionChanged(EventConnectionChangedInner(connection)))
            }
            // A join link: this coordinator and its key (none keeps the address and forgets the key).
            // As the core, an address it can't use, or a key that isn't one, is refused with a toast.
            is Command.SetCoordinatorJoin -> {
                val url = c.data.url.trim()
                coordinatorUrlProblem(url, settings[SettingKeys.CONNECT_ALLOW_INSECURE_COORDINATOR]?.value?.trim() == "true")?.let {
                    toast("That coordinator address can't be used: $it")
                    return
                }
                if (c.data.join_key?.let { JOIN_KEY.matches(it.trim()) } == false) {
                    toast("That join link's key isn't valid.")
                    return
                }
                setSetting(SettingKeys.CONNECT_COORDINATOR_URL, "\"$url\"")
                connection = connection.copy(coordinatorUrl = url, joinKey = c.data.join_key != null, tier = ConnectionTier.Coordinator)
                emit(Event.ConnectionChanged(EventConnectionChangedInner(connection)))
            }
            // As the core: nothing to connect to without an address.
            Command.ConnectCoordinator -> if (connection.coordinatorUrl != null) { connection =connection.copy(connected = true, tier = ConnectionTier.Coordinator, error = null, roundTripMs = 48.0); emit(Event.ConnectionChanged(EventConnectionChangedInner(connection))) }
            Command.DisconnectCoordinator -> { connection = connection.copy(connected = false, tier = ConnectionTier.Local, peerCount = 0u); emit(Event.ConnectionChanged(EventConnectionChangedInner(connection))) }
            is Command.SetLanDiscovery -> setSetting(SettingKeys.CONNECT_LAN_DISCOVERY, c.data.enabled.toString())
            Command.OpenHandoffPicker -> {
                pickerOpen = true
                emit(Event.HandoffPickerChanged(EventHandoffPickerChangedInner(true, devices.filter { !it.isSelf })))
                if (timers) scope.launch {
                    delay(900)
                    if (!pickerOpen) return@launch
                    for (i in devices.indices) if (!devices[i].isSelf) devices[i] = devices[i].copy(ready = true)
                    emitDevices()
                    emit(Event.HandoffPickerChanged(EventHandoffPickerChangedInner(true, devices.filter { !it.isSelf })))
                }
            }
            Command.CloseHandoffPicker -> {
                pickerOpen = false
                for (i in devices.indices) devices[i] = devices[i].copy(ready = false)
                emitDevices()
                emit(Event.HandoffPickerChanged(EventHandoffPickerChangedInner(false, emptyList())))
            }
            is Command.HeadphonesConnected -> {}
            is Command.HandoffTo -> {
                pickerOpen = false
                transportOwner = c.data.device_id
                epoch++
                for (i in devices.indices) devices[i] = devices[i].copy(playing = devices[i].id == c.data.device_id, ready = false)
                emitDevices()
                emit(Event.HandoffPickerChanged(EventHandoffPickerChangedInner(false, emptyList())))
                emitTransport()
                toast("Now playing on ${devices.firstOrNull { it.id == c.data.device_id }?.name}")
            }
            Command.ResumeHere -> {
                val offer = resumeOffer ?: return
                val before = captureSession()
                saveOutgoingQueue()
                val album = library.track(offer.track.id)?.albumId?.let { library.album(it) }
                if (album != null) {
                    val tracks = library.albumTracks(album.id).map { it.id }
                    setContext(QueueContext(serverId, ContextKind.Album(ContextKindAlbumInner(album.id)), album.name, SortOrder.Default), tracks, tracks.indexOf(offer.track.id).coerceAtLeast(0), false)
                }
                transportOwner = deviceId; epoch++
                for (i in devices.indices) devices[i] = devices[i].copy(playing = devices[i].isSelf)
                startPlayback(offer.positionMs.toLong(), true)
                resumeOffer = null
                pushUndo("Resume here") { restoreSession(before) }
                emit(Event.ResumeOfferChanged(EventResumeOfferChangedInner(null)))
                emitDevices(); emitQueue(); emitTransport()
            }
            Command.DismissResumeOffer -> { resumeOffer = null; emit(Event.ResumeOfferChanged(EventResumeOfferChangedInner(null))) }
            is Command.SetTransitionSettings -> transitions = c.data.settings
            is Command.StoreAnalysisRecord -> Unit
            is Command.SetSleepTimer -> { sleepTimer = c.data.timer; emit(Event.SleepTimerChanged(EventSleepTimerChangedInner(sleepTimer))) }

            is Command.BackendReport -> Unit
            is Command.MediaSessionCommand -> when (c.data.action) {
                MediaSessionAction.Play -> handle(Command.Play)
                MediaSessionAction.Pause -> handle(Command.Pause)
                MediaSessionAction.Next -> handle(Command.Next)
                MediaSessionAction.Previous -> handle(Command.Previous)
                MediaSessionAction.Seek -> c.data.value?.let { handle(Command.SeekTo(CommandSeekToInner(it.toLong().coerceAtLeast(0).toUInt()))) }
                MediaSessionAction.Stop -> handle(Command.Stop)
                MediaSessionAction.Shuffle -> handle(Command.SetShuffle(CommandSetShuffleInner(!shuffle)))
                MediaSessionAction.Repeat -> handle(Command.SetRepeat(CommandSetRepeatInner(when (repeat) { RepeatMode.Off -> RepeatMode.All; RepeatMode.All -> RepeatMode.One; RepeatMode.One -> RepeatMode.Off })))
                MediaSessionAction.Love -> currentTrack()?.let { setLoved(listOf(RatingTarget.Track(RatingTargetTrackInner(it.id, it.serverId))), !it.loved) }
                MediaSessionAction.Rate -> currentTrack()?.let { t -> setRating(listOf(RatingTarget.Track(RatingTargetTrackInner(t.id, t.serverId))), c.data.value?.toInt() ?: 0) }
                MediaSessionAction.Stash -> currentTrack()?.let { t ->
                    val listed = stash.filter { it.second == t.id }.map { it.first }
                    if (listed.isEmpty()) stashAdd(listOf(t.id)) else handle(Command.StashRemove(CommandStashRemoveInner(listed)))
                }
            }
            is Command.RunAction -> runAction(c.data.action_id, resolveRows(c.data.target))
            is Command.SetShortcut -> Unit
            // Item menus are customised per row (SetMenuItem), not ordered.
            is Command.SetActionOrder -> if (c.data.surface == "contextMenu") emit(Event.Error(EventErrorInner(ErrorKind.Internal, "the item menus are customised with SetMenuItem", null))) else {
                val ids = if (c.data.surface == "mediaSession") {
                    val previous = actionOrders["mediaSession"]?.takeIf { it.isNotEmpty() } ?: ActionIds.MEDIA_SESSION
                    ActionIds.withNewlyEnabledStash(previous, c.data.action_ids)
                } else c.data.action_ids
                actionOrders[c.data.surface] = ids
                setSetting(SettingKeys.actionOrder(c.data.surface), HocketJson.json.encodeToString(ListSerializer(String.serializer()), ids))
                emit(Event.ActionsChanged(EventActionsChangedInner(c.data.surface))); emitMedia()
            }
            is Command.SetMenuItem -> FakeMenu.withOverride(FakeMenu.parse(settings[SettingKeys.MENU_OVERRIDES]?.value), c.data.id, c.data.tier)
                ?.let { setSetting(SettingKeys.MENU_OVERRIDES, it.toString()) }
                ?: emit(Event.Error(EventErrorInner(ErrorKind.Internal, "${c.data.id} can't be ${c.data.tier.string}", null)))
            is Command.SetSelection -> { selection = c.data.target }
            is Command.Touch -> Unit
            is Command.YtmJsAnswer -> Unit
            // No LAN room here: a kept LAN key has nothing to spare.
            is Command.SetLanKey -> Unit
        }
    }

    private data class SessionCapture(val context: QueueContext?, val tracks: List<TrackId>, val list: List<QueueItem>, val ptr: Int, val shuffle: Boolean, val repeat: RepeatMode, val position: Long, val playing: Boolean)

    private fun captureSession() = SessionCapture(context, contextTracks, list.toList(), ptr, shuffle, repeat, positionNow(), stamp.isPlaying)

    private fun restoreSession(s: SessionCapture) {
        context = s.context; contextTracks = s.tracks
        list.clear(); list += s.list; ptr = s.ptr; shuffle = s.shuffle; repeat = s.repeat
        startPlayback(s.position, s.playing)
        emitQueue(); emitTransport()
    }

    private fun queueCommand(trackIds: List<TrackId>, keys: List<QueueKey>, placement: Placement) {
        val before = captureSession()
        val wasEmpty = current == null
        place(trackIds, keys, placement)
        if (wasEmpty && current != null) startPlayback(0, true)
        val n = trackIds.size + keys.size
        val (label, done) = when (placement) {
            Placement.Next -> "Play next" to if (n == 1) "Playing next" else "$n tracks playing next"
            Placement.Group -> "Add to queue" to if (n == 1) "Added to queue" else "$n tracks added to queue"
            Placement.Later -> "Play later" to if (n == 1) "Playing later" else "$n tracks playing later"
        }
        pushUndo(label) { restoreSession(before) }
        toast(done, "Undo", Command.Undo)
        emitQueue(); emitTransport()
    }

    private fun clearGroup(stash: Boolean) {
        val n = groupCount
        if (n == 0) return
        val before = captureSession()
        val group = list.subList(ptr + 1, ptr + 1 + n)
        val ids = group.map { it.trackId }
        group.clear()
        if (stash) stashAdd(ids)
        pushUndo(if (stash) "Stash next in queue" else "Clear next in queue") { restoreSession(before) }
        emitQueue()
    }

    private fun undo(emitToast: Boolean = true) {
        val step = undoStack.removeLastOrNull() ?: return
        val entry = step.entry
        val forward = step.forward ?: captureSession().let { snapshot -> { restoreSession(snapshot) } }
        step.inverse()
        redoStack += step.copy(forward = forward)
        emitUndo()
        if (emitToast) toast("Undid: ${entry.label}", "Redo", Command.Redo)
    }

    private fun redo() {
        val step = redoStack.removeLastOrNull() ?: return
        checkNotNull(step.forward).invoke()
        undoStack += step
        emitUndo()
    }

    private fun jumpTo(key: QueueKey) {
        // As the core: a jump to the current item restarts it.
        if (current?.key == key) { startPlayback(0, true); emitTransport(); return }
        val i = list.indexOfFirst { it.key == key }
        if (i < 0) return
        val before = captureSession()
        // Navigation only moves the pointer; nothing is added, removed or reordered.
        val back = i < ptr
        ptr = i
        playedMs = 0
        startPlayback(0, true)
        pushUndo(if (back) "Jump back" else "Jump in queue") { restoreSession(before) }
        emitQueue(); emitTransport()
    }

    /**
     * As the core's `MoveQueueItem`: [key] goes right after [after], in or out of the group by
     * [inGroup] (the sender decides, whatever this device's Queue section setting): an in-group drop
     * clamps to the group's end, an out-of-group one to just after it.
     */
    private fun moveItem(key: QueueKey, after: QueueKey, inGroup: Boolean) {
        val i = list.indexOfFirst { it.key == key }
        val a = list.indexOfFirst { it.key == after }
        if (current == null || i < 0 || a < 0 || i <= ptr || a < ptr) return
        val before = captureSession()
        val item = list.removeAt(i)
        // Where `after` is now; dropping onto itself keeps its place.
        val target = if (a == i) i else if (a > i) a else a + 1
        list.add(clampToGroup(target, inGroup), item.copy(queued = inGroup))
        pushUndo("Reorder queue") { restoreSession(before) }
        emitQueue()
    }

    /** An insertion index [target] kept on its side of the group's end. */
    private fun clampToGroup(target: Int, inGroup: Boolean): Int {
        val end = ptr + 1 + groupCount
        return if (inGroup) minOf(target, end) else maxOf(target, end)
    }

    /** As the core's `InsertTracks`: the songs go directly after [after], placed like a [moveItem] drop. */
    private fun insertItems(trackIds: List<TrackId>, keys: List<QueueKey>, after: QueueKey, inGroup: Boolean) {
        val a = list.indexOfFirst { it.key == after }
        if (current == null || a < ptr || (trackIds.isEmpty() && keys.isEmpty())) return
        val before = captureSession()
        // Where `after` ends up once the moved entries are out (if it moves itself, its old place).
        val moving = keys.filter { k -> list.indexOfFirst { it.key == k } > ptr }.toSet()
        val target = list.subList(0, a + 1).count { it.key !in moving }
        val items = takeForQueueing(trackIds, keys)
        if (items.isEmpty()) return
        list.addAll(clampToGroup(target, inGroup), items.map { it.copy(queued = inGroup) })
        pushUndo("Insert into queue") { restoreSession(before) }
        emitQueue()
    }

    private fun restoreSaved(id: String) {
        val sq = savedQueues.firstOrNull { it.id == id } ?: return
        val before = captureSession()
        saveOutgoingQueue()
        val tracks = resolveContext(sq.context)
        setContext(sq.context, tracks, 0, false)
        if (sq.current != null || sq.history.isNotEmpty() || sq.upcoming.isNotEmpty()) {
            list.clear(); list += sq.history; sq.current?.let { list += it }; list += sq.upcoming
            ptr = sq.history.size
        }
        shuffle = sq.shuffle
        repeat = sq.repeat
        startPlayback(sq.positionMs.toLong(), true)
        val i = savedQueues.indexOf(sq)
        savedQueues[i] = sq.copy(lastInteractedAt = now())
        pushUndo("Restore ${sq.label}") { restoreSession(before) }
        emitSaved(); emitQueue(); emitTransport()
    }

    private fun setRating(targets: List<RatingTarget>, rating: Int) {
        val prior = HashMap<RatingTarget, Int>()
        for (t in targets) when (t) {
            is RatingTarget.Track -> library.track(t.data.id)?.let { prior[t] = it.rating.toInt(); library.updateTrack(t.data.id) { tr -> tr.copy(rating = rating.toUInt()) } }
            is RatingTarget.Album -> library.album(t.data.id)?.let { prior[t] = it.rating.toInt(); library.updateAlbum(t.data.id) { al -> al.copy(rating = rating.toUInt()) } }
        }
        val label = if (targets.size == 1) "Rate ${rating}★" else "Rate ${targets.size} items"
        pushUndo(label) {
            var changed = 0
            prior.forEach { (t, r) -> when (t) { is RatingTarget.Track -> library.updateTrack(t.data.id) { tr -> if (tr.rating.toInt() == rating) tr.copy(rating = r.toUInt()) else { changed++; tr } }; is RatingTarget.Album -> library.updateAlbum(t.data.id) { al -> al.copy(rating = r.toUInt()) } } }
            emitItems(prior.keys.toList()); emitLibrary(prior.keys.map { idOf(it) }); emitQueue()
        }
        if (targets.size > 20) startJob(JobKind.BulkRating, "Rating ${targets.size} tracks", targets.size)
        emitItems(targets); emitLibrary(targets.map { idOf(it) }); emitQueue()
        if (targets.size > 1) toast("Rated ${targets.size} items", "Undo", Command.Undo)
    }

    private fun setLoved(targets: List<RatingTarget>, loved: Boolean) {
        for (t in targets) when (t) {
            is RatingTarget.Track -> library.updateTrack(t.data.id) { it.copy(loved = loved) }
            is RatingTarget.Album -> library.updateAlbum(t.data.id) { it.copy(loved = loved) }
        }
        pushUndo(if (loved) "Love" else "Unlove") {
            for (t in targets) when (t) {
                is RatingTarget.Track -> library.updateTrack(t.data.id) { it.copy(loved = !loved) }
                is RatingTarget.Album -> library.updateAlbum(t.data.id) { it.copy(loved = !loved) }
            }
            emitItems(targets); emitLibrary(targets.map { idOf(it) }); emitQueue()
        }
        if (targets.size > 20) startJob(JobKind.BulkLove, "${if (loved) "Loving" else "Unloving"} ${targets.size} tracks", targets.size)
        emitItems(targets); emitLibrary(targets.map { idOf(it) }); emitQueue()
    }

    private fun idOf(t: RatingTarget) = when (t) { is RatingTarget.Track -> t.data.id; is RatingTarget.Album -> t.data.id }
    /** What the core emits ahead of `LibraryChanged` for a rating or love: the values as they stand now. */
    private fun emitItems(targets: List<RatingTarget>) {
        val items = targets.mapNotNull { t ->
            when (t) {
                is RatingTarget.Track -> library.track(t.data.id)?.let { LibraryItemState(LibraryItemKind.Track, it.id, serverId, it.rating, it.loved) }
                is RatingTarget.Album -> library.album(t.data.id)?.let { LibraryItemState(LibraryItemKind.Album, it.id, serverId, it.rating, it.loved) }
            }
        }
        if (items.isNotEmpty()) emit(Event.LibraryItemsChanged(EventLibraryItemsChangedInner(serverId, items, null)))
    }

    /**
     * Renames each playlist in [ids] by [rename] of its raw name (folder moves), then says so once;
     * one undo step ([label]) puts the old names back. Nothing to change: no undo step.
     */
    private fun renamePlaylists(label: String, ids: Set<String>, rename: (String) -> String) {
        val prior = library.playlists.filter { it.id in ids }.associate { it.id to it.name }
        val changed = prior.filter { (_, name) -> rename(name) != name }.keys
        if (changed.isEmpty()) return
        library.playlists.indices.forEach { i -> val p = library.playlists[i]; if (p.id in changed) library.playlists[i] = p.copy(name = rename(p.name)) }
        pushUndo(label) {
            library.playlists.indices.forEach { i -> val p = library.playlists[i]; prior[p.id]?.takeIf { p.id in changed }?.let { library.playlists[i] = p.copy(name = it) } }
            emitLibrary(changed.toList(), "playlists")
        }
        emitLibrary(changed.toList(), "playlists")
    }

    private fun createPlaylist(name: String, ids: List<TrackId>, smart: Boolean = false) {
        val id = newId("pl")
        library.playlistTracks[id] = ids.toMutableList()
        library.playlists += Playlist(id, serverId, name, null, "ada", false, ids.size.toUInt(), ids.sumOf { library.track(it)?.durationMs?.toLong() ?: 0L }.toUInt(), ids.firstOrNull()?.let { library.track(it)?.coverArt }, now(), now(), smart, true, OfflineState.None)
        emitLibrary(listOf(id), "playlists")
    }

    private fun pin(target: PinTarget, transcode: Boolean) {
        val (label, cover, count, bytes) = when (target) {
            is PinTarget.Track -> library.track(target.data.id)?.let { Quad(it.title, it.coverArt, 1, it.sizeBytes ?: 8e6) } ?: return
            is PinTarget.Album -> library.album(target.data.id)?.let { a -> Quad(a.name, a.coverArt, a.songCount.toInt(), library.albumTracks(a.id).sumOf { it.sizeBytes ?: 8e6 }) } ?: return
            is PinTarget.Playlist -> library.playlist(target.data.id)?.let { p -> Quad(p.name, p.coverArt, p.songCount.toInt(), (library.playlistTracks[p.id] ?: emptyList()).sumOf { library.track(it)?.sizeBytes ?: 8e6 }) } ?: return
        }
        if (pins.any { it.target == target }) return
        pins += Pin(target, label, cover, count.toUInt(), 0u, bytes, now(), transcode, 0u, PinState.Downloading, null)
        emitPins()
        val jobId = startJob(JobKind.Download, "Downloading $label", count)
        toast("Downloading $label")
        if (timers) scope.launch {
            var done = 0
            while (done < count) {
                delay(400)
                // Held back (offline, metered with Wi-Fi only): nothing downloads meanwhile.
                if (jobs.firstOrNull { it.id == jobId }?.waiting != null) continue
                done++
                val i = pins.indexOfFirst { it.target == target }
                if (i < 0) { updateJob(jobId) { it.copy(state = JobState.Cancelled) }; return@launch }
                pins[i] = pins[i].copy(downloadedCount = done.toUInt())
                emitPins()
            }
        }
    }

    private data class Quad(val label: String, val cover: String?, val count: Int, val bytes: Double)

    private fun startJob(kind: JobKind, label: String, total: Int): JobId {
        val id = newId("job")
        val hold = holdFor(kind)
        jobs.add(0, Job(id, kind, label, if (hold != null) JobState.Queued else JobState.Running, 0u, total.toUInt(), 0u, now(), now(), true, hold))
        emitJobs()
        if (hold == null) progressJob(id)
        return id
    }

    /**
     * Like the core: what holds a job of [kind] back right now. Downloads and library syncs wait
     * while offline (offline mode included); downloads also wait on a metered connection with
     * `downloads.wifiOnly` on.
     */
    private fun holdFor(kind: JobKind): JobWait? = when {
        kind != JobKind.Download && kind != JobKind.LibrarySync -> null
        network?.kind == NetworkKind.Offline -> JobWait.Offline
        kind == JobKind.Download && network?.metered == true && settings[SettingKeys.DOWNLOADS_WIFI_ONLY]?.value?.trim() == "true" -> JobWait.Metered
        else -> null
    }

    /**
     * Like the core: after a change of network or of `downloads.wifiOnly`, running and queued jobs
     * are held back ([Job.waiting], queued, not advancing) or released (running again).
     */
    private fun applyHolds() {
        var changed = false
        for (i in jobs.indices) {
            val j = jobs[i]
            if (j.state != JobState.Running && j.state != JobState.Queued) continue
            val hold = holdFor(j.kind)
            when {
                hold != null && (j.state != JobState.Queued || j.waiting != hold) -> { jobs[i] = j.copy(state = JobState.Queued, waiting = hold, updatedAt = now()); changed = true }
                hold == null && j.waiting != null -> { jobs[i] = j.copy(state = JobState.Running, waiting = null, updatedAt = now()); changed = true; progressJob(j.id) }
            }
        }
        if (changed) emitJobs()
        // Unfinished pins say whether they wait, and why.
        if (pins.any { it.downloadedCount < it.trackCount }) emitPins()
    }

    private fun updateJob(id: JobId, f: (Job) -> Job) {
        val i = jobs.indexOfFirst { it.id == id }
        if (i >= 0) { jobs[i] = f(jobs[i]).copy(updatedAt = now()); emitJobs() }
    }

    private fun progressJob(id: JobId) {
        if (!timers) return
        scope.launch {
            while (true) {
                delay(350)
                val i = jobs.indexOfFirst { it.id == id }
                if (i < 0) return@launch
                val j = jobs[i]
                if (j.state != JobState.Running) return@launch
                val total = j.total ?: 100u
                val step = (total.toInt() / 12).coerceAtLeast(1).toUInt()
                val done = (j.done + step).coerceAtMost(total)
                jobs[i] = if (done >= total) j.copy(done = total, state = if (j.failed > 0u) JobState.Failed else JobState.Done, updatedAt = now()) else j.copy(done = done, updatedAt = now())
                emitJobs()
                if (jobs[i].kind == JobKind.LibrarySync) {
                    syncProgress = SyncProgress(serverId, if (done < total / 2u) "tracks" else "albums", done, total, if (done > total / 3u) listOf("artists", "albums") else listOf("artists"), done >= total)
                    emit(Event.SyncProgress(EventSyncProgressInner(syncProgress!!)))
                    if (done >= total) { account = account?.copy(lastSync = now(), lastSyncTracks = total); emitAccount(); emitLibrary(emptyList()) }
                }
                if (done >= total) return@launch
            }
        }
    }

    private fun emitAccount() = emit(Event.AccountChanged(EventAccountChangedInner(account)))

    /**
     * Like the core: one account per install. While signed in, only the same account signs in again
     * (re-auth) and anonymous YouTube Music may become a signed-in one; anything else is refused.
     */
    private fun signIn(setup: AccountSetup) {
        val current = account
        if (current != null) {
            val same = when (setup) {
                is AccountSetup.Navidrome -> current.kind == AccountKind.Navidrome && current.url.trimEnd('/') == setup.data.url.trimEnd('/') && current.username == setup.data.username
                is AccountSetup.YoutubeMusic -> current.kind == AccountKind.YoutubeMusic && (current.id == ANON_YTM || setup.data.cookies != null)
            }
            if (!same) {
                val message = "You're signed in to ${current.name}. Log out first to use another account."
                toast(message)
                // Like the core: the error names the account tried (none for a Google sign-in not checked yet).
                val tried = when (setup) {
                    is AccountSetup.Navidrome -> "${setup.data.username}@${setup.data.url.trimEnd('/')}"
                    is AccountSetup.YoutubeMusic -> if (setup.data.cookies == null) ANON_YTM else null
                }
                emit(Event.Error(EventErrorInner(ErrorKind.Auth, message, null, tried)))
                // Setup waits for a Google sign-in's answer.
                if (setup is AccountSetup.YoutubeMusic && setup.data.cookies != null) emit(Event.YtmSignInFailed(EventYtmSignInFailedInner("You're signed in to another account. Log out first.")))
                return
            }
        }
        when (setup) {
            is AccountSetup.Navidrome -> addServer(setup.data)
            is AccountSetup.YoutubeMusic -> {
                val cookies = setup.data.cookies
                // As the core's `Cookies::parse`: a Google sign-in needs a YouTube session (SAPISID).
                if (cookies != null && !hasYoutubeSession(cookies)) {
                    val message = "That Google sign-in didn't include a YouTube session. Try signing in again."
                    toast(message)
                    emit(Event.YtmSignInFailed(EventYtmSignInFailedInner(message)))
                    return
                }
                addYoutubeMusic(cookies != null, setup.data.personalise)
            }
        }
    }

    /** Like the core: everything account-scoped goes, device settings stay; a snapshot replay follows. */
    private fun signOut() {
        account = null
        unsentChanges = 0
        jobs.removeAll { it.kind == JobKind.LibrarySync }
        pins.clear()
        playHistory.clear()
        syncProgress = null
        emitJobs()
        emitPins()
        emit(Event.Snapshot(EventSnapshotInner(snapshot())))
        emitAccount()
    }

    private fun signOutPreview(): SignOutPreview {
        val downloaded = library.tracks.filter { it.offline == OfflineState.Downloaded }
        return SignOutPreview(unsentChanges.toUInt(), downloaded.size.toUInt(), downloaded.sumOf { it.sizeBytes ?: 0.0 })
    }

    private fun addServer(a: AccountSetupNavidromeInner) {
        when {
            a.password == "wrong" -> emit(Event.Error(EventErrorInner(ErrorKind.Auth, "Wrong username or password", "The server refused the credentials.")))
            a.url.contains("old") -> {
                account = fakeAccount(a.url, a.username, a.name ?: a.url.removePrefix("https://"), capabilities(false), null)
                emitAccount()
                emit(Event.Error(EventErrorInner(ErrorKind.Server, "Navidrome 0.58.0 is too old", "Hocket needs Navidrome 0.63.0 or newer for synced lyrics and fast library sync.")))
            }
            a.url.contains("down") -> emit(Event.Error(EventErrorInner(ErrorKind.Network, "Couldn't reach ${a.url}", null)))
            else -> {
                account = fakeAccount(a.url, a.username, a.name ?: a.url.removePrefix("https://").removePrefix("http://"), capabilities(), null)
                emitAccount()
                startSync(true)
            }
        }
    }

    /** A track of the fake's one library, named by its account. */
    private fun ref(id: TrackId) = TrackRef("fake-server", id)
    private val QueueItem.trackId: TrackId get() = track.id

    /** The fake's one Navidrome account (its library is `fake-server`'s). */
    private fun fakeAccount(url: String, username: String, name: String, caps: ServerCapabilities, lastSync: Double?, lastSyncTracks: UInt? = null) =
        AccountInfo("fake-server", AccountKind.Navidrome, "fake-server", url, username, name,
            ProviderCapabilities(librarySync = true, search = true, browse = true, stream = true, download = true, transcode = true, coverArt = true, star = true,
                rate = true, playlists = true, smartPlaylists = caps.nativeApi, reportPlay = true, lyrics = true, radio = true, homeShelves = false, share = true),
            caps, lastSync, lastSyncTracks, reachable = true)

    /**
     * YouTube Music, anonymous or signed in (the fake has no YouTube Music library). Like the core,
     * [personalise] null (a replay at start) keeps the anonymous account's choice.
     */
    private fun addYoutubeMusic(signedIn: Boolean, personalise: Boolean? = null) {
        val was = account?.let { it.id == ANON_YTM && it.features.reportPlay } ?: false
        val personalised = !signedIn && (personalise ?: was)
        val caps = ServerCapabilities(null, false, emptyList(), false, false, false, false, false, false, false, false)
        val ytm = AccountInfo(if (signedIn) "UCfakeChannel" else ANON_YTM, AccountKind.YoutubeMusic, "ytm", "https://music.youtube.com",
            if (signedIn) "Test User" else "", if (signedIn) "YouTube Music (Test User)" else "YouTube Music",
            ProviderCapabilities(librarySync = signedIn, search = true, browse = true, stream = true, download = false, transcode = false, coverArt = true, star = signedIn,
                rate = false, playlists = signedIn, smartPlaylists = false, reportPlay = signedIn || personalised, lyrics = true, radio = true, homeShelves = true, share = true, libraryEdit = signedIn),
            caps, null, null, reachable = true)
        account = ytm
        emitAccount()
        // Like the core: the answer tied to this sign-in, after its AccountChanged.
        emit(Event.YtmSignedIn(EventYtmSignedInInner(ytm.id)))
    }

    private fun startSync(full: Boolean) {
        val total = library.tracks.size
        val id = startJob(JobKind.LibrarySync, if (full) "Full sync" else "Quick sync", total)
        syncProgress = SyncProgress(serverId, "artists", 0u, total.toUInt(), emptyList(), false)
        emit(Event.SyncProgress(EventSyncProgressInner(syncProgress!!)))
        if (!timers && jobs.firstOrNull { it.id == id }?.waiting == null) {
            updateJob(id) { it.copy(state = JobState.Done, done = total.toUInt()) }
            syncProgress = syncProgress!!.copy(done = total.toUInt(), finished = true, readyTables = listOf("artists", "albums", "tracks"))
            emit(Event.SyncProgress(EventSyncProgressInner(syncProgress!!)))
            if (account != null) { account = account?.copy(lastSync = now(), lastSyncTracks = total.toUInt()); emitAccount() }
        }
    }

    /** As the core: the level in force from the power-save state and the `battery.*` settings. */
    private fun refreshBatterySaver() {
        val saver = Saver.resolve(
            Saver.parseLevel(settings[SettingKeys.BATTERY_LEVEL]?.value) ?: SaverLevel.Off,
            Saver.parseLevel(settings[SettingKeys.BATTERY_AUTO_LEVEL]?.value) ?: SaverLevel.Medium,
            settings[SettingKeys.BATTERY_AUTO_ENGAGE]?.value?.trim() != "false",
            powerSave,
            Saver.parseCustom(settings[SettingKeys.BATTERY_CUSTOM]?.value),
        )
        if (saver == batterySaver) return
        batterySaver = saver
        emit(Event.BatterySaverChanged(EventBatterySaverChangedInner(saver)))
    }

    /**
     * Like the core: the network it acts on is the platform's report, or offline while offline mode
     * (`network.offlineMode`) is on. With offline mode off and no platform report yet it is null
     * (unknown, treated as online). Every change is announced (and replayed on attach), and jobs
     * are held back or released to match ([applyHolds]).
     */
    private fun applyNetwork() {
        val next = if (settings[SettingKeys.NETWORK_OFFLINE_MODE]?.value?.trim() == "true") NetworkState(NetworkKind.Offline, false, null) else platformNetwork
        val wasOffline = network?.kind == NetworkKind.Offline
        val changed = network != next
        network = next
        if (changed) emit(Event.NetworkChanged(EventNetworkChangedInner(network)))
        val offline = next?.kind == NetworkKind.Offline
        // Like the core: offline, only downloads and complete cache entries play; say so.
        if (offline && !wasOffline && current != null) {
            val queued = (listOfNotNull(current) + upcoming).mapNotNull { library.track(it.trackId) }
            // A pending download may be fully cached already: only None needs the network.
            val playable = queued.count { it.offline != OfflineState.None }
            playerNotice = when {
                playable == 0 -> EventPlayerNoticeInner(OFFLINE_NOTHING, PlayerNoticeCode.NothingAvailableOffline)
                playable < queued.size -> EventPlayerNoticeInner(OFFLINE_SKIPPING, PlayerNoticeCode.OfflineSkipping)
                else -> null
            }
            playerNotice?.let { emit(Event.PlayerNotice(it)) }
        } else if (!offline && wasOffline && playerNotice != null) {
            playerNotice = null
            emit(Event.PlayerNotice(EventPlayerNoticeInner()))
        }
        if (changed) applyHolds()
    }

    /** Like the core: unknown keys are refused (an Error event), known ones keep their registry scope. */
    private fun setSetting(key: String, value: String) {
        val existing = settings[key]
        if (existing == null) {
            emit(Event.Error(EventErrorInner(ErrorKind.Internal, "unknown setting '$key'", null)))
            return
        }
        if (key == SettingKeys.MENU_OVERRIDES && !FakeMenu.shapeValid(value)) {
            emit(Event.Error(EventErrorInner(ErrorKind.Internal, "menu.overrides: expected an object of shown, more or hidden", null)))
            return
        }
        settings[key] = Setting(key, value, existing.scope, now())
        emit(Event.SettingChanged(EventSettingChangedInner(settings[key]!!)))
        if (key.startsWith("battery.")) refreshBatterySaver()
        if (key == SettingKeys.NETWORK_OFFLINE_MODE) applyNetwork()
        if (key == SettingKeys.DOWNLOADS_WIFI_ONLY) applyHolds()
        if (key == SettingKeys.QUEUE_SAVED_CAP) value.toIntOrNull()?.let { savedQueueCap = it }
        if (key == SettingKeys.QUEUE_SAVED_CAP || key == SettingKeys.PLAYBACK_RESUME_ALBUMS) emitAlbumResumes()
        // Open item menus refresh, as the core's do.
        if (key == SettingKeys.MENU_OVERRIDES) emit(Event.ActionsChanged(EventActionsChangedInner("contextMenu")))
        if (key == SettingKeys.QUEUE_SECTION) {
            queueSection = value.trim() != "false"
            // Off, no new group starts, but one already there stays (as the core).
        }
        if (key == SettingKeys.STORAGE_CACHE_MAX_BYTES) {
            // null (the default): the automatic budget; any size is the user's.
            val bytes = value.toDoubleOrNull()?.takeIf { it > 0 }
            val auto = bytes == null
            storage = storage.copy(cacheBudgetAuto = auto, cacheBudgetBytes = if (auto) AUTO_CACHE_BUDGET else bytes)
            emit(Event.StorageChanged(EventStorageChangedInner(storage)))
        }
    }

    private fun lyricsFor(id: TrackId): Lyrics? = library.lyricsByTrack[id]?.let { it.copy(offsetMs = lyricsOffsets[id] ?: 0) }

    /** Like the core: the account-synced settings changed from their defaults, key → value. */
    private fun setupSettings(): String = kotlinx.serialization.json.JsonObject(
        settings.values.filter { it.scope == SettingScope.AccountSynced && it.value != defaults[it.key] }
            .associate { it.key to HocketJson.json.parseToJsonElement(it.value) },
    ).toString()

    /** Like the core: known account-synced keys only; the rest are skipped. */
    private fun applySetupSettings(json: String) {
        val obj = runCatching { HocketJson.json.parseToJsonElement(json) as? kotlinx.serialization.json.JsonObject }.getOrNull() ?: return
        for ((key, value) in obj) if (settings[key]?.scope == SettingScope.AccountSynced) setSetting(key, value.toString())
    }

    private fun configDocument(secrets: Boolean) = HocketJson.json.encodeToString(ConfigDocument.serializer(), ConfigDocument(2u, now(), settings.values.toList(), filters.toList(), emptyList(), listOfNotNull(account),
        if (secrets) hashMapOf("fake-server.password" to "••••") else null, audio, autoplaySettings, null))

    private var preview: PreviewState? = null
    private var previewHeld = false
    private var previewWasPlaying = false
    /** Stops a clipped preview at its end (with timers). */
    private var clipEnd: kotlinx.coroutines.Job? = null

    /** As the core's `preview_clip`: 30 s from [start], or to the end of a shorter song. */
    private fun clipFrom(start: UInt, duration: UInt): PreviewClip {
        val end = start + 30_000u
        return PreviewClip(start, if (duration > 0u) minOf(end, duration) else end)
    }

    /** Arms (or disarms, paused or unclipped) the stop at the clip's end. */
    private fun armClipEnd() {
        clipEnd?.cancel()
        clipEnd = null
        val current = preview ?: return
        val clip = current.clip ?: return
        if (!timers || !current.playing) return
        val left = clip.endMs.toLong() - previewPositionMs(current).toLong()
        clipEnd = scope.launch {
            delay(left.coerceAtLeast(0))
            if (preview?.trackId == current.trackId) previewStop(true)
        }
    }

    /** A local preview. Pausing here is skipped when another device owns playback. */
    private fun previewStart(trackId: String, clip: Boolean) {
        if (preview?.trackId == trackId) {
            previewToggle()
            return
        }
        val track = library.track(trackId)
        val duration = track?.durationMs ?: 0u
        val position = (duration.toDouble() * 0.3).toUInt()
        val remote = transportOwner != null && transportOwner != deviceId
        if (preview == null) {
            previewHeld = !remote
            previewWasPlaying = stamp.isPlaying
            if (!remote && stamp.isPlaying) handle(Command.Pause)
        }
        preview = PreviewState(trackId, track?.title ?: trackId, duration, position, true, now(), if (clip) clipFrom(position, duration) else null)
        emit(Event.PreviewChanged(EventPreviewChangedInner(preview)))
        armClipEnd()
    }

    private fun endsPreview(c: Command): Boolean = when (c) {
        Command.Play, Command.Pause, Command.TogglePlay, Command.Stop, Command.Next, Command.Previous, Command.PreviousTrack,
        is Command.SeekTo, is Command.SeekBy, is Command.PlayContext, is Command.PlayTracks, is Command.JumpToQueueItem,
        is Command.RestoreSavedQueue, Command.ResumeHere -> true
        else -> false
    }

    private fun previewToggle() {
        val current = preview ?: return
        val position = previewPositionMs(current)
        preview = current.copy(playing = !current.playing, positionMs = position, takenAt = now())
        emit(Event.PreviewChanged(EventPreviewChangedInner(preview)))
        armClipEnd()
    }

    private fun previewSeek(position: UInt) {
        val current = preview ?: return
        val cap = current.durationMs
        val at = if (cap > 0u) minOf(position, cap) else position
        // As the core: a seek starts the clip again from where it lands.
        preview = current.copy(positionMs = at, takenAt = now(), clip = current.clip?.let { clipFrom(at, cap) })
        emit(Event.PreviewChanged(EventPreviewChangedInner(preview)))
        armClipEnd()
    }

    private fun previewStop(restore: Boolean) {
        if (preview == null) return
        clipEnd?.cancel()
        clipEnd = null
        preview = null
        emit(Event.PreviewChanged(EventPreviewChangedInner(null)))
        if (restore && previewHeld && previewWasPlaying && transportOwner == deviceId) handle(Command.Play)
        previewHeld = false
        previewWasPlaying = false
    }

    private var handedOver: Pair<String, Long>? = null

    /** Where a play starts: the preview's position when it starts on the song that was previewed. */
    private fun handedOverAt(otherwise: Long): Long =
        handedOver?.takeIf { it.first == currentTrack()?.id }?.second ?: otherwise

    private fun previewPositionMs(current: PreviewState): UInt {
        val extra = if (current.playing) (now() - current.takenAt).coerceAtLeast(0.0) else 0.0
        val at = current.positionMs.toLong() + extra.toLong()
        return if (current.durationMs > 0u) minOf(at, current.durationMs.toLong()).toUInt() else at.coerceAtLeast(0).toUInt()
    }

    /** The account's public links (Query.Shares), seeded from the library on first ask. */
    private var publicShares: List<PublicShare>? = null

    private fun shares(): List<PublicShare> = publicShares ?: run {
        val day = 86_400_000.0
        val t = now()
        fun album(i: Int, description: String = "", created: Double, expires: Double?, visits: UInt = 0u, last: Double? = null) = library.albums.getOrNull(i)?.let {
            PublicShare(id = "share-al-$i", url = "https://navidrome.example/share/al$i", description = description, contents = ShareContents.Album, title = it.name, artist = it.artist, others = 0u, songCount = it.songCount, coverArt = it.coverArt, created = created, expires = expires, lastVisited = last, visitCount = visits)
        }
        fun song(i: Int, created: Double, expires: Double?, visits: UInt = 0u, last: Double? = null) = library.tracks.getOrNull(i)?.let {
            PublicShare(id = "share-t-$i", url = "https://navidrome.example/share/t$i", description = "", contents = ShareContents.Song, title = it.title, artist = it.artist, others = 0u, songCount = 1u, coverArt = it.coverArt, created = created, expires = expires, lastVisited = last, visitCount = visits)
        }
        listOfNotNull(
            album(0, "For Sam's road trip", t - day, t + 364 * day, 12u, t - 2 * 3_600_000.0),
            song(3, t - 9 * day, t + 5 * day, 1u, t - 4 * day),
            album(2, created = t - 20 * day, expires = t + 345 * day),
            song(7, t - 400 * day, t - 35 * day),
            album(5, created = t - 500 * day, expires = t - 135 * day, visits = 27u, last = t - 200 * day),
        ).also { publicShares = it }
    }

    /** Query.UpdateShare and DeleteShare: the list after the change; a link that isn't there fails, as the server refuses it. */
    private fun changeShares(id: String, change: (List<PublicShare>) -> List<PublicShare>): QueryResult {
        val list = shares()
        require(list.any { it.id == id }) { "no share $id" }
        return QueryResult.Shares(change(list).also { publicShares = it })
    }

    /** As the core's ShareLinks: one link per item, songs making up a whole album (two or more) as the album. */
    private fun shareLinks(target: ActionTarget, wholeAlbums: Boolean, service: ShareService): List<ShareLink> {
        // Squigly pages are for songs and albums only.
        fun url(kind: ShareKind, id: String): String? = when {
            service == ShareService.Navidrome -> "https://navidrome.example/share/$id"
            kind == ShareKind.Song -> "https://squigly.link/?link=https%3A%2F%2Fwww.deezer.com%2Ftrack%2F$id"
            kind == ShareKind.Album -> "https://squigly.link/?link=https%3A%2F%2Fwww.deezer.com%2Falbum%2F$id"
            else -> null
        }
        fun titled(title: String, artist: String?) = if (artist.isNullOrBlank()) title else "$title – $artist"
        fun album(id: String) = ShareLink(ShareKind.Album, id, library.album(id)?.let { titled(it.name, it.artist) }.orEmpty(), url(ShareKind.Album, id))
        val items: List<ShareLink> = when (target) {
            is ActionTarget.Albums -> target.data.ids.map(::album)
            is ActionTarget.Artists -> target.data.ids.map { ShareLink(ShareKind.Artist, it, library.artist(it)?.name.orEmpty(), url(ShareKind.Artist, it)) }
            is ActionTarget.Playlists -> target.data.ids.map { ShareLink(ShareKind.Playlist, it, library.playlist(it)?.name.orEmpty(), url(ShareKind.Playlist, it)) }
            is ActionTarget.Tracks, is ActionTarget.QueueItems -> {
                val ids = if (target is ActionTarget.Tracks) target.data.tracks.map { it.id }
                    else (target as ActionTarget.QueueItems).data.keys.mapNotNull { k -> list.firstOrNull { it.key == k }?.trackId }
                val here = ids.toSet()
                fun whole(albumId: String?): Boolean {
                    val songs = albumId?.let { library.albumTracks(it) }.orEmpty()
                    return wholeAlbums && songs.size >= 2 && songs.all { it.id in here }
                }
                ids.map { id ->
                    val track = library.track(id)
                    if (track != null && whole(track.albumId)) album(track.albumId!!)
                    else ShareLink(ShareKind.Song, id, track?.let { titled(it.title, it.artist) }.orEmpty(), url(ShareKind.Song, id))
                }
            }
            is ActionTarget.SavedQueue, ActionTarget.None, is ActionTarget.Rows -> emptyList()
        }
        return items.filter { it.id.isNotEmpty() }.distinctBy { it.kind to it.id }
    }

    /** As the core's `resolve_target`: list rows named by query, as the concrete target. */
    private fun resolveRows(target: ActionTarget): ActionTarget {
        if (target !is ActionTarget.Rows) return target
        val rows = target.data.rows
        fun keep(i: Int, id: String) = rows.exclude.orEmpty().none { it == id } &&
            (rows.all == true || rows.ranges.orEmpty().any { i.toUInt() >= it.start && i.toUInt() < it.end } || rows.include.orEmpty().any { it == id })
        return when (val list = target.data.list) {
            is ListSource.Tracks -> {
                val all = list.data.filter?.let { f -> library.tracks.filter { matches(it, f) } } ?: library.tracks
                ActionTarget.Tracks(ActionTargetTracksInner(library.sorted(all, list.data.sort, list.data.descending)
                    .filterIndexed { i, t -> keep(i, t.id) }.map { TrackRef(it.serverId, it.id) }))
            }
            is ListSource.PlaylistTracks -> ActionTarget.Tracks(ActionTargetTracksInner((library.playlistTracks[list.data.id] ?: emptyList())
                .filterIndexed { i, id -> keep(i, id) }.map { TrackRef(serverId, it) }))
            is ListSource.Albums -> {
                val all = library.albums.filter { (list.data.artist_id == null || it.artistId == list.data.artist_id) && (list.data.genre == null || it.genre == list.data.genre) }
                // As the core: the pins first, in order, then the rest without them.
                val ids = (list.data.pinned.orEmpty() + library.sortedAlbums(all, list.data.sort, list.data.descending).map { it.id }).distinct()
                ActionTarget.Albums(ActionTargetAlbumsInner(ids.filterIndexed { i, id -> keep(i, id) }))
            }
            is ListSource.Artists -> {
                val ids = (list.data.pinned.orEmpty() + library.sortedArtists(library.artists, list.data.sort, list.data.descending).map { it.id }).distinct()
                ActionTarget.Artists(ActionTargetArtistsInner(ids.filterIndexed { i, id -> keep(i, id) }))
            }
        }
    }

    private fun trackRefsOf(target: ActionTarget): List<TrackRef> = when (target) {
        is ActionTarget.Tracks -> target.data.tracks
        is ActionTarget.Albums -> target.data.ids.flatMap { library.albumTracks(it) }.map { TrackRef(it.serverId, it.id) }
        is ActionTarget.Artists -> target.data.ids.flatMap { a -> library.artistAlbums(a).flatMap { library.albumTracks(it.id) } }.map { TrackRef(it.serverId, it.id) }
        else -> emptyList()
    }

    private fun runAction(actionId: String, target: ActionTarget) {
        val id = canonical(actionId)
        if (id in ActionIds.UI_HANDLED) return // the platform performs these; the core yields no command
        val trackIds: List<TrackId> = when (target) {
            is ActionTarget.Tracks -> target.data.tracks.map { it.id }
            is ActionTarget.Albums -> target.data.ids.flatMap { library.albumTracks(it) }.map { it.id }
            is ActionTarget.Artists -> target.data.ids.flatMap { a -> library.artistAlbums(a).flatMap { library.albumTracks(it.id) } }.map { it.id }
            is ActionTarget.Playlists -> target.data.ids.flatMap { library.playlistTracks[it] ?: emptyList() }
            is ActionTarget.QueueItems -> target.data.keys.mapNotNull { k -> list.firstOrNull { it.key == k }?.trackId }
            is ActionTarget.SavedQueue, is ActionTarget.Rows -> emptyList()
            ActionTarget.None -> emptyList()
        }
        val label = when (target) { is ActionTarget.Albums -> library.album(target.data.ids.first())?.name; is ActionTarget.Artists -> library.artist(target.data.ids.first())?.name; is ActionTarget.Playlists -> library.playlist(target.data.ids.first())?.name; else -> null } ?: "${trackIds.size} tracks"
        val rateMatch = Regex("rate([0-5])").matchEntire(id)
        when {
            rateMatch != null -> setRating(trackIds.map { RatingTarget.Track(RatingTargetTrackInner(it, serverId)) }, rateMatch.groupValues[1].toInt())
            id == ActionIds.PLAY -> handle(Command.PlayTracks(CommandPlayTracksInner(trackIds.map(::ref), 0u, label, false)))
            id == ActionIds.PLAY_SHUFFLED -> handle(Command.PlayTracks(CommandPlayTracksInner(trackIds.map(::ref), 0u, label, true)))
            id == ActionIds.PLAY_NEXT || id == ActionIds.ADD_TO_QUEUE || id == ActionIds.PLAY_LATER -> {
                // Queue rows are named by key so the ones still to play move rather than repeat.
                val keys = (target as? ActionTarget.QueueItems)?.data?.keys
                val ids = if (keys != null) emptyList() else trackIds
                val placement = when (id) { ActionIds.PLAY_NEXT -> Placement.Next; ActionIds.ADD_TO_QUEUE -> Placement.Group; else -> Placement.Later }
                if (placement != Placement.Group || queueSection) queueCommand(ids, keys.orEmpty(), placement)
            }
            id == ActionIds.CLEAR_QUEUE_GROUP -> handle(Command.ClearQueueGroup)
            id == ActionIds.STASH_QUEUE_GROUP -> handle(Command.StashQueueGroup)
            id == ActionIds.PREVIEW -> trackIds.firstOrNull()?.let { previewStart(it, clip = true) }
            id == ActionIds.STASH -> stashAdd(trackIds)
            id == ActionIds.REMOVE_FROM_STASH -> stash.filter { it.second in trackIds }.map { it.first }.takeIf { it.isNotEmpty() }
                ?.let { handle(Command.StashRemove(CommandStashRemoveInner(it))) }
            id == ActionIds.CLEAR_STASH -> handle(Command.StashClear)
            id == ActionIds.LOVE -> setLoved(trackIds.map { RatingTarget.Track(RatingTargetTrackInner(it, serverId)) }, true)
            id == ActionIds.UNLOVE -> setLoved(trackIds.map { RatingTarget.Track(RatingTargetTrackInner(it, serverId)) }, false)
            id == ActionIds.DOWNLOAD -> when (target) {
                is ActionTarget.Albums -> target.data.ids.forEach { pin(PinTarget.Album(PinTargetAlbumInner(it)), false) }
                is ActionTarget.Playlists -> target.data.ids.forEach { pin(PinTarget.Playlist(PinTargetPlaylistInner(it)), false) }
                else -> trackIds.forEach { pin(PinTarget.Track(PinTargetTrackInner(it)), false) }
            }
            id == ActionIds.UNPIN -> when (target) {
                is ActionTarget.Albums -> target.data.ids.forEach { handle(Command.Unpin(CommandUnpinInner(PinTarget.Album(PinTargetAlbumInner(it))))) }
                is ActionTarget.Playlists -> target.data.ids.forEach { handle(Command.Unpin(CommandUnpinInner(PinTarget.Playlist(PinTargetPlaylistInner(it))))) }
                else -> trackIds.forEach { handle(Command.Unpin(CommandUnpinInner(PinTarget.Track(PinTargetTrackInner(it))))) }
            }
            id == ActionIds.REMOVE_FROM_QUEUE -> (target as? ActionTarget.QueueItems)?.let { handle(Command.RemoveQueueItems(CommandRemoveQueueItemsInner(it.data.keys))) }
            id == ActionIds.DELETE_PLAYLIST -> (target as? ActionTarget.Playlists)?.data?.ids?.forEach { handle(Command.DeletePlaylist(CommandDeletePlaylistInner(it))) }
            id == ActionIds.REMOVE_PLAYLIST_DUPLICATES -> (target as? ActionTarget.Playlists)?.data?.ids?.singleOrNull()?.let { handle(Command.RemovePlaylistDuplicates(CommandRemovePlaylistDuplicatesInner(it))) }
            id == ActionIds.DUPLICATE_PLAYLIST -> (target as? ActionTarget.Playlists)?.data?.ids?.singleOrNull()?.let { handle(Command.DuplicatePlaylist(CommandDuplicatePlaylistInner(it))) }
            id == ActionIds.DELETE_SAVED_QUEUE -> (target as? ActionTarget.SavedQueue)?.let { handle(Command.DeleteSavedQueue(CommandDeleteSavedQueueInner(it.data.id))) }
            id == ActionIds.RESTORE_SAVED_QUEUE -> (target as? ActionTarget.SavedQueue)?.let { handle(Command.RestoreSavedQueue(CommandRestoreSavedQueueInner(it.data.id))) }
            id == ActionIds.PIN_SAVED_QUEUE -> (target as? ActionTarget.SavedQueue)?.let { handle(Command.PinSavedQueue(CommandPinSavedQueueInner(it.data.id, true))) }
            id == ActionIds.UNPIN_SAVED_QUEUE -> (target as? ActionTarget.SavedQueue)?.let { handle(Command.PinSavedQueue(CommandPinSavedQueueInner(it.data.id, false))) }
            id == ActionIds.SAVE_QUEUE_AS_PLAYLIST -> handle(Command.SaveQueueAsPlaylist(CommandSaveQueueAsPlaylistInner((target as? ActionTarget.SavedQueue)?.data?.id, context?.label ?: "Queue")))
            id == ActionIds.TOGGLE_PLAY -> handle(Command.TogglePlay)
            id == ActionIds.NEXT -> handle(Command.Next)
            id == ActionIds.PREVIOUS -> handle(Command.Previous)
            id == ActionIds.SHUFFLE -> handle(Command.SetShuffle(CommandSetShuffleInner(!shuffle)))
            id == ActionIds.REPEAT -> handle(Command.MediaSessionCommand(CommandMediaSessionCommandInner(MediaSessionAction.Repeat, null)))
            id == ActionIds.AUTOPLAY -> handle(Command.SetAutoplay(CommandSetAutoplayInner(!autoplay)))
            id == ActionIds.HANDOFF -> handle(Command.OpenHandoffPicker)
            id == ActionIds.PIN_TO_LIBRARY || id == ActionIds.UNPIN_FROM_LIBRARY -> libraryPinOf(target)?.let { (kind, pid) ->
                val others = libraryPins().filterNot { it.kind == kind && it.id == pid }
                val next = if (id == ActionIds.PIN_TO_LIBRARY) others + LibraryPinEntry(kind, pid, if (kind == "track") "play" else "open") else others
                setSetting(SettingKeys.LIBRARY_PINS, kotlinx.serialization.json.JsonArray(next.map { it.toJson() }).toString())
            }
            else -> emit(Event.Error(EventErrorInner(ErrorKind.Internal, "unknown action '$actionId'", null)))
        }
    }

    /** The core's alias table, so desktop-style ids still work on input. */
    private fun canonical(id: String): String = when {
        id.startsWith("rate.") -> "rate" + id.removePrefix("rate.")
        id == "track.love" || id == "ms.love" -> ActionIds.LOVE
        id == "track.unlove" -> ActionIds.UNLOVE
        id == "transport.play" || id == "transport.togglePlay" || id == "ms.play" -> ActionIds.TOGGLE_PLAY
        id.startsWith("transport.") -> id.removePrefix("transport.").let { if (it == "seekBack") "seekBackward" else if (it == "toggleAutoplay") "autoplay" else it }
        id.startsWith("ms.") -> id.removePrefix("ms.")
        id == "ui.removeDownload" -> ActionIds.UNPIN
        id == "ui.delete" -> "remove"
        id == "ui.playOn" -> ActionIds.HANDOFF
        id.startsWith("ui.") -> id.removePrefix("ui.")
        else -> id
    }

    /** One `library.pins` entry, as the core's `LibraryPin`. */
    private data class LibraryPinEntry(val kind: String, val id: String, val tap: String) {
        fun toJson() = kotlinx.serialization.json.JsonObject(mapOf("kind" to kotlinx.serialization.json.JsonPrimitive(kind), "id" to kotlinx.serialization.json.JsonPrimitive(id), "tap" to kotlinx.serialization.json.JsonPrimitive(tap)))
    }

    private fun libraryPins(): List<LibraryPinEntry> = runCatching {
        (kotlinx.serialization.json.Json.parseToJsonElement(settings[SettingKeys.LIBRARY_PINS]?.value ?: "[]") as kotlinx.serialization.json.JsonArray).mapNotNull { e ->
            val o = e as? kotlinx.serialization.json.JsonObject ?: return@mapNotNull null
            val kind = (o["kind"] as? kotlinx.serialization.json.JsonPrimitive)?.content ?: return@mapNotNull null
            val id = (o["id"] as? kotlinx.serialization.json.JsonPrimitive)?.content ?: return@mapNotNull null
            LibraryPinEntry(kind, id, (o["tap"] as? kotlinx.serialization.json.JsonPrimitive)?.content ?: "open")
        }
    }.getOrDefault(emptyList())

    /** The single album, artist, playlist or song a target names, as a pin kind and id. */
    private fun libraryPinOf(target: ActionTarget): Pair<String, String>? = when (target) {
        is ActionTarget.Albums -> target.data.ids.singleOrNull()?.let { "album" to it }
        is ActionTarget.Artists -> target.data.ids.singleOrNull()?.let { "artist" to it }
        is ActionTarget.Playlists -> target.data.ids.singleOrNull()?.let { "playlist" to it }
        is ActionTarget.Tracks -> target.data.tracks.singleOrNull()?.let { "track" to it.id }
        else -> null
    }

    private fun actionsFor(surface: String, target: ActionTarget): List<ActionDescriptor> {
        fun d(id: String, label: String, icon: String, category: String, undoable: Boolean = true, destructive: Boolean = false, enabled: Boolean = true) =
            ActionDescriptor(id, label, icon, category, enabled, null, undoable, destructive)
        // As the core's `visible` hook: "Add to queue" only with the Queue section setting on.
        val addToQueue = if (queueSection) listOf(d(ActionIds.ADD_TO_QUEUE, "Add to queue", "queue_music", "queue")) else emptyList()
        // And Shuffle isn't offered for one song: shuffling it is just playing it.
        val shuffle = if (target is ActionTarget.Tracks && target.data.tracks.size == 1) emptyList() else listOf(d(ActionIds.PLAY_SHUFFLED, "Shuffle play", "shuffle", "playback"))
        val library = listOf(
            d(ActionIds.PLAY, "Play", "play_arrow", "playback"), *shuffle.toTypedArray(),
            d(ActionIds.PLAY_NEXT, "Play next", "playlist_play", "queue"), *addToQueue.toTypedArray(), d(ActionIds.PLAY_LATER, "Play later", "playlist_add", "queue"),
            d(ActionIds.PREVIEW, "Preview", "headphones", "playback", undoable = false, enabled = (target is ActionTarget.Tracks && target.data.tracks.size == 1) || (target is ActionTarget.QueueItems && target.data.keys.size == 1)),
            d(ActionIds.ADD_TO_PLAYLIST, "Add to playlist", "playlist_add", "library", undoable = false),
            d(ActionIds.STASH, "Stash", "stash", "queue", undoable = false),
            d(ActionIds.LOVE, "Love", "favorite", "library"), d(ActionIds.UNLOVE, "Unlove", "heart_minus", "library"),
            d(ActionIds.rate(5), "Rate 5", "star", "library"), d(ActionIds.rate(4), "Rate 4", "star", "library"), d(ActionIds.rate(3), "Rate 3", "star", "library"),
            d(ActionIds.rate(2), "Rate 2", "star", "library"), d(ActionIds.rate(1), "Rate 1", "star", "library"), d(ActionIds.rate(0), "Clear rating", "star_outline", "library"),
            d(ActionIds.DOWNLOAD, "Download", "download", "offline", undoable = false), d(ActionIds.UNPIN, "Remove download", "download_done", "offline", undoable = false, destructive = true),
        )
        val pin = libraryPinOf(target)
        val pinned = pin != null && libraryPins().any { it.kind == pin.first && it.id == pin.second }
        val pins = if (target is ActionTarget.Tracks || target is ActionTarget.Albums || target is ActionTarget.Artists || target is ActionTarget.Playlists) listOf(
            d(ActionIds.PIN_TO_LIBRARY, "Pin to Library", "push_pin", "library", undoable = false, enabled = pin != null && !pinned),
            d(ActionIds.UNPIN_FROM_LIBRARY, "Unpin from Library", "keep_off", "library", undoable = false, enabled = pinned),
        ) else emptyList()
        val base: List<ActionDescriptor> = pins + when (target) {
            is ActionTarget.Tracks -> {
                val ids = target.data.tracks.map { it.id }
                library + listOf(
                    d(ActionIds.REMOVE_FROM_STASH, "Remove from stash", "remove", "queue", enabled = stash.any { it.second in ids }),
                    d(ActionIds.GO_TO_ALBUM, "Go to album", "album", "navigation", undoable = false),
                    d(ActionIds.GO_TO_ARTIST, "Go to artist", "artist", "navigation", undoable = false),
                )
            }
            is ActionTarget.Albums -> library + listOf(d(ActionIds.GO_TO_ARTIST, "Go to artist", "artist", "navigation", undoable = false))
            is ActionTarget.Artists -> library
            is ActionTarget.Playlists -> {
                // As the core's enabled hooks (actions/defs.rs): editing needs them all to be the user's own.
                val rows = target.data.ids.mapNotNull { id -> this.library.playlists.firstOrNull { it.id == id } }
                val mine = rows.isNotEmpty() && rows.size == target.data.ids.size && rows.all { it.isMine }
                val one = target.data.ids.size == 1
                val songsEditable = mine && one && rows.none { it.isSmart }
                val folders = settings[SettingKeys.LIBRARY_PLAYLIST_FOLDERS]?.value?.trim() == "true"
                library + listOf(
                    d(ActionIds.EDIT_PLAYLIST, "Edit details", "edit", "library", undoable = false, enabled = mine && one),
                    d(ActionIds.CHANGE_PLAYLIST_COVER, "Change cover", "image", "library", undoable = false, enabled = mine && one),
                    d(ActionIds.MOVE_TO_FOLDER, "Move to folder", "drive_file_move", "library", undoable = false, enabled = mine && folders),
                    d(ActionIds.SORT_PLAYLIST, "Sort playlist", "sort", "library", undoable = false, enabled = songsEditable),
                    d(ActionIds.REMOVE_PLAYLIST_DUPLICATES, "Remove duplicates", "filter_none", "library", enabled = songsEditable),
                    d(ActionIds.DUPLICATE_PLAYLIST, "Duplicate playlist", "content_copy", "library", undoable = false, enabled = one),
                    d(ActionIds.DELETE_PLAYLIST, "Delete playlist", "delete_forever", "library", undoable = false, destructive = true, enabled = mine),
                )
            }
            is ActionTarget.QueueItems -> listOf(d(ActionIds.REMOVE_FROM_QUEUE, "Remove from queue", "remove_from_queue", "queue"), d(ActionIds.PLAY_NEXT, "Play next", "playlist_play", "queue"),
                *addToQueue.toTypedArray(), d(ActionIds.PLAY_LATER, "Play later", "playlist_add", "queue"),
                d(ActionIds.PREVIEW, "Preview", "headphones", "playback", undoable = false, enabled = target.data.keys.size == 1),
                d(ActionIds.ADD_TO_PLAYLIST, "Add to playlist", "playlist_add", "library", undoable = false), d(ActionIds.LOVE, "Love", "favorite", "library"), d(ActionIds.UNLOVE, "Unlove", "heart_minus", "library"),
                *(5 downTo 0).map { d(ActionIds.rate(it), if (it == 0) "Clear rating" else "Rate $it", if (it == 0) "star_outline" else "star", "library") }.toTypedArray(),
                d(ActionIds.DOWNLOAD, "Download", "download", "offline", undoable = false),
                d(ActionIds.GO_TO_ALBUM, "Go to album", "album", "navigation", undoable = false), d(ActionIds.GO_TO_ARTIST, "Go to artist", "artist", "navigation", undoable = false))
            is ActionTarget.SavedQueue -> listOf(d(ActionIds.RESTORE_SAVED_QUEUE, "Restore", "history", "queue"), d(ActionIds.PIN_SAVED_QUEUE, "Pin", "push_pin", "queue"), d(ActionIds.UNPIN_SAVED_QUEUE, "Unpin", "keep_off", "queue"),
                d(ActionIds.SAVE_QUEUE_AS_PLAYLIST, "Save as playlist", "playlist_add_check", "queue", undoable = false), d(ActionIds.DELETE_SAVED_QUEUE, "Delete", "delete_forever", "queue", undoable = false, destructive = true))
            ActionTarget.None, is ActionTarget.Rows -> emptyList()
        }
        val order = actionOrders[surface]?.takeIf { it.isNotEmpty() } ?: return base
        return base.sortedBy { order.indexOf(it.id).let { i -> if (i < 0) Int.MAX_VALUE else i } }
    }

    // -- queries -----------------------------------------------------------------------------------
    private fun answer(q: Query): QueryResult = when (q) {
        Query.Snapshot -> QueryResult.SnapshotResult(snapshot())
        Query.Account -> QueryResult.Account(account)
        Query.SignOutPreview -> if (signOutPreviewFails) error("sign-out preview unavailable") else QueryResult.SignOutPreview(signOutPreview())
        // The fake never sends YtmJsRequest.
        Query.YtmJsHostScript -> QueryResult.Text("")
        is Query.Tracks -> {
            val all = q.data.filter?.let { f -> library.tracks.filter { matches(it, f) } } ?: library.tracks
            val sorted = library.sorted(all, q.data.sort, q.data.descending)
            val off = q.data.page.offset.toInt()
            QueryResult.Tracks(TrackPage(sorted.drop(off).take(q.data.page.limit.toInt()), off.toUInt(), sorted.size.toUInt()))
        }
        is Query.TrackCount -> QueryResult.Count((q.data.filter?.let { f -> library.tracks.count { matches(it, f) } } ?: library.tracks.size).toUInt())
        is Query.Track -> QueryResult.TrackDetail(library.track(q.data.track.id))
        Query.HomeShelves -> QueryResult.HomeShelves(homeShelves())
        is Query.TracksByIds -> QueryResult.TrackList(q.data.tracks.mapNotNull { library.track(it.id) })
        is Query.Albums -> {
            val exclude = q.data.exclude.orEmpty().toSet()
            val all = library.albums.filter { (q.data.artist_id == null || it.artistId == q.data.artist_id) && (q.data.genre == null || it.genre == q.data.genre) && it.id !in exclude }
            val sorted = library.sortedAlbums(all, q.data.sort, q.data.descending)
            val off = q.data.page.offset.toInt()
            QueryResult.Albums(AlbumPage(sorted.drop(off).take(q.data.page.limit.toInt()), off.toUInt(), sorted.size.toUInt()))
        }
        is Query.AlbumCount -> QueryResult.Count(library.albums.count { (q.data.artist_id == null || it.artistId == q.data.artist_id) && (q.data.genre == null || it.genre == q.data.genre) }.toUInt())
        is Query.Album -> QueryResult.AlbumDetail(library.album(q.data.id))
        is Query.AlbumTracks -> QueryResult.TrackList(library.albumTracks(q.data.id))
        is Query.AlbumsOfTracks -> {
            val all = q.data.filter?.let { f -> library.tracks.filter { matches(it, f) } } ?: library.tracks
            val albums = library.sorted(all, q.data.sort, q.data.descending).mapNotNull { it.albumId }.distinct().mapNotNull { library.album(it) }
            QueryResult.Albums(AlbumPage(albums.take(q.data.limit.toInt()), 0u, albums.size.toUInt()))
        }
        is Query.Artists -> {
            val exclude = q.data.exclude.orEmpty().toSet()
            val sorted = library.sortedArtists(library.artists.filter { it.id !in exclude }, q.data.sort ?: SortOrder.Default, q.data.descending ?: false)
            val off = q.data.page.offset.toInt()
            QueryResult.Artists(ArtistPage(sorted.drop(off).take(q.data.page.limit.toInt()), off.toUInt(), sorted.size.toUInt()))
        }
        is Query.Artist -> QueryResult.ArtistDetail(library.artist(q.data.id))
        is Query.ArtistAppearsOn -> {
            val id = q.data.id
            val on = library.tracks.filter { t -> t.artistId == id || t.artists.orEmpty().any { it.id == id } }.mapNotNull { it.albumId }.toSet()
            val items = library.sortedAlbums(library.albums.filter { it.artistId != id && it.id in on }, SortOrder.Year, true)
            QueryResult.Albums(AlbumPage(items, 0u, items.size.toUInt()))
        }
        // Made-up Last.fm details, so the song info and artist pages have something to show.
        is Query.ArtistInfo -> QueryResult.ExternalInfo(library.artist(q.data.id)?.let { a ->
            ExternalInfo(text = "${a.name} make quiet, close-miked songs about leaving and coming home. They met at a ferry terminal, missed the last boat and wrote the first three songs before morning. Most of what followed was recorded in borrowed rooms, with whoever was passing through on the second chair.", lastFmUrl = "https://www.last.fm/music/${a.name.replace(' ', '+')}",
                similarArtists = library.artists.filter { it.id != a.id }.take(5))
        })
        is Query.AlbumInfo -> QueryResult.ExternalInfo(library.album(q.data.id)?.let { al -> ExternalInfo(text = "${al.name} was recorded over two winters with the windows open. The street gets into nearly every take: a tram bell under the second chorus, rain on the skylight, a neighbour learning the accordion. The band kept all of it and mixed the record at night, so that what you hear is the building as much as the songs.", lastFmUrl = "https://www.last.fm/music/${(al.artist ?: al.name).replace(' ', '+')}") })
        is Query.ArtistTopSongs -> QueryResult.TrackList(library.artistAlbums(q.data.id).flatMap { library.albumTracks(it.id) }.sortedByDescending { it.playCount }.take(q.data.count.toInt()))
        is Query.Genres -> QueryResult.Genres(library.genres.toList())
        is Query.Playlists -> QueryResult.Playlists(library.playlists.toList())
        is Query.Playlist -> QueryResult.PlaylistDetail(library.playlist(q.data.id))
        is Query.PlaylistTracks -> {
            val ids = library.playlistTracks[q.data.id] ?: emptyList()
            val off = q.data.page.offset.toInt()
            QueryResult.Tracks(TrackPage(ids.drop(off).take(q.data.page.limit.toInt()).mapNotNull { library.track(it) }, off.toUInt(), ids.size.toUInt()))
        }
        is Query.PlaylistMembership -> QueryResult.Membership(playlistMembership(q.data.tracks.map { it.id }))
        is Query.Search -> search(q.data)
        Query.Queue -> QueryResult.Queue(queueView())
        is Query.QueueRange -> QueryResult.Queue(queueView(q.data.start.toInt(), q.data.count.toInt().coerceAtMost(2 * QUEUE_VIEW_SIDE + 1)))
        Query.SavedQueues -> QueryResult.SavedQueues(shownSaved())
        Query.Stash -> QueryResult.StashItems(stashItems())
        is Query.AlbumResume -> QueryResult.AlbumResumeState(albumResumePoint(q.data.id))
        is Query.Lyrics -> QueryResult.LyricsResult(lyricsFor(q.data.track_id))
        is Query.Related -> {
            val seed = library.track(q.data.track_id)
            QueryResult.Related((0 until q.data.count.toInt()).map { i ->
                val t = library.tracks[((seed?.id?.drop(1)?.toIntOrNull() ?: 0) * 13 + i * 41) % library.tracks.size]
                RelatedTrack(t.toSummary(), if (i % 3 == 0) AutoplayProvider.SimilarSongs else AutoplayProvider.SonicSimilarity, 0.95 - i * 0.05, "Similar to ${seed?.title}")
            })
        }
        is Query.Stats -> stats(q.data.period_days.toInt())
        is Query.RecentlyPlayed -> QueryResult.History(playHistory.take(q.data.limit.toInt()))
        Query.Jobs -> QueryResult.Jobs(jobs.toList())
        Query.Problems -> QueryResult.Problems(problems.toList())
        Query.Pins -> QueryResult.Pins(shownPins())
        Query.Storage -> QueryResult.Storage(storage)
        Query.Filters -> QueryResult.Filters(filters.toList())
        is Query.FilterPreview -> {
            val matched = evaluateFilter(q.data.filter)
            val local = fields(q.data.filter.root).filter { it in localOnly }.distinct()
            QueryResult.Preview(FilterPreview(matched.size.toUInt(), FilterCapability(local.isEmpty(), local), matched.take(5).map { it.toSummary() }))
        }
        Query.Settings -> QueryResult.Settings(settings.values.toList())
        is Query.Setting -> QueryResult.SettingDetail(settings[q.data.key])
        Query.AudioSettings -> QueryResult.Audio(audio)
        Query.Transitions -> QueryResult.Transitions(transitions)
        is Query.TrackAnalysis -> QueryResult.Analysis(null)
        Query.OutputDevices -> QueryResult.OutputDevices(listOf(OutputDevice("default", "Phone speaker", true)))
        Query.Connection -> QueryResult.Connection(connection)
        Query.Devices -> QueryResult.Devices(devices.toList())
        Query.UndoState -> QueryResult.Undo(undoState())
        is Query.Actions -> QueryResult.Actions(actionsFor(q.data.surface, resolveRows(q.data.target)))
        is Query.ResolveTarget -> QueryResult.Target(resolveRows(q.data.target))
        is Query.TargetCount -> QueryResult.Count(when (val t = resolveRows(q.data.target)) {
            is ActionTarget.Tracks -> t.data.tracks.size
            is ActionTarget.QueueItems -> t.data.keys.size
            is ActionTarget.Albums -> t.data.ids.size
            is ActionTarget.Artists -> t.data.ids.size
            is ActionTarget.Playlists -> t.data.ids.size
            is ActionTarget.SavedQueue -> 1
            else -> 0
        }.toUInt())
        is Query.RowIndices -> {
            // The list's rows in order, then the picked ones' positions (as resolveRows picks them).
            val ids = when (val every = resolveRows(ActionTarget.Rows(ActionTargetRowsInner(q.data.list, RowSelection(all = true))))) {
                is ActionTarget.Tracks -> every.data.tracks.map { it.id }
                is ActionTarget.Albums -> every.data.ids
                is ActionTarget.Artists -> every.data.ids
                else -> emptyList()
            }
            val rows = q.data.rows
            fun keep(i: Int, id: String) = rows.exclude.orEmpty().none { it == id } &&
                (rows.all == true || rows.ranges.orEmpty().any { i.toUInt() >= it.start && i.toUInt() < it.end } || rows.include.orEmpty().any { it == id })
            QueryResult.Indices(ids.indices.filter { keep(it, ids[it]) }.map { it.toUInt() })
        }
        is Query.Menu -> QueryResult.Menu(FakeMenu.layout(actionsFor("contextMenu", resolveRows(q.data.target)), resolveRows(q.data.target), q.data.screen ?: MenuScreen.List,
            q.data.app_items.orEmpty(), q.data.extras?.toInt() ?: 0, FakeMenu.parseOverrides(FakeMenu.parse(settings[SettingKeys.MENU_OVERRIDES]?.value))))
        Query.MenuItems -> QueryResult.MenuItems(FakeMenu.itemsInfo(FakeMenu.parseOverrides(FakeMenu.parse(settings[SettingKeys.MENU_OVERRIDES]?.value))))
        Query.Shortcuts -> QueryResult.Shortcuts(emptyList())
        is Query.Artwork -> QueryResult.Path(artworkFile?.invoke(q.data.id, q.data.size.toInt()))
        is Query.MediaSource -> QueryResult.Source(library.track(q.data.track_id)?.let { MediaSource("k", it.toSummary(), "https://music.example.net/rest/stream?id=${it.id}", hashMapOf(), "audio/flac", -3.0, false) })
        Query.Diagnostics -> QueryResult.Text("Hocket fake core\ndevice=$deviceId\nserver=${account?.url}\ntracks=${library.tracks.size}\n")
        Query.RoomDiagnostics -> error("RoomDiagnostics is answered by query()")
        Query.ReportUpload -> QueryResult.ReportUpload(reportUpload)
        is Query.ConfigDocument -> QueryResult.Text(configDocument(q.data.include_secrets))
        Query.SetupSettings -> QueryResult.Text(setupSettings())
        is Query.ShareLinks -> QueryResult.ShareLinks(shareLinks(resolveRows(q.data.target), q.data.whole_albums, q.data.service))
        is Query.ExportAudio -> QueryResult.AudioFile(null)
        Query.Shares -> QueryResult.Shares(shares())
        is Query.UpdateShare -> changeShares(q.data.id) { list -> list.map { if (it.id == q.data.id) it.copy(description = q.data.description.trim(), expires = q.data.expires ?: it.expires) else it } }
        is Query.RevokeUnopenedShares -> {
            val ids = q.data.ids.toSet()
            QueryResult.Shares(shares().filterNot { it.visitCount == 0u && it.id in ids }.also { publicShares = it })
        }
        is Query.DeleteShare -> changeShares(q.data.id) { list -> list.filter { it.id != q.data.id } }
    }

    /** As the native core: every playlist, in name order, with the indices holding any of [trackIds]. */
    /** Like the core's: Continue listening, then the account's Recently added, Most played and Recently played. */
    private fun homeShelves(): List<HomeShelf> {
        val accountId = account?.id ?: serverId
        fun shelf(id: String, title: String, albums: List<Album>, on: Boolean, owner: String?) =
            HomeShelf(id, owner, title, HomeShelfKind.Albums, albums.take(20), emptyList(), emptyList(), on)
        val recent = library.albums.take(6)
        return listOf(
            shelf("hocket/continueListening", "Continue listening", recent, true, null),
            shelf("$accountId/recentlyAdded", "Recently added", library.sortedAlbums(library.albums, SortOrder.DateAdded, true), true, accountId),
            shelf("$accountId/mostPlayed", "Most played", library.sortedAlbums(library.albums, SortOrder.PlayCount, true), false, accountId),
            shelf("$accountId/recentlyPlayed", "Recently played", recent, false, accountId),
        )
    }

    private fun playlistMembership(trackIds: List<TrackId>): List<PlaylistMembership> {
        val wanted = trackIds.toSet()
        return library.playlists.sortedBy { it.name.lowercase() }.map { p ->
            val entries = library.playlistTracks[p.id].orEmpty().withIndex().filter { it.value in wanted }.map { PlaylistEntryRef(it.value, it.index.toUInt()) }
            PlaylistMembership(p.id, entries, synced = true)
        }
    }

    private fun search(q: QuerySearchInner): QueryResult {
        val needle = q.query.trim().lowercase()
        val limit = q.limit.toInt()
        val tracks = if (needle.isEmpty()) emptyList() else library.tracks.filter { it.title.lowercase().contains(needle) || it.artist?.lowercase()?.contains(needle) == true }.take(limit)
        val albums = if (needle.isEmpty()) emptyList() else library.albums.filter { it.name.lowercase().contains(needle) || it.artist?.lowercase()?.contains(needle) == true }.take(limit)
        val artists = if (needle.isEmpty()) emptyList() else library.artists.filter { it.name.lowercase().contains(needle) }.take(limit)
        val playlists = if (needle.isEmpty()) emptyList() else library.playlists.filter { it.name.lowercase().contains(needle) }.take(limit)
        val local = SearchResults(q.request_id, q.query, tracks.map { it.toSummary() }, albums, artists, playlists, false, lyricHits(needle, limit))
        // Like the core: a request asking for server results gets exactly one server batch, empty
        // when the server isn't asked (setting off, blank query, local results already full,
        // offline, data saver on a metered network), so the caller can stop waiting.
        if (q.include_server) {
            val wanted = settings[SettingKeys.SEARCH_INCLUDE_SERVER]?.value?.trim() == "true" &&
                needle.isNotEmpty() && tracks.size < limit &&
                network?.kind != NetworkKind.Offline &&
                !(settings[SettingKeys.NETWORK_DATA_SAVER]?.value?.trim() == "true" && network?.metered == true)
            scope.launch {
                // "Server" results: a handful of extra matches the mirror wouldn't have yet.
                val extra = if (wanted) {
                    if (timers) delay(700)
                    library.tracks.filter { it.album?.lowercase()?.contains(needle) == true && it !in tracks }.take(6)
                } else emptyList()
                emit(Event.SearchResults(EventSearchResultsInner(SearchResults(q.request_id, q.query, extra.map { it.toSummary() }, emptyList(), emptyList(), emptyList(), true))))
            }
        }
        return QueryResult.Search(local)
    }

    /** Phrases from lyrics this fake has cached (songs it pretends were played). */
    private fun lyricHits(needle: String, limit: Int): List<LyricHit> {
        if (needle.isEmpty()) return emptyList()
        val out = ArrayList<LyricHit>()
        for (t in library.tracks) {
            val lyrics = library.lyricsByTrack[t.id] ?: continue
            val lines = lyrics.lines
            for (i in lines.indices) {
                val text = lines[i].text
                val here = text.lowercase().indexOf(needle)
                if (here >= 0) {
                    out += LyricHit(t.toSummary(), text, here.toUInt(), (here + needle.length).toUInt(), lines[i].startMs)
                    break
                }
                if (i + 1 < lines.size) {
                    val joined = text + "\n" + lines[i + 1].text
                    val at = joined.lowercase().indexOf(needle)
                    if (at >= 0) {
                        out += LyricHit(t.toSummary(), joined, at.toUInt(), (at + needle.length).toUInt(), lines[i].startMs)
                        break
                    }
                }
            }
            if (out.size >= limit) break
        }
        return out
    }

    private fun stats(days: Int): QueryResult {
        val since = now() - days * 86_400_000.0
        val plays = playHistory.filter { it.playedAt >= since }
        val byTrack = plays.groupBy { it.track.id }.entries.sortedByDescending { it.value.size }
        val byAlbum = plays.groupBy { it.track.albumId }.entries.sortedByDescending { it.value.size }
        val byArtist = plays.groupBy { library.track(it.track.id)?.artistId }.entries.sortedByDescending { it.value.size }
        val hours = IntArray(24); val weekdays = IntArray(7)
        plays.forEachIndexed { i, p -> hours[((p.playedAt / 3_600_000).toLong() % 24).toInt()]++; weekdays[((p.playedAt / 86_400_000).toLong() % 7).toInt()]++ }
        return QueryResult.Stats(ListeningStats(days.toUInt(), plays.size.toUInt(), plays.sumOf { it.playedMs.toDouble() },
            byTrack.take(10).map { it.value.first().track }, byAlbum.take(10).mapNotNull { it.key?.let(library::album) }, byArtist.take(10).mapNotNull { it.key?.let(library::artist) },
            hours.map { it.toUInt() }, weekdays.map { it.toUInt() }))
    }

    companion object {
        private const val ANON_YTM = "ytm:anon"
        /** Rows the queue view carries on each side of the pointer, as the core's `QUEUE_VIEW_BEFORE` / `_AFTER`. */
        const val QUEUE_VIEW_SIDE = 100
        /** The core's protocol constants (`HISTORY_CAP`, `MAX_QUEUE_LEN`; "Limits" in docs/design.md). */
        const val HISTORY_CAP = 5000
        const val MAX_QUEUE_LEN = 10_000
        /** Unpinned saved queues the session document keeps; `queue.savedCap` is how many are shown. */
        const val SAVED_KEPT = 50
        /** The core's automatic stream-cache budget on a roomy volume: min(2 GiB, 10% of the space). */
        const val AUTO_CACHE_BUDGET = 2.0 * 1024 * 1024 * 1024
        const val BUILTIN_AVAILABLE_OFFLINE = "builtin:available-offline"

        /** Whether a cookie header holds a YouTube session, as the core's `Cookies::sapisid`: a non-empty `SAPISID` or `__Secure-3PAPISID`. */
        fun hasYoutubeSession(cookies: String): Boolean = cookies.split(';').map { it.trim() }.any { part ->
            val name = part.substringBefore('=', "")
            (name == "SAPISID" || name == "__Secure-3PAPISID") && part.substringAfter('=').isNotEmpty()
        }

        /** A join key as the core's `JoinKey::parse` takes it: 32 bytes in hex. */
        private val JOIN_KEY = Regex("[0-9a-fA-F]{64}")
        private val IPV4 = Regex("""(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})""")

        /**
         * Why the core's `connect::auth::coordinator_url_check` refuses [url] (its words), or null when
         * it may be used: `wss://` anywhere; `ws://` to a loopback host always, to a private one only
         * with [allowInsecure] (`connect.allowInsecureCoordinator`), never to a public one.
         */
        fun coordinatorUrlProblem(url: String, allowInsecure: Boolean): String? {
            val u = runCatching { java.net.URI(url) }.getOrElse { return it.message ?: "not a URL" }
            if (u.rawUserInfo != null) return "coordinator URL must not contain credentials"
            val host = u.host?.takeIf { it.isNotEmpty() } ?: return "coordinator URL needs a host"
            return when (u.scheme?.lowercase()) {
                "wss" -> null
                "ws" -> when {
                    hostIsLoopback(host) -> null
                    hostIsPrivate(host) -> if (allowInsecure) null else "ws:// to a private host needs connect.allowInsecureCoordinator"
                    else -> "coordinator URL must be wss:// (ws:// only on the local network)"
                }
                else -> "expected a wss:// URL"
            }
        }

        /** An IP literal (IPv6 with or without its brackets) as an address, or null for a name; never a DNS lookup. */
        private fun ipLiteral(host: String): java.net.InetAddress? {
            val h = host.removePrefix("[").removeSuffix("]")
            val v4 = IPV4.matchEntire(h)
            return when {
                v4 != null -> v4.groupValues.drop(1).map { it.toInt() }.takeIf { o -> o.all { it in 0..255 } }
                    ?.let { o -> java.net.InetAddress.getByAddress(ByteArray(4) { o[it].toByte() }) }
                ':' in h -> runCatching { java.net.InetAddress.getByName(h) }.getOrNull()
                else -> null
            }
        }

        private fun domain(host: String) = host.trimEnd('.').lowercase()

        private fun hostIsLoopback(host: String): Boolean = ipLiteral(host)?.isLoopbackAddress
            ?: domain(host).let { it == "localhost" || it.endsWith(".localhost") }

        /** As the core's `host_is_private`: loopback, RFC 1918, link-local, CGNAT, unique-local, multicast, LAN-only names. */
        private fun hostIsPrivate(host: String): Boolean {
            val ip = ipLiteral(host)
                ?: return domain(host).let { d -> d == "localhost" || listOf(".localhost", ".local", ".lan", ".home.arpa", ".internal").any(d::endsWith) }
            if (ip.isLoopbackAddress || ip.isLinkLocalAddress || ip.isAnyLocalAddress || ip.isMulticastAddress) return true
            val b = ip.address.map { it.toInt() and 0xff }
            return if (b.size == 4) b[0] == 10 || (b[0] == 172 && b[1] in 16..31) || (b[0] == 192 && b[1] == 168) || b[0] == 0 ||
                b == listOf(255, 255, 255, 255) || (b[0] == 100 && b[1] in 64..127)
            else (b[0] and 0xfe) == 0xfc
        }
        /** The id the fake core's report uploads end with. */
        const val FAKE_REPORT_ID = "R-20261101-test"
        /** The core's English texts for the offline PlayerNotices (core/handlers/cache.rs); platforms match on the code. */
        const val OFFLINE_SKIPPING = "Offline: skipping tracks that aren't downloaded or cached"
        const val OFFLINE_NOTHING = "Nothing in the queue is available offline"
        fun defaultBands() = listOf(31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0).map { EqBand(it, 0.0, 1.0) }
    }
}
