package app.hocket.playback

import android.content.Intent
import android.os.Binder
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import androidx.core.content.ContextCompat
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaLibraryService
import app.hocket.core.CoreHandle
import app.hocket.core.SettingKeys
import app.hocket.core.Commands
import app.hocket.core.api.BackendCommand
import app.hocket.core.api.Command
import app.hocket.core.api.Event
import app.hocket.core.api.Renderer
import app.hocket.playback.pebble.PebbleBridge
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/**
 * The Media3 [MediaLibraryService] that owns the process's core.
 *
 * - Creates the core (or the fake) through [CoreHost] and forwards its events:
 *   `Event.Backend` -> [ExoBackend], `Event.MediaSession` and `Event.QueueChanged` ->
 *   [MediaSessionBridge] (the session's state and its queue timeline).
 * - Publishes the library to other apps (Android Auto, Wear, Assistant, `MediaBrowser`s) through
 *   [LibraryBrowser] on the first server, telling subscribed browsers when it changes, only while
 *   "Allow control by other apps" (`media.externalControl`, [ExternalControl]) is on or the app has
 *   notification access.
 * - Registers the [NetworkMonitor] and [BatterySaverMonitor].
 * - Feeds [ConnectRoutes] (devices, lease owner, session state) so that while another device plays
 *   the session reports remote playback and [ConnectRouteProvider] names that device as the output;
 *   holds the app's MediaRouter2 discovery preference ([ConnectRouteDiscovery], API 30+).
 * - Stays a foreground service (type `mediaPlayback`) while the media session says something is
 *   playing; Media3 handles the notification and foreground promotion. That only happens for a
 *   session the service knows about: Media3 adds one when a controller connects through
 *   [onGetSession], but the UI binds for the core, not as a controller, so the session is added
 *   explicitly in [onCreate]. Without that there was no notification, no lock-screen or quick-settings
 *   controls, and no foreground promotion, so a backgrounded process could be killed mid-song.
 *   When nothing has played for
 *   [IDLE_TIMEOUT_MS] and no UI client is bound, it stops itself; a player that is still buffering
 *   or recovering from a network error ([ExoBackend.isBusy]) keeps it, whatever the session says,
 *   and so do running downloads and syncs ([BackgroundJobs]), which the app's `JobsService` keeps
 *   in the foreground (`dataSync`, bound here) once the app leaves the screen.
 * - Started by a media key (playback resumption from a stopped service), holds the foreground until
 *   Media3's playback notification takes over or it is clear nothing will play ([ForegroundHold]).
 * - Keeps the home-screen [NowPlayingWidget] in step with the session and the playing Connect device.
 * - Owns the [PebbleBridge] (the Pebble watchapp's phone side), fed the same events; the watch's
 *   messages reach it through [app.hocket.playback.pebble.PebbleListenerService], which binds here.
 * - Exposes a [LocalBinder] so the app process can obtain the [CoreHandle] by binding. Only the
 *   app's own bind counts as a UI client: the service is exported for Media3, so the bind intent
 *   carries [CoreHost.bindToken], which no other process can know.
 */
class PlaybackService : MediaLibraryService() {
    companion object {
        const val IDLE_TIMEOUT_MS = 5 * 60_000L
        /** The service starting itself so a resumption outlives the binding that asked for it. */
        const val ACTION_RESUME = "app.hocket.playback.RESUME"
        const val ACTION_BIND_CORE = "app.hocket.playback.BIND_CORE"
        const val EXTRA_BIND_TOKEN = "app.hocket.playback.BIND_TOKEN"
        /** Library changes arrive in bursts (a sync); browsers hear about them once they settle. */
        const val LIBRARY_NOTIFY_DEBOUNCE_MS = 2_000L
        /** How long a Cast session's end waits for the next session (switching receivers). */
        const val CAST_END_GRACE_MS = 3_000L
        /** How long it waits while the provider reconnects to the same receiver (its receiver app starts anew). */
        const val CAST_RECONNECT_GRACE_MS = 20_000L

        /**
         * True for this process's own core bind. `onBind` runs outside a binder transaction, so
         * `Binder.getCallingUid()` cannot tell callers apart; the per-process token can.
         */
        fun isLocalBind(intent: Intent?, token: String = CoreHost.bindToken): Boolean =
            intent?.action == ACTION_BIND_CORE && intent.getStringExtra(EXTRA_BIND_TOKEN) == token && intent.data == bindUri(token)

        /** Makes the in-process bind intent distinct from any other under `Intent.filterEquals`. */
        fun bindUri(token: String): android.net.Uri = android.net.Uri.parse("hocket-bind://core/$token")
    }

    inner class LocalBinder : Binder() {
        val core: CoreHandle get() = this@PlaybackService.core
        val service: PlaybackService get() = this@PlaybackService
    }

    lateinit var core: CoreHandle
        private set
    private lateinit var backend: ExoBackend
    private lateinit var bridge: MediaSessionBridge
    private lateinit var browser: LibraryBrowser
    private lateinit var network: NetworkMonitor
    private lateinit var battery: BatterySaverMonitor
    lateinit var pebble: PebbleBridge
        private set
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val main = Handler(Looper.getMainLooper())
    private var idleJob: Job? = null
    private var boundClients = 0
    private var clockOffsetMs = 0.0
    private var routeDiscovery: Any? = null
    private var serverId: String? = null
    private var libraryNotify: Job? = null
    /** The core's jobs as last reported: while [BackgroundJobs.active] has any, the core is busy even with nothing playing. */
    @Volatile private var jobs: List<app.hocket.core.api.Job> = emptyList()
    private val foregroundHold = ForegroundHold(this, scope) { isPlaybackOngoing }
    private val audioRoutes = AudioRouteLog(this)
    private var cast: CastController? = null
    /** The Cast receiver playback goes to, while a session is up. */
    private var casting: Renderer? = null
    private var lastSessionRoute: String? = null
    /** A session's end, held back briefly: switching receivers ends one session and starts the next. */
    private var castEnd: Runnable? = null

    override fun onCreate() {
        super.onCreate()
        core = CoreHost.acquire(this)
        PlaybackLog.i("service created")
        backend = ExoBackend(this, scope, ::dispatch)
        val launch = packageManager.getLaunchIntentForPackage(packageName)
        browser = LibraryBrowser(this, { core }, { serverId }, scope)
        val player = CoreSessionPlayer(Looper.getMainLooper(), ::dispatch, media = browser, artwork = { t -> t.coverArt?.let { ArtworkProvider.uri(this, it) } }, sessionArtwork = { ArtworkProvider.fileUri(this, it) })
        bridge = MediaSessionBridge(this, player, ::dispatch, launch, browser, scope, ExternalControl(this), ::holdForResumption)
        addSession(bridge.session)
        network = NetworkMonitor(
            this,
            ::dispatch,
            onConnectivity = { online -> main.post { backend.onConnectivityChanged(online) } },
            // Posted before onDestroy but run after: the player is released.
            onKind = { kind -> main.post { if (scope.isActive) backend.onNetworkKindChanged(kind) } },
        )
        battery = BatterySaverMonitor(this, ::dispatch)
        pebble = PebbleBridge(this, { core }, { serverId }, scope)
        // Subscribed before the snapshot is requested, so its `Started` cannot be missed. Collected
        // on the core's event thread (Unconfined), not main: only what [onEvent] or the watch act
        // on is posted, so position ticks, download and sync progress never wake the main looper.
        scope.launch(Dispatchers.Unconfined, start = CoroutineStart.UNDISPATCHED) {
            val gate = ServiceEventGate()
            // Posted before onDestroy cancelled [scope] but run after: the bridge and backend are released.
            core.events.collect { event ->
                // Read by the idle stop only, so job progress never needs the main thread.
                when (event) {
                    is Event.JobsChanged -> jobs = event.data.jobs
                    is Event.Started -> jobs = event.data.snapshot.jobs
                    is Event.Snapshot -> jobs = event.data.snapshot.jobs
                    else -> Unit
                }
                if (gate.admit(event)) main.post { if (scope.isActive) onEvent(event) }
            }
        }
        network.start()
        battery.start()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            routeDiscovery = runCatching { ConnectRouteDiscovery(this, CastDevices.provider?.routeFeatures(this).orEmpty()).also { it.start() } }
                .onFailure { PlaybackLog.w("route discovery unavailable: ${it.message}") }.getOrNull()
        }
        audioRoutes.start()
        startCast()
        core.dispatch(Command.RequestSnapshot)
        scheduleIdleStop()
    }

    private fun dispatch(command: Command) = core.dispatch(command)

    private fun onEvent(event: Event) {
        pebble.onEvent(event)
        when (event) {
            is Event.Backend -> if (core.kind == app.hocket.core.CoreKind.Native) onBackendCommand(event.data.command) else Unit
            is Event.MediaSession -> {
                applySession(event.data.state)
                if (event.data.state.isPlaying) idleJob?.cancel() else scheduleIdleStop()
            }
            is Event.DevicesChanged -> {
                ConnectRoutes.onDevices(event.data.devices)
                applySession(bridge.player.state)
            }
            is Event.TransportChanged -> {
                val was = ConnectRoutes.state.value
                ConnectRoutes.onTransport(event.data.transport)
                val now = ConnectRoutes.state.value
                if (now.remote != was.remote || now.remoteVolume != was.remoteVolume) applySession(bridge.player.state)
            }
            is Event.QueueChanged -> {
                bridge.applyQueue(event.data.queue)
                backend.onQueueChanged(event.data.queue)
            }
            is Event.AccountChanged -> serverId = event.data.account?.id
            is Event.LibraryChanged -> {
                val tables = event.data.tables
                // Single-track offline/play updates during online playback do not change the
                // MediaLibraryService browse tree (albums/artists/playlists/genres); skip waking
                // Android Auto controllers unless offline (where "Available offline" leads the root).
                val structural = browser.offline ||
                    tables.isEmpty() ||
                    event.data.ids.isEmpty() ||
                    tables.any { it != "tracks" && it != "play_history" }
                if (structural) scheduleLibraryNotify()
            }
            is Event.ConnectionChanged -> clockOffsetMs = event.data.state.clockOffsetMs
            is Event.NetworkChanged -> applyNetwork(event.data.network)
            is Event.Started -> applySnapshot(event.data.snapshot)
            is Event.Snapshot -> applySnapshot(event.data.snapshot)
            is Event.AudioSettingsChanged -> backend.onAudioSettings(event.data.settings)
            is Event.SettingChanged -> when (event.data.setting.key) {
                SettingKeys.MEDIA_EXTERNAL_CONTROL -> bridge.setExternalControl(event.data.setting.value.trim() == "true")
                // The browse tree's playlists regroup (folders, shown names).
                SettingKeys.LIBRARY_PLAYLIST_FOLDERS -> scheduleLibraryNotify()
            }
            else -> Unit
        }
    }

    /**
     * The core's backend command, to the player playing: the Cast renderer while a session is up,
     * ExoPlayer otherwise. Previews always play on the phone (they are a peek, not the play).
     */
    private fun onBackendCommand(command: BackendCommand) {
        val renderer = cast?.backend
        val preview = command is BackendCommand.PreviewLoad || command is BackendCommand.PreviewPlay ||
            command is BackendCommand.PreviewPause || command is BackendCommand.PreviewSeek || command is BackendCommand.PreviewStop
        if (casting != null && renderer != null && !preview) renderer.handle(command) else backend.handle(command)
    }

    private fun startCast() {
        val provider = CastDevices.provider ?: return
        runCatching {
            val listener = object : CastListener {
                override fun onSessionStarted(renderer: Renderer) = main.post { castTo(renderer) }.let { }
                override fun onSessionEnded(error: String?, stoppedHere: Boolean, reconnecting: Boolean) =
                    main.post { castEnded(error, stoppedHere, reconnecting) }.let { }
            }
            // Ready a moment later, on main and only while the service lives: until then nothing casts.
            provider.create(this, scope, ::dispatch, listener) { controller ->
                cast = controller
                CastDevices.attach(controller)
            }
        }.onFailure { PlaybackLog.w("cast unavailable: ${it.message}") }
    }

    /**
     * The session ended. Moving straight to another receiver ends this one first: an end this phone
     * didn't ask for waits [CAST_END_GRACE_MS], and a session starting meanwhile takes over without
     * playback coming here (which would leave it paused). A reconnect to the same receiver waits
     * [CAST_RECONNECT_GRACE_MS].
     */
    private fun castEnded(error: String?, stoppedHere: Boolean, reconnecting: Boolean) {
        CastDevices.dropOnStarted()
        if (error != null) android.widget.Toast.makeText(this, error, android.widget.Toast.LENGTH_LONG).show()
        if (casting == null) return
        if (stoppedHere) return castTo(null)
        castEnd?.let(main::removeCallbacks)
        castEnd = Runnable { castEnd = null; castTo(null) }.also { main.postDelayed(it, if (reconnecting) CAST_RECONNECT_GRACE_MS else CAST_END_GRACE_MS) }
    }

    /**
     * Playback moves to the Cast receiver [to], or back here (null). The phone's player stops and
     * goes quiet first, so nothing it says about what it played reaches the core; the core then
     * reloads the current item at its position on the player taking over (`Command.SetRenderer`):
     * on the receiver it carries on, back here it waits, paused.
     */
    private fun castTo(to: Renderer?) {
        val renderer = cast?.backend ?: return
        castEnd?.let(main::removeCallbacks)
        castEnd = null
        if (to == null && casting == null) return
        PlaybackLog.i(if (to != null) "casting to ${to.name}" else "casting ended")
        val was = casting
        casting = to
        if (to != null && was == null) {
            backend.active = false
            backend.handle(BackendCommand.Stop)
            renderer.setActive(true)
        } else if (to == null) {
            renderer.setActive(false)
            backend.active = true
        }
        dispatch(Commands.setRenderer(to))
        applySession(bridge.player.state)
        // Picked while another device played: playback comes here now, to the receiver.
        if (to != null) CastDevices.takeOnStarted()?.invoke()
    }

    /** `Started` (once per core) and `Snapshot` (every RequestSnapshot) carry the same state. */
    private fun applySnapshot(snapshot: app.hocket.core.api.Snapshot) {
        clockOffsetMs = snapshot.connection.clockOffsetMs
        serverId = snapshot.account?.id
        bridge.applyQueue(snapshot.queue)
        backend.onQueueChanged(snapshot.queue)
        backend.onAudioSettings(snapshot.audio)
        ConnectRoutes.onDevices(snapshot.devices)
        ConnectRoutes.onTransport(snapshot.transport)
        applySession(snapshot.mediaSession)
        applyNetwork(snapshot.network)
        bridge.setExternalControl(snapshot.settings.firstOrNull { it.key == SettingKeys.MEDIA_EXTERNAL_CONTROL }?.value?.trim() == "true")
    }

    /** Session state to the bridge, remote when another Connect device plays it. */
    private fun applySession(state: app.hocket.core.api.MediaSessionState) {
        ConnectRoutes.onMediaSession(state)
        val routes = ConnectRoutes.state.value
        val remote = routes.remote
        // Casting plays elsewhere too: the session's volume (keys, slider) is the receiver's.
        val casting = casting != null && remote == null
        val route = when {
            casting -> "Cast"
            remote != null -> "Connect"
            else -> "local"
        }
        if (route != lastSessionRoute) {
            lastSessionRoute = route
            PlaybackLog.i("media session output: $route playing=${state.isPlaying}")
        }
        bridge.apply(state, clockOffsetMs, remote = remote != null || casting, remoteVolume = routes.remoteVolume != null || casting)
        NowPlayingWidget.update(this, WidgetState.of(state, remote?.name))
    }

    /** Offline, the browse root leads with what plays offline ([LibraryBrowser.rootSections]). */
    private fun applyNetwork(network: app.hocket.core.api.NetworkState?) {
        val offline = network?.kind == app.hocket.core.api.NetworkKind.Offline
        if (browser.offline == offline) return
        browser.offline = offline
        bridge.rootChanged()
    }

    private fun scheduleLibraryNotify() {
        libraryNotify?.cancel()
        libraryNotify = scope.launch {
            delay(LIBRARY_NOTIFY_DEBOUNCE_MS)
            bridge.libraryChanged()
        }
    }

    /** Checked at each idle check, not when the jobs last changed: a waiting job's grace runs out with the clock. */
    private fun isBusy(): Boolean = BackgroundJobs.active(jobs).isNotEmpty() || backend.isBusy() || (casting != null && cast?.backend?.isBusy() == true)

    private fun scheduleIdleStop() {
        idleJob?.cancel()
        idleJob = scope.launch {
            delay(IDLE_TIMEOUT_MS)
            if (!bridge.player.state.isPlaying && boundClients == 0 && !isBusy()) {
                PlaybackLog.i("idle for ${IDLE_TIMEOUT_MS / 1000}s with no clients; stopping")
                pauseAllPlayersAndStopSelf()
            } else if (boundClients == 0) {
                // Still playing, buffering, recovering or running jobs: look again later.
                scheduleIdleStop()
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        PlaybackLog.i("start command #$startId: ${PlaybackLog.intent(intent)}")
        val result = super.onStartCommand(intent, flags, startId)
        if (intent?.action == Intent.ACTION_MEDIA_BUTTON || intent?.action == ACTION_RESUME) {
            foregroundHold.hold()
            // Started now, so unbinding no longer ends the service: if nothing comes of the
            // request, the idle stop does.
            if (boundClients == 0) scheduleIdleStop()
        }
        return result
    }

    /**
     * A controller asked to resume while nothing was loaded. A service that is only bound (System
     * UI's resumption card, a Media3 controller) is destroyed the moment that controller unbinds,
     * which cancels the resumption before the core has answered. Starting it, in the foreground as
     * Media3 would once playback begins, keeps it until the play has happened (or the idle stop).
     */
    private fun holdForResumption() {
        if (isPlaybackOngoing) return
        // A stop between this start and its onStartCommand would break the foreground promise;
        // onStartCommand schedules the idle stop again.
        idleJob?.cancel()
        val intent = Intent(this, PlaybackService::class.java).setAction(ACTION_RESUME)
        try {
            ContextCompat.startForegroundService(this, intent)
        } catch (e: IllegalStateException) {
            // Not allowed to start in the foreground from here: a plain start still keeps it alive.
            PlaybackLog.w("resumption: could not start in the foreground: ${e.message}")
            try { startService(intent) } catch (e: IllegalStateException) { PlaybackLog.w("resumption: could not start the service: ${e.message}") }
        }
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaLibrarySession = bridge.session

    override fun onBind(intent: Intent?): IBinder? {
        if (isLocalBind(intent)) {
            boundClients++
            PlaybackLog.d("app bound ($boundClients bound)")
            idleJob?.cancel()
            return LocalBinder()
        }
        // Media3 controllers, and anything else (a foreign BIND_CORE gets nothing and is not counted).
        return super.onBind(intent)
    }

    override fun onUnbind(intent: Intent?): Boolean {
        if (isLocalBind(intent)) {
            boundClients = (boundClients - 1).coerceAtLeast(0)
            PlaybackLog.d("app unbound ($boundClients bound)")
            if (!bridge.player.state.isPlaying) scheduleIdleStop()
            return true
        }
        return super.onUnbind(intent)
    }

    override fun onRebind(intent: Intent?) {
        if (isLocalBind(intent)) {
            boundClients++
            PlaybackLog.d("app rebound ($boundClients bound)")
            idleJob?.cancel()
        } else {
            super.onRebind(intent)
        }
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        // The UI unbinds shortly after (ForegroundBinder); with nothing playing the service then goes.
        // A player that is still buffering or recovering from a network error is not "nothing".
        val stop = !bridge.player.state.isPlaying && !isBusy()
        PlaybackLog.i(if (stop) "task removed with nothing playing; stopping" else "task removed while playing; staying")
        if (stop) pauseAllPlayersAndStopSelf()
    }

    override fun onDestroy() {
        PlaybackLog.i("service destroyed")
        audioRoutes.stop()
        // Whatever was showing stays, but nothing plays from here any more.
        NowPlayingWidget.update(this, WidgetState.of(bridge.player.state, null).copy(playing = false))
        network.stop()
        battery.stop()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) (routeDiscovery as? ConnectRouteDiscovery)?.stop()
        ConnectRoutes.clear()
        castEnd?.let(main::removeCallbacks)
        CastDevices.attach(null)
        cast?.release()
        backend.release()
        foregroundHold.release()
        bridge.release()
        pebble.release()
        scope.cancel()
        // Detaches the core and flushes it on a worker thread (the flush blocks; never on main).
        CoreHost.shutdown()
        super.onDestroy()
    }
}
