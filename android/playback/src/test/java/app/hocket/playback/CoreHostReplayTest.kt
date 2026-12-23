package app.hocket.playback

import app.hocket.core.CoreHandle
import app.hocket.core.CoreKind
import app.hocket.core.api.AccountKind
import app.hocket.core.api.AccountSetup
import app.hocket.core.api.Command
import app.hocket.core.api.ProviderCapabilities
import app.hocket.core.api.ErrorKind
import app.hocket.core.api.Event
import app.hocket.core.api.EventErrorInner
import app.hocket.core.api.EventLanKeyDerivedInner
import app.hocket.core.api.EventAccountChangedInner
import app.hocket.core.api.EventSnapshotInner
import app.hocket.core.api.EventStartedInner
import app.hocket.core.api.EventYtmSignInExpiredInner
import app.hocket.core.api.EventYtmSignInFailedInner
import app.hocket.core.api.EventYtmSignedInInner
import app.hocket.core.api.Query
import app.hocket.core.api.QueryResult
import app.hocket.core.api.ServerCapabilities
import app.hocket.core.api.AccountInfo
import app.hocket.core.api.Snapshot
import app.hocket.core.fake.FakeCore
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.filterIsInstance
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.yield
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * [CoreHost.replayCredentials] against a scripted core: the event sequences the real core produces
 * (`Started` once on Start, `Snapshot` on every RequestSnapshot, and `Snapshot` then
 * `AccountChanged{null}` on SignOut) must replay the one account's stored login exactly once, drop
 * every other account's, and logging out must never sign the account back in. A core that repeated
 * `Started` would not trigger a second replay either.
 */
class CoreHostReplayTest {
    private class ScriptedCore : CoreHandle {
        override val kind = CoreKind.Native
        private val flow = MutableSharedFlow<Event>()
        override val events: SharedFlow<Event> = flow
        val dispatched = mutableListOf<Command>()
        var onDispatch: (Command) -> Unit = {}
        override fun dispatch(command: Command) { dispatched += command; onDispatch(command) }
        override suspend fun query(query: Query): QueryResult = error("unused")
        override fun close() = Unit
        suspend fun emit(event: Event) { flow.emit(event); yield(); yield() }
        val signIns get() = dispatched.filterIsInstance<Command.SignIn>().map { it.data.setup }
        val addServers get() = signIns.filterIsInstance<AccountSetup.Navidrome>().map { it.data }
    }

    private val url = "https://music.example.net"
    private val caps = ServerCapabilities("0.63.1", true, emptyList(), true, true, true, true, false, true, false, true)
    private fun server(reachable: Boolean = true, user: String = "alice"): AccountInfo {
        val id = ServerCredentialStore.key(url, user)
        val features = ProviderCapabilities(true, true, true, true, true, true, true, true, true, true, false, true, true, true, false, true)
        return AccountInfo(id, AccountKind.Navidrome, id, url, user, "Music", features, caps, null, reachable = reachable)
    }
    private val credential = ServerCredential(url, "alice", "secret", null)
    private lateinit var snapshot: Snapshot
    private lateinit var core: ScriptedCore
    private lateinit var store: InMemoryCredentialStore
    private var replay: Job? = null

    private fun started(account: AccountInfo?) = Event.Started(EventStartedInner(snapshot.copy(account = account)))
    private fun snapshotOf(account: AccountInfo?) = Event.Snapshot(EventSnapshotInner(snapshot.copy(account = account)))
    private fun accountChanged(account: AccountInfo?) = Event.AccountChanged(EventAccountChangedInner(account))
    private fun authError(accountId: String? = null) = Event.Error(EventErrorInner(ErrorKind.Auth, "Wrong username or password", null, accountId))

    @Before
    fun setUp() = runBlocking {
        // A complete snapshot from the fake core; only `account` matters here.
        val fake = FakeCore(startWithServer = false, startPlaying = false, timers = false, dispatcher = Dispatchers.Unconfined)
        val first = async(start = CoroutineStart.UNDISPATCHED) { fake.events.filterIsInstance<Event.Started>().first() }
        fake.dispatch(Command.Start)
        snapshot = first.await().data.snapshot
        fake.close()
        CoreHost.resetForTests()
        core = ScriptedCore()
        store = InMemoryCredentialStore()
        CoreHost.credentials = store
    }

    @After
    fun tearDown() {
        replay?.cancel()
        CoreHost.credentials = null
        CoreHost.resetForTests()
    }

    /**
     * The collector runs on the test's event loop but is not a child of it: it never completes on
     * its own, and `runBlocking` would otherwise wait for it forever. [tearDown] cancels it.
     */
    private fun kotlinx.coroutines.CoroutineScope.startReplay() {
        replay = kotlinx.coroutines.CoroutineScope(coroutineContext + Job()).launch(start = CoroutineStart.UNDISPATCHED) { CoreHost.replayCredentials(core, store) }
    }

    private fun ytm(): AccountInfo {
        val features = ProviderCapabilities(true, true, true, true, false, false, true, true, false, true, false, true, true, true, true, true)
        return AccountInfo("UCme", AccountKind.YoutubeMusic, "ytm", YtmLogin.URL, "Test User", "YouTube Music (Test User)", features, caps, null, reachable = true)
    }

    private fun signedIn(account: AccountInfo) = Event.YtmSignedIn(EventYtmSignedInInner(account.id))

    private val bob = ServerCredential("https://other.example.net", "bob", "pw", null)

    @Test
    fun youTubeMusicSignInIsKeptUnderItsKeyAndReplayedWithItsCookies() = runBlocking {
        startReplay()
        core.emit(started(null))
        CoreHost.ytmLogin(core::dispatch, "SAPISID=abc")
        assertTrue("not stored before the core accepts it", store.keys().isEmpty())
        core.emit(accountChanged(ytm()))
        assertTrue("an account update alone doesn't store it", store.keys().isEmpty())
        core.emit(signedIn(ytm()))
        assertEquals(listOf(YtmLogin.KEY), store.keys())
        // The next core start replays it with its cookies.
        replay?.cancel()
        CoreHost.resetForTests()
        core = ScriptedCore()
        startReplay()
        core.emit(started(ytm()))
        val setup = core.signIns.single() as AccountSetup.YoutubeMusic
        assertEquals("SAPISID=abc", setup.data.cookies)
        // Logging out forgets it.
        CoreHost.signOut(core::dispatch)
        assertTrue(store.keys().isEmpty())
    }

    @Test
    fun anonymousYouTubeMusicSigningInToGoogleKeepsTheNewSignIn() = runBlocking {
        val anon = ytm().copy(id = AccountIds.YTM_ANON, username = "", name = "YouTube Music")
        store.save(YtmLogin.credential(null))
        startReplay()
        core.emit(started(anon))
        assertNull("anonymous: replayed without cookies", (core.signIns.single() as AccountSetup.YoutubeMusic).data.cookies)
        CoreHost.ytmLogin(core::dispatch, "SAPISID=abc")
        core.emit(accountChanged(ytm()))
        core.emit(signedIn(ytm()))
        assertEquals("SAPISID=abc", store.get(YtmLogin.URL, YtmLogin.USER)?.password)
    }

    @Test
    fun storedLoginIsReplayedOnceAndSnapshotsNeverReplay() = runBlocking {
        store.save(credential)
        startReplay()
        core.emit(started(null))
        assertEquals(1, core.addServers.size)
        assertTrue(CoreHost.credentialsReplayed.value)
        assertTrue("login state is published after the replay", CoreHost.hasLogin(server(), CoreHost.logins.value))
        // RequestSnapshot (every UI attach, every service reconnect) emits Snapshot: no second SignIn, no second probe.
        core.emit(snapshotOf(server(reachable = true)))
        core.emit(snapshotOf(server(reachable = true)))
        assertEquals(1, core.addServers.size)
    }

    @Test
    fun theLanKeyIsKeptWithTheLoginAndGivenBackBeforeItsReplay() = runBlocking {
        store.save(credential)
        startReplay()
        core.emit(started(null))
        assertTrue("nothing kept yet: no key sent", core.dispatched.none { it is Command.SetLanKey })
        // The core derived the key: kept with the stored login, not for another account.
        core.emit(Event.LanKeyDerived(EventLanKeyDerivedInner(server().id, "v1.key")))
        core.emit(Event.LanKeyDerived(EventLanKeyDerivedInner(server(user = "bob").id, "v1.bob")))
        assertEquals("v1.key", store.get(url, "alice")?.lanKey)
        assertEquals(listOf(url to "alice"), store.keys())
        // The next core gets it back just before the login's SignIn.
        replay?.cancel()
        CoreHost.resetForTests()
        core.dispatched.clear()
        startReplay()
        core.emit(started(server(reachable = false)))
        assertEquals(listOf("SetLanKey", "SignIn"), core.dispatched.map { it::class.simpleName })
        assertEquals("v1.key", (core.dispatched.first() as Command.SetLanKey).data.key)
    }

    @Test
    fun aLanKeyDerivedBeforeTheSetupLoginIsStoredIsKeptWithIt() = runBlocking {
        startReplay()
        core.emit(started(null))
        CoreHost.login(core::dispatch, credential)
        core.emit(Event.LanKeyDerived(EventLanKeyDerivedInner(server().id, "v1.early")))
        assertNull("nothing stored before the server answers", store.get(url, "alice"))
        core.emit(accountChanged(server(reachable = true)))
        assertEquals("v1.early", store.get(url, "alice")?.lanKey)
        // A new password's login drops the old key with the old password.
        store.save(ServerCredential(url, "alice", "new", null))
        assertNull(store.get(url, "alice")?.lanKey)
    }

    @Test
    fun aSnapshotBeforeStartedDoesNotReplayAndARepeatedStartedDoesNotEither() = runBlocking {
        store.save(credential)
        startReplay()
        // A snapshot alone is not the start of a core: nothing to replay yet, the gate stays closed.
        core.emit(snapshotOf(server(reachable = false)))
        assertEquals(0, core.addServers.size)
        assertFalse(CoreHost.credentialsReplayed.value)
        core.emit(started(server(reachable = false)))
        assertEquals(1, core.addServers.size)
        // Defensive: a core that repeated Started still replays exactly once per instance.
        core.emit(started(server(reachable = true)))
        assertEquals(1, core.addServers.size)
    }

    @Test
    fun onlyTheCoresAccountIsReplayedAndEveryOtherLoginIsDropped() = runBlocking {
        // After the single-account migration the core kept alice (Navidrome first); bob and the
        // YouTube Music sign-in belonged to accounts it dropped.
        store.save(credential)
        store.save(bob)
        store.save(YtmLogin.credential("SAPISID=abc"))
        startReplay()
        core.emit(started(server(reachable = false)))
        assertEquals("never a SignIn the core would refuse", listOf("alice"), core.addServers.map { it.username })
        assertEquals(1, core.signIns.size)
        assertEquals(listOf(url to "alice"), store.keys())
        assertTrue(CoreHost.hasLogin(server(), CoreHost.logins.value))
        assertFalse(CoreHost.hasLogin(ytm(), CoreHost.logins.value))
    }

    @Test
    fun aKeptYouTubeMusicAccountKeepsOnlyItsSignIn() = runBlocking {
        store.save(credential)
        store.save(YtmLogin.credential("SAPISID=abc"))
        startReplay()
        core.emit(started(ytm()))
        assertEquals("SAPISID=abc", (core.signIns.single() as AccountSetup.YoutubeMusic).data.cookies)
        assertEquals(listOf(YtmLogin.KEY), store.keys())
    }

    @Test
    fun withoutAnAccountOneStoredLoginIsReplayedNavidromeFirst() = runBlocking {
        store.save(YtmLogin.credential("SAPISID=abc"))
        store.save(credential)
        startReplay()
        core.emit(started(null))
        assertEquals(listOf("alice"), core.addServers.map { it.username })
        assertEquals(1, core.signIns.size)
        // Once the core names the account, the other login goes.
        core.emit(accountChanged(server(reachable = false)))
        assertEquals(listOf(url to "alice"), store.keys())
    }

    @Test
    fun logOutClearsEveryLoginBeforeSignOutAndTheAccountNeverComesBack() = runBlocking {
        store.save(credential)
        startReplay()
        core.emit(started(server(reachable = false)))
        core.emit(accountChanged(server(reachable = true)))
        assertEquals(1, core.addServers.size)
        // A stray YouTube Music sign-in (an older install's) goes too.
        store.save(YtmLogin.credential("SAPISID=abc"))
        var storeEmptyAtSignOut: Boolean? = null
        core.onDispatch = { c -> if (c is Command.SignOut) storeEmptyAtSignOut = store.keys().isEmpty() }
        CoreHost.signOut(core::dispatch)
        assertEquals("every credential is gone before SignOut reaches the core", true, storeEmptyAtSignOut)
        assertFalse(CoreHost.hasLogin(server(), CoreHost.logins.value))
        // The core wipes the account and re-emits everything: Snapshot{account: null} then AccountChanged{null}.
        core.emit(snapshotOf(null))
        core.emit(accountChanged(null))
        assertEquals("nothing was replayed by the post-logout Snapshot", 1, core.addServers.size)
        assertTrue(store.keys().isEmpty())
    }

    @Test
    fun theCoreSignedOutDropsEveryLogin() = runBlocking {
        store.save(credential)
        startReplay()
        core.emit(started(server(reachable = false)))
        core.emit(accountChanged(null))
        assertTrue(store.keys().isEmpty())
    }

    @Test
    fun setupLoginIsStoredOnlyOnceTheServerIsReachableWithIt() = runBlocking {
        startReplay()
        core.emit(started(null))
        assertEquals(0, core.addServers.size)
        CoreHost.login(core::dispatch, credential)
        assertEquals(1, core.addServers.size)
        assertNull("not stored before the core verified it", store.get(url, "alice"))
        // Install-time account for a persisted server: reachable=false, still unverified.
        core.emit(accountChanged(server(reachable = false)))
        assertNull(store.get(url, "alice"))
        core.emit(accountChanged(server(reachable = true)))
        assertEquals("secret", store.get(url, "alice")?.password)
        assertTrue(CoreHost.hasLogin(server(), CoreHost.logins.value))
    }

    @Test
    fun refusedSetupLoginIsNeverStored() = runBlocking {
        startReplay()
        core.emit(started(null))
        CoreHost.login(core::dispatch, credential)
        core.emit(authError())
        core.emit(accountChanged(server(reachable = true)))
        assertNull("a login refused by the server is not saved, even when the account later shows up", store.get(url, "alice"))
        assertTrue(store.all().isEmpty())
    }

    @Test
    fun storedLoginRefusedByTheServerIsRemoved() = runBlocking {
        store.save(credential)
        startReplay()
        core.emit(started(server(reachable = false)))
        assertEquals(1, core.addServers.size)
        core.emit(authError())
        assertTrue("the stale password is not replayed forever", store.all().isEmpty())
        assertFalse(CoreHost.hasLogin(server(), CoreHost.logins.value))
    }

    @Test
    fun accountChangesPruneLoginsOnlyAfterTheReplay() = runBlocking {
        store.save(credential)
        startReplay()
        // Before the replay an AccountChanged must not prune what the replay is about to use.
        core.emit(accountChanged(null))
        assertEquals(1, store.all().size)
        core.emit(started(null))
        assertEquals(1, core.addServers.size)
        core.emit(accountChanged(server(user = "someone-else")))
        assertTrue("a login for an account the core doesn't have is dropped", store.all().isEmpty())
    }

    @Test
    fun youTubeMusicCountsAsLoggedInByItsFixedKeyOrWhenAnonymous() = runBlocking {
        startReplay()
        core.emit(started(null))
        assertFalse(CoreHost.hasLogin(ytm(), CoreHost.logins.value))
        CoreHost.ytmLogin(core::dispatch, "SAPISID=abc")
        core.emit(accountChanged(ytm()))
        core.emit(signedIn(ytm()))
        assertTrue("a channel id account is logged in through YtmLogin.KEY", CoreHost.hasLogin(ytm(), CoreHost.logins.value))
        assertTrue(CoreHost.hasLogin(ytm().copy(id = AccountIds.YTM_ANON), emptySet()))
        assertTrue("YouTube Music has no version floor", CoreHost.meetsFloor(ytm().copy(capabilities = caps.copy(meetsFloor = false))))
        assertFalse(CoreHost.meetsFloor(server().copy(capabilities = caps.copy(meetsFloor = false))))
    }

    @Test
    fun aRefusedSecondAccountKeepsTheSignedInOnesLogin() = runBlocking {
        store.save(credential)
        startReplay()
        core.emit(started(server(reachable = true)))
        // Setup can't offer this any more, but should a second sign-in reach the core it says
        // "log out first" about the account tried, not the one signed in.
        CoreHost.login(core::dispatch, bob)
        core.emit(authError(ServerCredentialStore.key(bob.url, bob.username)))
        assertEquals("secret", store.get(url, "alice")?.password)
        core.emit(accountChanged(server(reachable = true)))
        assertNull("the refused login is never saved", store.get(bob.url, bob.username))
        assertTrue(CoreHost.hasLogin(server(), CoreHost.logins.value))
    }

    @Test
    fun anAuthErrorAboutYouTubeMusicDropsItsSignInOnly() = runBlocking {
        store.save(YtmLogin.credential("SAPISID=abc"))
        startReplay()
        core.emit(started(ytm()))
        core.emit(authError())
        assertTrue("an error naming no account is not pinned on YouTube Music", CoreHost.hasLogin(ytm(), CoreHost.logins.value))
        core.emit(authError(ytm().id))
        assertFalse("a YouTube Music refusal drops its fixed-key login", CoreHost.hasLogin(ytm(), CoreHost.logins.value))
    }

    @Test
    fun anExpiredYouTubeMusicSignInVoidsItsPendingLogin() = runBlocking {
        startReplay()
        core.emit(started(null))
        CoreHost.ytmLogin(core::dispatch, "SAPISID=abc")
        core.emit(Event.YtmSignInExpired(EventYtmSignInExpiredInner("UCme")))
        core.emit(accountChanged(ytm()))
        assertTrue("the expired sign-in is not stored", store.keys().isEmpty())
    }

    @Test
    fun anUnreadableYouTubeMusicSignInNeedsReloginUnderItsFixedKey() {
        val unreadable = setOf(CoreHost.ytmLoginKey)
        assertTrue("the sign-in is stored under YtmLogin.KEY, not the channel id", CoreHost.needsRelogin(ytm(), unreadable))
        assertFalse(CoreHost.needsRelogin(ytm(), emptySet()))
        assertFalse("anonymous has nothing to read", CoreHost.needsRelogin(ytm().copy(id = AccountIds.YTM_ANON), unreadable))
        assertTrue(CoreHost.needsRelogin(server(), setOf(server().id)))
        assertFalse(CoreHost.needsRelogin(server(), unreadable))
    }

    @Test
    fun aYouTubeMusicSignInTheCoreRefusesIsNeverStored() = runBlocking {
        startReplay()
        core.emit(started(ytm()))
        val signedInBefore = YtmLogin.credential("SAPISID=first")
        store.save(signedInBefore)
        // Another Google account's cookies: the core's account update shows the account already
        // signed in, unchanged, then refuses the new cookies.
        CoreHost.ytmLogin(core::dispatch, "SAPISID=other")
        core.emit(accountChanged(ytm()))
        core.emit(Event.YtmSignInFailed(EventYtmSignInFailedInner("You're signed in to another account. Log out first.")))
        assertEquals("the first sign-in stays", "SAPISID=first", store.get(YtmLogin.URL, YtmLogin.USER)?.password)
        // A late YtmSignedIn for something else doesn't store the dropped cookies either.
        core.emit(signedIn(ytm()))
        assertEquals("SAPISID=first", store.get(YtmLogin.URL, YtmLogin.USER)?.password)
    }

    private class ScriptedStore : ServerCredentialStore {
        private val delegate = InMemoryCredentialStore()
        var saveResult: CredentialSave? = null
        var lookupOverride: ((String, String) -> CredentialLookup)? = null
        override fun keys() = delegate.keys()
        override fun lookup(url: String, username: String) = lookupOverride?.invoke(url, username) ?: delegate.lookup(url, username)
        override fun save(credential: ServerCredential): CredentialSave {
            saveResult?.let { return it }
            return delegate.save(credential)
        }
        override fun remove(url: String, username: String) = delegate.remove(url, username)
    }

    @Test
    fun keystoreSaveFailureSurfacesErrorInsteadOfSilentReauthLoop() = runBlocking {
        val failing = ScriptedStore()
        failing.saveResult = CredentialSave.Failed("ProviderException: Keystore operation failed")
        CoreHost.credentials = failing
        replay = kotlinx.coroutines.CoroutineScope(coroutineContext + Job()).launch(start = CoroutineStart.UNDISPATCHED) { CoreHost.replayCredentials(core, failing) }
        core.emit(started(null))
        CoreHost.login(core::dispatch, credential)
        core.emit(accountChanged(server(reachable = true)))
        assertFalse(CoreHost.hasLogin(server(), CoreHost.logins.value))
        assertEquals("ProviderException: Keystore operation failed", CoreHost.credentialSaveError.value)
        // Retrying clears the old error first; succeeding keeps it cleared.
        failing.saveResult = null
        CoreHost.login(core::dispatch, credential)
        assertNull(CoreHost.credentialSaveError.value)
        core.emit(accountChanged(server(reachable = true)))
        assertTrue(CoreHost.hasLogin(server(), CoreHost.logins.value))
        assertNull(CoreHost.credentialSaveError.value)
    }

    @Test
    fun unreadableReadbackAfterSaveSurfacesError() = runBlocking {
        val flaky = ScriptedStore()
        flaky.lookupOverride = { _, _ -> CredentialLookup.Missing }
        CoreHost.credentials = flaky
        replay = kotlinx.coroutines.CoroutineScope(coroutineContext + Job()).launch(start = CoroutineStart.UNDISPATCHED) { CoreHost.replayCredentials(core, flaky) }
        core.emit(started(null))
        CoreHost.login(core::dispatch, credential)
        core.emit(accountChanged(server(reachable = true)))
        assertFalse(CoreHost.hasLogin(server(), CoreHost.logins.value))
        assertTrue(CoreHost.credentialSaveError.value?.isNotBlank() == true)
        // Unavailable readback reports its specific reason.
        flaky.lookupOverride = { _, _ -> CredentialLookup.Unavailable("KeyStoreException") }
        CoreHost.login(core::dispatch, credential)
        core.emit(accountChanged(server(reachable = true)))
        assertEquals("KeyStoreException", CoreHost.credentialSaveError.value)
        // Logging out clears the error.
        CoreHost.signOut(core::dispatch)
        assertNull(CoreHost.credentialSaveError.value)
    }

    @Test
    fun youTubeMusicSaveFailureSurfacesErrorExceptForAnonymous() = runBlocking {
        val failing = ScriptedStore()
        failing.saveResult = CredentialSave.Failed("KeyStoreException: broken")
        CoreHost.credentials = failing
        replay = kotlinx.coroutines.CoroutineScope(coroutineContext + Job()).launch(start = CoroutineStart.UNDISPATCHED) { CoreHost.replayCredentials(core, failing) }
        core.emit(started(null))
        CoreHost.ytmLogin(core::dispatch, null)
        core.emit(signedIn(ytm().copy(id = AccountIds.YTM_ANON)))
        assertNull("anonymous YTM needs no stored credential", CoreHost.credentialSaveError.value)
        CoreHost.ytmLogin(core::dispatch, "SAPISID=abc")
        core.emit(signedIn(ytm()))
        assertEquals("KeyStoreException: broken", CoreHost.credentialSaveError.value)
    }
}
