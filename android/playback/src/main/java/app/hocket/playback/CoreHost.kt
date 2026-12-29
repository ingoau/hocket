package app.hocket.playback

import android.content.Context
import android.content.pm.ApplicationInfo
import android.os.Build
import android.util.Log
import app.hocket.core.Commands
import app.hocket.core.CoreHandle
import app.hocket.core.PerfMarks
import app.hocket.core.CoreKind
import app.hocket.core.CoreStreams
import app.hocket.core.NativeCore
import app.hocket.core.api.AudioMode
import app.hocket.core.api.Command
import app.hocket.core.api.CoreConfig
import app.hocket.core.api.ErrorKind
import app.hocket.core.api.Event
import app.hocket.core.api.Platform
import app.hocket.core.api.Query
import app.hocket.core.api.QueryResult
import app.hocket.core.api.AccountInfo
import app.hocket.core.api.AccountKind
import app.hocket.core.fake.FakeCore
import java.io.File
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.joinAll
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlin.coroutines.CoroutineContext
import kotlin.coroutines.EmptyCoroutineContext
import kotlin.system.exitProcess

/**
 * The single core instance for the process.
 *
 * [PlaybackService] owns its lifecycle (it is created on the service's first `onCreate` and shut down
 * when the service is destroyed), but because the activity, the service and the media session all
 * run in one process, the handle itself is a process-wide singleton that the bound
 * [PlaybackServiceConnection] hands to the UI. The real [NativeCore] is used when the native library
 * loads. In a debuggable build a [FakeCore] stands in when it does not (and [kind] tells the UI to
 * show its debug banner); in a release build the failure is fatal: [fatalError] is set, an inert
 * [DeadCore] keeps the service alive and the UI shows the error with a "reset data" action instead
 * of silently running against fake data.
 */
object CoreHost {
    private const val TAG = "CoreHost"
    /** Holds only the device id: a copied profile leaves it out to become a new device. */
    const val PREFS = "hocket-core"
    private const val KEY_DEVICE_ID = "deviceId"

    private val _handle = MutableStateFlow<CoreHandle?>(null)

    /** The running core, or null once it has been detached for shutdown. */
    val handle: StateFlow<CoreHandle?> = _handle.asStateFlow()

    /** Forces the fake core even when the native library is present (UI tests, previews). */
    @Volatile
    var forceFake: Boolean = false

    /** Where passwords live; installed before [acquire] (tests may set an in-memory one). */
    @Volatile
    var credentials: ServerCredentialStore? = null

    /**
     * True once credentials have been replayed for this core start (or there were none to replay).
     * The UI waits for this before deciding between the setup screen and the shell.
     */
    private val _credentialsReplayed = MutableStateFlow(false)
    val credentialsReplayed: StateFlow<Boolean> = _credentialsReplayed.asStateFlow()

    /** `url|username` keys with a readable stored login. The UI shows the shell only for a server in here. */
    private val _logins = MutableStateFlow<Set<String>>(emptySet())
    val logins: StateFlow<Set<String>> = _logins.asStateFlow()

    /** Keys whose login is stored but unreadable right now (keystore unavailable): re-login needed, nothing deleted. */
    private val _unreadableLogins = MutableStateFlow<Set<String>>(emptySet())
    val unreadableLogins: StateFlow<Set<String>> = _unreadableLogins.asStateFlow()

    /** Why the last sign-in's credential could not be stored in Android Keystore, or null. */
    private val _credentialSaveError = MutableStateFlow<String?>(null)
    val credentialSaveError: StateFlow<String?> = _credentialSaveError.asStateFlow()

    /** Why the native core could not be created (release builds only); the UI shows the fatal screen. */
    private val _fatalError = MutableStateFlow<String?>(null)
    val fatalError: StateFlow<String?> = _fatalError.asStateFlow()

    /**
     * Identifies this process's own bind to [PlaybackService]: the service is exported (Media3 needs
     * that) and `onBind` runs outside any binder transaction, so the calling uid is not available
     * there; a random per-process token that only in-process callers can know does the job.
     */
    val bindToken: String = UUID.randomUUID().toString()

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private var ytmJsJob: Job? = null
    private var replayJob: Job? = null
    private var pendingShutdown: Job? = null

    /**
     * A [DeferredCore]'s opener: waits for the previous flush, then opens the real core outside the
     * lock. [shutdown] chains its own flush on this, so the next open (or [resetData] deleting the
     * data dir) never overlaps a stale open that is still touching the database.
     */
    private var opening: Job? = null

    /** Replaces [createCore] (tests). */
    @Volatile
    internal var coreFactory: ((Context) -> CoreHandle)? = null

    /** A login entered in setup, held until the core confirms it (see [replayCredentials]). */
    @Volatile
    private var pendingLogin: ServerCredential? = null
    /** A LAN key the core derived for a login not stored yet (account id to key): kept with it once it is. */
    @Volatile
    private var pendingLanKey: Pair<String, String>? = null

    @Volatile
    private var lastAccount: AccountInfo? = null

    val current: CoreHandle? get() = _handle.value
    val kind: CoreKind? get() = _handle.value?.kind

    /** A core [prewarm] built (not started) for the next [acquire]. */
    private var prewarmed: CoreHandle? = null
    /** A [prewarm] under way: completes once its core is in [prewarmed], or closed. */
    private var prewarming: Job? = null

    /**
     * Builds the core ahead of [acquire] (the native library, the database, settings) and opens the
     * credential store, without starting it: the service starts it, once it is listening for the
     * core's events (a started core tells the backend its volume and audio settings at once).
     * Called on a background thread while the UI is still being created. Safe to call from any thread.
     */
    fun prewarm(context: Context) {
        val app = context.applicationContext
        val turn = Job()
        synchronized(this) {
            if (closedForRestart || _handle.value != null || prewarmed != null || prewarming != null) return
            // The previous core is still flushing: [acquire] opens the next one after it.
            if (pendingShutdown?.isActive == true) return
            pendingShutdown = null
            prewarming = turn
        }
        // Opened outside the lock, which [acquire] and [shutdown] take on the main thread.
        try {
            val core = createCore(app)
            val kept = synchronized(this) { (prewarming === turn).also { if (it) prewarmed = core } }
            if (kept) {
                if (credentials == null) credentials = KeystoreCredentialStore(app)
            } else {
                // Shut down meanwhile; that shutdown's flush waits for this.
                closeQuietly(core)
            }
        } finally {
            synchronized(this) { if (prewarming === turn) prewarming = null }
            turn.complete()
        }
    }

    /**
     * Returns the running core, creating and starting it if needed. Safe to call from any thread and
     * never waits for a core to open or flush: unless a [prewarm]ed one is at hand, the handle is a
     * [DeferredCore] and the core opens on a worker thread, after whatever still holds the data dir
     * (a prewarm under way, a previous core flushing: the service re-created right after being
     * destroyed). Doing either here would block the main thread in `Service.onCreate`, the flush for
     * up to [NativeCore.SHUTDOWN_TIMEOUT_MS] (an ANR, or a missed `startForeground`).
     */
    @Synchronized
    fun acquire(context: Context): CoreHandle {
        if (closedForRestart) return DeadCore
        _handle.value?.let { return it }
        val app = context.applicationContext
        _credentialsReplayed.value = false
        val waits = listOfNotNull(pendingShutdown?.takeIf { it.isActive }, prewarming)
        if (waits.isEmpty()) {
            pendingShutdown = null
            prewarmed?.let { core ->
                prewarmed = null
                run(core, app)
                _handle.value = core
                return core
            }
        }
        val deferred = DeferredCore(if (forceFake || !NativeCore.isAvailable()) CoreKind.Fake else CoreKind.Native)
        _handle.value = deferred
        opening = scope.launch(Dispatchers.IO) {
            waits.joinAll()
            val warm = synchronized(this@CoreHost) {
                // Shut down again before this could open: nothing to start.
                if (_handle.value !== deferred) return@launch
                prewarmed?.also { prewarmed = null }
            }
            // Opened outside the lock: a [shutdown] on the main thread meanwhile must not wait
            // for the core's open.
            val core = warm ?: createCore(app)
            val attached = synchronized(this@CoreHost) {
                _handle.value === deferred && deferred.attach(core, scope) { run(core, app) }
            }
            // Shut down while opening: this job is what that shutdown's flush waits for, so the
            // stale core is closed here before anything else opens the data dir.
            if (!attached) closeQuietly(core)
        }
        return deferred
    }

    /** Subscribes the credential replay and the YouTube Music JS host to [core], then starts it. */
    private fun run(core: CoreHandle, app: Context) {
        val store = credentials ?: KeystoreCredentialStore(app).also { credentials = it }
        replayJob?.cancel()
        // UNDISPATCHED: the collector is subscribed before Start is dispatched, so the first
        // `Started` cannot slip past it. Both collectors run inline on whichever thread delivers
        // events (Unconfined: the event pump's worker for the native core) and hop to Default only for the few events they act on, so position ticks
        // and progress never wake a pool thread here.
        replayJob = scope.launch(Dispatchers.Unconfined, start = CoroutineStart.UNDISPATCHED) { replayCredentials(core, store, Dispatchers.Default) }
        ytmJsJob?.cancel()
        ytmJsJob = scope.launch(Dispatchers.Unconfined, start = CoroutineStart.UNDISPATCHED) { serveYtmJs(core, app) }
        start(core)
    }

    /**
     * Answers the core's `YtmJsRequest`s (YouTube Music's web client: signature, `n`, PO token) from
     * a hidden WebView ([YtmJsHost]), for as long as this core runs.
     */
    private suspend fun serveYtmJs(core: CoreHandle, app: Context) {
        val host = YtmJsHost(
            scope,
            open = { WebViewJsPage.open(app) },
            script = {
                when (val r = core.query(Query.YtmJsHostScript)) {
                    is QueryResult.Text -> r.data
                    else -> error("the core has no JS host script")
                }
            },
            dispatch = core::dispatch,
        )
        try {
            // [scope] (Default) runs the handling; the collector itself may be Unconfined.
            core.events.collect { event ->
                if (event is Event.YtmJsRequest) scope.launch { host.handle(event.data.request_id, event.data.request) }
            }
        } finally {
            withContext(NonCancellable + Dispatchers.Default) { host.close() }
        }
    }

    /**
     * Starts a fresh core. The backend capabilities are not persisted by the core, so they go with
     * every start, ahead of `Start` so that no `Backend.Load` (a resumed session) can precede them:
     * a core that serves streams ([CoreStreams]) hands ExoPlayer `hocket-stream://` sources, read
     * through [HocketStreamDataSource] and cached by the core; any other core keeps server URLs.
     */
    fun start(core: CoreHandle) {
        core.dispatch(Commands.setBackendCapabilities(coreStream = core is CoreStreams))
        PerfMarks.mark("core_start_dispatch")
        core.dispatch(Command.Start)
    }

    private fun createCore(app: Context): CoreHandle {
        PerfMarks.mark("core_creating")
        return createHandle(app).also { if (it !== DeadCore) PerfMarks.mark("core_created") }
    }

    private fun createHandle(app: Context): CoreHandle {
        coreFactory?.let { return it(app) }
        if (forceFake) return FakeCore(startWithServer = false, startPlaying = false)
        val debuggable = (app.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE) != 0
        if (!NativeCore.isAvailable()) {
            if (debuggable) {
                Log.w(TAG, "libhocket_android not built for this ABI; using the fake core")
                return FakeCore(startWithServer = false, startPlaying = false)
            }
            _fatalError.value = "The native core is not built for this device (${Build.SUPPORTED_ABIS.joinToString()})."
            return DeadCore
        }
        return try {
            NativeCore.create(config(app))
        } catch (e: Exception) {
            Log.e(TAG, "Native core failed to start", e)
            if (debuggable) {
                Log.e(TAG, "using the fake core (debug build)")
                FakeCore(startWithServer = false, startPlaying = false)
            } else {
                _fatalError.value = e.message?.takeIf { it.isNotBlank() } ?: e.javaClass.simpleName
                DeadCore
            }
        }
    }

    /**
     * The core never persists passwords. Once per core instance, when the first `Started` arrives,
     * replay `SignIn` for the stored login of the core's one account (or, when the core has none
     * yet, for one stored login: Navidrome first, as the core's single-account migration keeps it).
     * Stored logins of any other account are dropped then: the core would refuse them ("log out
     * first"). The core emits `Started` once per instance (`RequestSnapshot` and `SignOut` re-emit
     * everything as `Snapshot`); should a second `Started` ever arrive it is not replayed either.
     * `AccountChanged` prunes logins of any other account (all of them once signed out) and
     * confirms a pending server login (saved only once the account is reachable with it), `YtmSignedIn`
     * a pending YouTube Music one;
     * `Error{auth}` drops a pending login, or removes the stored one the server now refuses.
     *
     * Events are collected in the caller's context; the ones acted on are handled in [work] (the
     * keystore is slow), so the service can collect inline on the core's event thread.
     */
    suspend fun replayCredentials(core: CoreHandle, store: ServerCredentialStore, work: CoroutineContext = EmptyCoroutineContext) {
        var replayed = false
        core.events.collect { event ->
            if (!replayActsOn(event)) return@collect
            withContext<Unit>(work) { when (event) {
                is Event.Started -> {
                    val known = event.data.snapshot.account
                    lastAccount = known
                    if (!replayed) {
                        replayed = true
                        _credentialSaveError.value = null
                        // One keystore pass serves the replay and the login flows.
                        PerfMarks.mark("credentials_start")
                        var lookups = store.lookupAll()
                        val stored = lookups.values.mapNotNull { (it as? CredentialLookup.Found)?.credential }
                        val login = if (known != null) stored.firstOrNull { matches(known, it) }
                            else stored.firstOrNull { !YtmLogin.isYtm(it) } ?: stored.firstOrNull()
                        if (known != null) {
                            val keepIds = loginKeys(known).map { (u, usr) -> ServerCredentialStore.key(u, usr) }.toSet()
                            if (lookups.keys.any { (u, usr) -> ServerCredentialStore.key(u, usr) !in keepIds }) {
                                store.retainOnly(loginKeys(known))
                                lookups = store.lookupAll()
                            }
                        }
                        login?.let { c ->
                            if (YtmLogin.isYtm(c)) {
                                Log.i(TAG, "replaying the YouTube Music sign-in")
                                core.dispatch(Commands.addYoutubeMusic(c.password.ifEmpty { null }))
                            } else {
                                Log.i(TAG, "replaying credentials for ${c.username}@${c.url}")
                                // The LAN key kept from an earlier run spares the core deriving it again.
                                c.lanKey?.let { core.dispatch(Commands.setLanKey(it)) }
                                core.dispatch(Commands.addNavidrome(c.url, c.username, c.password, c.name))
                            }
                        }
                        refreshLogins(lookups)
                        PerfMarks.mark("credentials_replayed")
                        _credentialsReplayed.value = true
                    }
                }
                // RequestSnapshot (every UI attach, every service reconnect) and SignOut re-emit the
                // state as `Snapshot`, never as a second `Started`: nothing to replay here.
                is Event.Snapshot -> lastAccount = event.data.snapshot.account
                is Event.AccountChanged -> {
                    val account = event.data.account
                    lastAccount = account
                    if (account == null) _credentialSaveError.value = null
                    // A server login is confirmed here; YouTube Music's only by its YtmSignedIn (an
                    // account update alone could be the account already signed in, unchanged, while
                    // the core refuses these cookies).
                    var savedAccount: Pair<AccountInfo, CredentialSave>? = null
                    pendingLogin?.takeUnless(YtmLogin::isYtm)?.let { p ->
                        if (account != null && account.reachable && matches(account, p)) {
                            val lanKey = pendingLanKey?.takeIf { it.first == account.id }?.second
                            savedAccount = account to store.save(lanKey?.let { ServerCredential(p.url, p.username, p.password, p.name, it) } ?: p)
                            pendingLogin = null
                            pendingLanKey = null
                        }
                    }
                    // Only after the replay: the start-up account is what the replay is keyed on.
                    // Signed out (no account) drops everything.
                    if (replayed) store.retainOnly(account?.let(::loginKeys).orEmpty())
                    val lookups = store.lookupAll()
                    refreshLogins(lookups)
                    savedAccount?.let { (acct, result) -> reportSaveOutcome(acct.id, result, lookups) }
                }
                is Event.Error -> if (event.data.kind == ErrorKind.Auth) {
                    val pending = pendingLogin
                    val refused = refusedAccount(event.data.account_id, lastAccount)
                    // A setup login is refused unless the error names another account.
                    if (pending != null && (event.data.account_id == null || refused == null || matches(refused, pending))) {
                        pendingLogin = null // refused: never saved
                        _credentialSaveError.value = null
                    } else if (refused != null) {
                        Log.i(TAG, "stored login for ${refused.username}@${refused.url} was refused; removing it")
                        if (refused.kind == AccountKind.YoutubeMusic) store.remove(YtmLogin.KEY.first, YtmLogin.KEY.second)
                        else store.remove(refused.url, refused.username)
                        refreshLogins(store)
                    }
                }
                // The core checked these cookies (or none) and is signed in with them: kept from now on.
                is Event.YtmSignedIn -> pendingLogin?.takeIf(YtmLogin::isYtm)?.let { p ->
                    val result = store.save(p)
                    pendingLogin = null
                    val lookups = store.lookupAll()
                    refreshLogins(lookups)
                    // Anonymous YouTube Music needs no stored login (hasLogin is true without one).
                    if (p.password.isNotEmpty()) reportSaveOutcome(ytmLoginKey, result, lookups)
                    else _credentialSaveError.value = null
                }
                // Kept with the account's stored login; one not stored yet (a sign-in waiting on its
                // probe) gets it when it is.
                is Event.LanKeyDerived -> {
                    val id = event.data.account_id
                    // A login waiting on its probe goes with this key (it may replace a stored one
                    // with another password, whose key this isn't).
                    if (pendingLogin?.let { ServerCredentialStore.key(it.url, it.username) } == id) pendingLanKey = id to event.data.key
                    else store.keys().firstOrNull { (u, usr) -> ServerCredentialStore.key(u, usr) == id }
                        ?.let { (u, usr) -> store.saveLanKey(u, usr, event.data.key) }
                }
                // The core dropped a YouTube Music sign-in, or a new one didn't go through: a sign-in
                // still held for it is void too.
                is Event.YtmSignInExpired, is Event.YtmSignInFailed -> if (pendingLogin?.let { YtmLogin.isYtm(it) } == true) pendingLogin = null
                else -> Unit
            } }
        }
    }

    /** The store keys [account]'s login lives under: YouTube Music keeps its one sign-in under [YtmLogin.KEY]. */
    private fun loginKeys(account: AccountInfo): List<Pair<String, String>> =
        if (account.kind == AccountKind.YoutubeMusic) listOf(YtmLogin.KEY)
        else listOf(account.url.trimEnd('/') to account.username)

    /** The events [replayCredentials] handles; everything else is skipped without leaving the collector's thread. */
    private fun replayActsOn(event: Event): Boolean = when (event) {
        is Event.Started, is Event.Snapshot, is Event.AccountChanged, is Event.YtmSignedIn, is Event.YtmSignInExpired, is Event.YtmSignInFailed, is Event.LanKeyDerived -> true
        is Event.Error -> event.data.kind == ErrorKind.Auth
        else -> false
    }

    private fun matches(server: AccountInfo, c: ServerCredential) =
        if (YtmLogin.isYtm(c)) server.kind == AccountKind.YoutubeMusic
        else server.id == ServerCredentialStore.key(c.url, c.username)

    private fun refreshLogins(store: ServerCredentialStore) = refreshLogins(store.lookupAll())

    private fun refreshLogins(lookups: Map<Pair<String, String>, CredentialLookup>) {
        _logins.value = lookups.filterValues { it is CredentialLookup.Found }.keys.map { (url, user) -> ServerCredentialStore.key(url, user) }.toSet()
        _unreadableLogins.value = lookups.filterValues { it is CredentialLookup.Unavailable }.keys.map { (url, user) -> ServerCredentialStore.key(url, user) }.toSet()
    }

    private fun reportSaveOutcome(loginKey: String, result: CredentialSave, lookups: Map<Pair<String, String>, CredentialLookup>) {
        _credentialSaveError.value = when {
            result is CredentialSave.Failed -> result.reason
            loginKey in _logins.value -> null
            else -> {
                val unavailable = lookups.entries.firstOrNull { (k, v) ->
                    ServerCredentialStore.key(k.first, k.second) == loginKey && v is CredentialLookup.Unavailable
                }?.value as? CredentialLookup.Unavailable
                unavailable?.reason ?: "Saved credential could not be read back from secure storage"
            }
        }
    }

    /**
     * The account an `auth` error is about: [account] when the core named it (an error naming
     * another account, such as a refused second sign-in, is not about it), or when it is Navidrome
     * and the error names none.
     */
    internal fun refusedAccount(accountId: String?, account: AccountInfo?): AccountInfo? =
        if (accountId != null) account?.takeIf { it.id == accountId }
        else account?.takeIf { it.kind == AccountKind.Navidrome }

    /** The [logins] key YouTube Music's one sign-in per device is stored under. */
    val ytmLoginKey: String get() = ServerCredentialStore.key(YtmLogin.KEY.first, YtmLogin.KEY.second)

    /**
     * True when [logins] (a collected value) holds a login for [server]. YouTube Music keeps its
     * sign-in under [YtmLogin.KEY] (its account id, a channel id, is only known later); an
     * anonymous account needs none.
     */
    fun hasLogin(server: AccountInfo, logins: Set<String>): Boolean = when (server.kind) {
        AccountKind.YoutubeMusic -> server.id == AccountIds.YTM_ANON || ytmLoginKey in logins
        AccountKind.Navidrome -> server.id in logins
    }

    /** Whether [server] may be used: Navidrome below the supported version can't, other providers can. */
    fun meetsFloor(server: AccountInfo): Boolean = server.kind != AccountKind.Navidrome || server.capabilities.meetsFloor

    /**
     * True when [server]'s login is stored but unreadable right now ([unreadableLogins], a collected
     * value). YouTube Music's sign-in is stored under [YtmLogin.KEY], not its account id; an
     * anonymous account has none to read.
     */
    fun needsRelogin(server: AccountInfo, unreadable: Set<String>): Boolean = when (server.kind) {
        AccountKind.YoutubeMusic -> server.id != AccountIds.YTM_ANON && ytmLoginKey in unreadable
        AccountKind.Navidrome -> server.id in unreadable
    }

    /**
     * Setup: dispatch `SignIn` and hold the login until the core confirms it. It is saved on the
     * first `AccountChanged` naming the account as reachable and dropped on `Error{auth}`, so a
     * mistyped password or url is never stored and replayed on every later launch.
     */
    fun login(dispatch: (Command) -> Unit, credential: ServerCredential) {
        _credentialSaveError.value = null
        pendingLogin = credential
        pendingLanKey = null
        dispatch(Commands.addNavidrome(credential.url, credential.username, credential.password, credential.name))
    }

    /**
     * Log out: the stored logins go first (the YouTube Music sign-in too), then `SignOut`, which
     * wipes everything account-scoped in the core. With the logins already gone (and the replay done
     * once per core anyway) nothing can sign the account back in.
     */
    fun signOut(dispatch: (Command) -> Unit) {
        _credentialSaveError.value = null
        pendingLogin = null
        pendingLanKey = null
        credentials?.let { store ->
            store.retainOnly(emptyList())
            refreshLogins(store)
        }
        dispatch(Commands.signOut)
    }

    /**
     * YouTube Music on this device: signed in with [cookies] from the sign-in WebView, or anonymous
     * (null). Held until the core's `YtmSignedIn` (dropped on `YtmSignInFailed` or a refusal), then
     * kept under one fixed key (its account id, a channel id, is only known once the core checked it).
     * [personalise] (anonymous, from setup) is kept by the core: the replay at start leaves it null.
     */
    fun ytmLogin(dispatch: (Command) -> Unit, cookies: String?, personalise: Boolean? = null) {
        _credentialSaveError.value = null
        pendingLogin = YtmLogin.credential(cookies)
        dispatch(Commands.addYoutubeMusic(cookies, personalise))
    }

    /** Clears the login bookkeeping between tests (the object is process-global). */
    internal fun resetForTests() {
        pendingLogin = null
        pendingLanKey = null
        lastAccount = null
        _logins.value = emptySet()
        _unreadableLogins.value = emptySet()
        _credentialSaveError.value = null
        _credentialsReplayed.value = false
        _fatalError.value = null
    }

    /** Replaces the running core (tests). Shuts down the previous one. */
    @Synchronized
    fun install(core: CoreHandle) {
        _handle.value?.close()
        _handle.value = core
    }

    /**
     * Detaches the running core and flushes it on a worker thread: [NativeCore.close] blocks until
     * the actor has written the session document, position and settings (bounded by its timeout),
     * which must not happen on the main thread in `Service.onDestroy`. A [prewarm]ed core that was
     * never started goes with it.
     */
    @Synchronized
    fun shutdown() {
        replayJob?.cancel()
        replayJob = null
        pendingLogin = null
        val cores = listOfNotNull(_handle.value, prewarmed)
        _handle.value = null
        prewarmed = null
        val openers = listOfNotNull(opening, prewarming).filter { it.isActive }
        opening = null
        prewarming = null
        if (cores.isEmpty() && openers.isEmpty()) return
        // A core that never started (a [DeferredCore] still waiting) closes at once, so keep waiting
        // for the flush before it too, and for its opener (which closes the core it opened once it
        // sees this shutdown): the next [acquire] must not open the data dir before both end.
        val previous = pendingShutdown
        pendingShutdown = scope.launch(Dispatchers.IO) {
            previous?.join()
            openers.joinAll()
            cores.forEach(::closeQuietly)
        }
    }

    /**
     * [shutdown], then blocks until the core has flushed and closed: after this nothing holds the
     * data dir open (until the next [acquire]). Not on the main thread when a core is running.
     */
    fun shutdownAndWait() {
        shutdown()
        synchronized(this) { pendingShutdown }?.let { job -> runBlocking { job.join() } }
    }

    /** Set by [closeForRestart]: no core opens again in this process. */
    @Volatile
    private var closedForRestart = false

    /**
     * [shutdownAndWait], and no core opens again in this process (a prewarm does nothing, [acquire]
     * hands out [DeadCore]): for a process that is about to end, whose data dir must stay untouched
     * meanwhile (a developer profile being copied, or swapped at the next start).
     */
    fun closeForRestart() {
        closedForRestart = true
        shutdownAndWait()
    }

    private fun closeQuietly(core: CoreHandle) {
        try {
            core.close()
        } catch (t: Throwable) {
            Log.e(TAG, "core shutdown failed", t)
        }
    }

    /**
     * The fatal screen's "reset data": stops whatever core there is, deletes the core's data dir
     * (library mirror, downloads, session) and the stream cache, keeps the stored logins, then ends
     * the process so the next launch starts clean. [exit] is a seam for tests.
     */
    fun resetData(context: Context, exit: () -> Unit = { exitProcess(0) }) {
        shutdownAndWait()
        val app = context.applicationContext
        File(app.filesDir, "hocket").deleteRecursively()
        File(app.cacheDir, "stream").deleteRecursively()
        _fatalError.value = null
        exit()
    }

    fun config(context: Context): CoreConfig {
        val version = try {
            context.packageManager.getPackageInfo(context.packageName, 0).versionName ?: "0.0.0"
        } catch (e: Exception) {
            "0.0.0"
        }
        return CoreConfig(
            dataDir = File(context.filesDir, "hocket").apply { mkdirs() }.absolutePath,
            cacheDir = File(context.cacheDir, "stream").apply { mkdirs() }.absolutePath,
            deviceId = deviceId(context),
            deviceName = Build.MODEL ?: "Android",
            platform = Platform.Android,
            appVersion = version,
            audio = AudioMode.External,
            coordinatorListen = null,
        )
    }

    /**
     * A stable per-install id, generated once and persisted in a prefs file that is excluded from
     * backup and device transfer (`HocketBackupAgent`'s `BackupSet`, `backup_rules.xml`), so a restored install gets a fresh id and two
     * devices never share one in Connect leases and elections.
     */
    fun deviceId(context: Context): String {
        val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        prefs.getString(KEY_DEVICE_ID, null)?.let { return it }
        val id = UUID.randomUUID().toString().replace("-", "")
        prefs.edit().putString(KEY_DEVICE_ID, id).apply()
        return id
    }
}

/**
 * Stands in when the native core cannot be created in a release build: emits nothing, drops every
 * command, refuses queries. The service and the UI still come up, and the UI shows
 * [CoreHost.fatalError] instead of a shell.
 */
object DeadCore : CoreHandle {
    override val kind: CoreKind = CoreKind.Fake
    override val events: SharedFlow<Event> = MutableSharedFlow()
    override fun dispatch(command: Command) = Unit
    override suspend fun query(query: Query): QueryResult = throw IllegalStateException("the core is unavailable")
    override fun close() = Unit
}
