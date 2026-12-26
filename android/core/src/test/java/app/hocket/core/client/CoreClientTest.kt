package app.hocket.core.client

import app.hocket.core.Commands
import app.hocket.core.Saver
import app.hocket.core.SettingKeys
import app.hocket.core.engaged
import app.hocket.core.has
import app.hocket.core.api.*
import app.hocket.core.fake.FakeCore
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class CoreClientTest {
    private var clock = 5_000_000.0

    @Test
    fun roomDiagnosticsAreCollectedOnceAndReusedBriefly() = runTest {
        val core = FakeCore(seed = 3, timers = false, now = { clock }, dispatcher = Dispatchers.Unconfined)
        val client = CoreClient(core, backgroundScope, now = { clock })
        runCurrent()
        client.requestSnapshot()
        client.dispatch(Commands.setSetting(app.hocket.core.SettingKeys.DEVELOPER_MODE, "true"))
        runCurrent()
        val first = client.collectRoomDiagnostics()
        assertTrue(first!!.contains("Laptop"))
        val id = client.roomDiagnostics.value!!.requestId
        assertTrue(client.roomDiagnostics.value!!.done)
        // Within the room's limit: reused, nothing asked.
        clock += 5_000
        assertEquals(first, client.collectRoomDiagnostics())
        assertEquals(id, client.roomDiagnostics.value!!.requestId)
        // Forced (Refresh), or later: asked again.
        assertNotNull(client.collectRoomDiagnostics(force = true))
        val forced = client.roomDiagnostics.value!!.requestId
        assertTrue(forced != id)
        clock += REUSE_ROOM_COLLECTION_MS
        client.collectRoomDiagnostics()
        assertTrue(client.roomDiagnostics.value!!.requestId != forced)
    }

    /** Select all over a named list is that list's rows by query (less the unticked), not the ids the client knows. */
    @Test
    fun selectAllOverANamedListTargetsItsRows() = runTest {
        val core = FakeCore(seed = 3, timers = false, now = { clock }, dispatcher = Dispatchers.Unconfined)
        val client = CoreClient(core, backgroundScope, now = { clock })
        runCurrent()
        val songs = Commands.songsList(SortOrder.Title, false)
        assertFalse("nothing named yet", client.selectAllListed())
        client.setSelectionList(SelectionKind.Tracks, songs, 40)
        assertTrue(client.selectAllListed())
        assertEquals(40, client.selection.value.count)
        assertEquals(Commands.rows(songs), client.selectionTarget())
        client.toggleSelected(SelectionKind.Tracks, "t1")
        assertEquals(Commands.rows(songs, exclude = listOf("t1")), client.selectionTarget())
        // Another list replaces it: the select-all over the old one doesn't carry over.
        val albums = Commands.albumsList(SortOrder.Title, false, pinned = listOf("al1"))
        client.setSelectionList(SelectionKind.Albums, albums, 10)
        client.selectAllListed()
        assertEquals(Commands.rows(albums), client.selectionTarget())
        client.clearSelectionList(songs)
        assertEquals("a stale clear leaves the current list", Commands.rows(albums), client.selectionTarget())
        client.clearSelectionList(albums)
        client.clearSelection()
        client.toggleSelected(SelectionKind.Albums, "al2")
        assertEquals(Commands.albums(listOf("al2")), client.selectionTarget())
    }

    /**
     * A screen whose list changes (a filter, sort or pin) disposes the old list's effect before the
     * new one names its list: the select-all over the old list still doesn't carry over.
     */
    @Test
    fun selectAllDoesNotCarryOverWhenAScreensListChanges() = runTest {
        val core = FakeCore(seed = 3, timers = false, now = { clock }, dispatcher = Dispatchers.Unconfined)
        val client = CoreClient(core, backgroundScope, now = { clock })
        runCurrent()
        val byTitle = Commands.songsList(SortOrder.Title, false)
        val byArtist = Commands.songsList(SortOrder.Artist, false)
        client.setSelectionList(SelectionKind.Tracks, byTitle, 40)
        client.selectAllListed()
        client.toggleSelected(SelectionKind.Tracks, "t1")
        // Compose's order: the old key's onDispose, then the new key's effect.
        client.clearSelectionList(byTitle)
        // Meanwhile (the new list's total not known yet) the inverted selection names nothing,
        // never its unticked rows as if they were the picked ones.
        assertEquals(ActionTarget.None, client.selectionTarget())
        client.setSelectionList(SelectionKind.Tracks, byArtist, 40)
        assertFalse(client.selection.value.active)
        // The same list named again (a screen recreated) keeps its select-all.
        client.selectAllListed()
        client.clearSelectionList(byArtist)
        client.setSelectionList(SelectionKind.Tracks, byArtist, 40)
        assertEquals(Commands.rows(byArtist), client.selectionTarget())
    }

    @Test
    fun reportUploadFollowsTheCoresEvents() = runTest {
        val core = FakeCore(seed = 3, timers = false, now = { clock }, dispatcher = Dispatchers.Unconfined)
        val client = CoreClient(core, backgroundScope, now = { clock })
        runCurrent()
        client.requestSnapshot()
        runCurrent()
        assertEquals(null, client.reportUpload.value)
        val seen = mutableListOf<ReportUploadState>()
        backgroundScope.launch { core.events.collect { e -> if (e is Event.ReportUploadChanged) e.data.status?.state?.let { if (seen.lastOrNull() != it) seen += it } } }
        runCurrent()
        client.startReportUpload("Queue jumped", "bundle text", listOf(ReportAttachment("/tmp/x.jpg", ReportAttachmentKind.Screenshot, deleteAfter = true)))
        runCurrent()
        val done = client.reportUpload.value!!
        assertEquals(ReportUploadState.Done, done.state)
        assertEquals(FakeCore.FAKE_REPORT_ID, done.reportId)
        assertEquals(done.totalBytes, done.sentBytes, 0.0)
        assertEquals(listOf(ReportUploadState.Uploading, ReportUploadState.Done), seen)
        // A snapshot asks the core where it stands, and agrees.
        client.requestSnapshot()
        runCurrent()
        assertEquals(ReportUploadState.Done, client.reportUpload.value?.state)
        client.dismissReportUpload()
        runCurrent()
        assertEquals(null, client.reportUpload.value)
        // An event wins over a startup answer that was already on its way.
        client.onEvent(Event.ReportUploadChanged(EventReportUploadChangedInner(ReportUploadStatus(ReportUploadState.Failed, 10.0, 20.0, null, ReportUploadError.Network, "reset", 1.0))))
        assertEquals(ReportUploadError.Network, client.reportUpload.value?.error)
    }

    @Test
    fun snapshotPopulatesStateFlows() = runTest {
        val core = FakeCore(seed = 3, timers = false, now = { clock }, dispatcher = Dispatchers.Unconfined)
        val client = CoreClient(core, backgroundScope, now = { clock })
        runCurrent() // background tasks only run on runCurrent(); advanceUntilIdle stops when no foreground task is pending
        client.requestSnapshot()
        runCurrent()
        assertTrue(client.started.value)
        assertNotNull(client.account.value)
        assertNotNull(client.nowPlaying.value)
        assertTrue(client.isPlaying.value)
        assertTrue(client.savedQueues.value.isNotEmpty())
        assertTrue(client.pins.value.isNotEmpty())
        assertTrue(client.finishedWithProblems.value)
        assertEquals(1, client.problems.value.size)
    }

    @Test
    fun clearingTheLyricsCacheForgetsHeldLyricsAndRefetchesThePlayingTracks() = runTest {
        val core = FakeCore(seed = 3, timers = false, now = { clock }, dispatcher = Dispatchers.Unconfined)
        val client = CoreClient(core, backgroundScope, now = { clock })
        runCurrent()
        client.requestSnapshot()
        runCurrent()
        val playing = client.nowPlaying.value!!.track.id
        val other = core.library.tracks.first { it.id != playing }.id
        client.dispatch(Commands.fetchLyrics(other))
        runCurrent()
        assertTrue(client.lyrics.value.containsKey(other))
        val generation = client.lyricsGeneration.value
        client.dispatch(Commands.clearLyricsCache())
        runCurrent()
        assertEquals(generation + 1, client.lyricsGeneration.value)
        // Only the playing track's lyrics come back (fetched again); the rest are gone.
        assertEquals(setOf(playing), client.lyrics.value.keys)
    }

    @Test
    fun eventsUpdateDerivedState() = runTest {
        val core = FakeCore(seed = 3, timers = false, now = { clock }, dispatcher = Dispatchers.Unconfined)
        val client = CoreClient(core, backgroundScope, now = { clock })
        runCurrent() // background tasks only run on runCurrent(); advanceUntilIdle stops when no foreground task is pending
        client.requestSnapshot()
        runCurrent()
        val before = client.nowPlaying.value!!.track.id
        client.dispatch(Command.Next)
        runCurrent()
        assertTrue(client.nowPlaying.value!!.track.id != before)
        assertTrue(client.undo.value.canUndo || client.queue.value.historyCount > 0u)
        client.dispatch(Command.Pause)
        runCurrent()
        assertFalse(client.isPlaying.value)
    }

    @Test
    fun aJoinLinkSetsTheCoordinatorAndItsKeyAndANewAddressForgetsTheKey() = runTest {
        val core = FakeCore(seed = 3, timers = false, now = { clock }, dispatcher = Dispatchers.Unconfined)
        val client = CoreClient(core, backgroundScope, now = { clock })
        runCurrent()
        assertEquals(false, client.connection.value.joinKey)
        client.dispatch(Command.SetCoordinatorJoin(CommandSetCoordinatorJoinInner("wss://c.example/ws", "ab".repeat(32))))
        runCurrent()
        assertEquals("wss://c.example/ws", client.connection.value.coordinatorUrl)
        assertEquals(true, client.connection.value.joinKey)
        // The same address keeps the key; forgetting it keeps the address.
        client.dispatch(Commands.setCoordinatorUrl("wss://c.example/ws"))
        runCurrent()
        assertEquals(true, client.connection.value.joinKey)
        client.dispatch(Command.SetCoordinatorJoin(CommandSetCoordinatorJoinInner("wss://c.example/ws", null)))
        runCurrent()
        assertEquals("wss://c.example/ws", client.connection.value.coordinatorUrl)
        assertEquals(false, client.connection.value.joinKey)
        // Another address forgets it.
        client.dispatch(Command.SetCoordinatorJoin(CommandSetCoordinatorJoinInner("wss://c.example/ws", "cd".repeat(32))))
        client.dispatch(Commands.setCoordinatorUrl("wss://other.example/ws"))
        runCurrent()
        assertEquals("wss://other.example/ws", client.connection.value.coordinatorUrl)
        assertEquals(false, client.connection.value.joinKey)
    }

    @Test
    fun networkAndCodedNoticesFollowTheirEvents() = runTest {
        val core = FakeCore(seed = 3, timers = false, now = { clock }, dispatcher = Dispatchers.Unconfined)
        val client = CoreClient(core, backgroundScope, now = { clock })
        runCurrent()
        client.requestSnapshot()
        runCurrent()
        // NetworkChanged keeps `network` current (the snapshot alone would go stale).
        client.onEvent(Event.NetworkChanged(EventNetworkChangedInner(NetworkState(NetworkKind.Cellular, true, null))))
        assertEquals(NetworkKind.Cellular, client.network.value?.kind)
        client.dispatch(Commands.setNetworkState(NetworkState(NetworkKind.Offline, false, null)))
        runCurrent()
        assertEquals(NetworkKind.Offline, client.network.value?.kind)
        // A notice carries its stable code; an all-null one clears it.
        client.onEvent(Event.PlayerNotice(EventPlayerNoticeInner("Couldn't play X, skipped", PlayerNoticeCode.CouldNotPlaySkipped, "X")))
        assertEquals(PlayerNoticeCode.CouldNotPlaySkipped, client.playerNotice.value?.code)
        assertEquals("X", client.playerNotice.value?.detail)
        client.onEvent(Event.PlayerNotice(EventPlayerNoticeInner()))
        assertEquals(null, client.playerNotice.value)
    }

    @Test
    fun batterySaverFollowsItsEventWithoutASnapshot() = runTest {
        val core = FakeCore(seed = 3, timers = false, now = { clock }, dispatcher = Dispatchers.Unconfined)
        val client = CoreClient(core, backgroundScope, now = { clock })
        runCurrent()
        client.requestSnapshot()
        runCurrent()
        assertFalse(client.batterySaver.value.engaged)
        val max = Saver.resolve(SaverLevel.Max, SaverLevel.Medium, true, false, emptyList())
        client.onEvent(Event.BatterySaverChanged(EventBatterySaverChangedInner(max)))
        assertTrue(client.batterySaver.value.has(SaverFeature.SimpleLyrics))
        client.onEvent(Event.BatterySaverChanged(EventBatterySaverChangedInner(Saver.OFF)))
        assertFalse(client.batterySaver.value.engaged)
        // Through the core: the system's power saver engages the automatic level (medium).
        client.dispatch(Commands.setPowerSave(true))
        runCurrent()
        assertEquals(SaverLevel.Medium, client.batterySaver.value.level)
        assertTrue(client.batterySaver.value.automatic)
        // A stronger level chosen here holds over it.
        client.dispatch(Commands.setSetting(SettingKeys.BATTERY_LEVEL, Saver.levelValue(SaverLevel.Max)))
        runCurrent()
        assertEquals(SaverLevel.Max, client.batterySaver.value.level)
        client.dispatch(Commands.setPowerSave(false))
        client.dispatch(Commands.setSetting(SettingKeys.BATTERY_LEVEL, Saver.levelValue(SaverLevel.Off)))
        runCurrent()
        assertFalse(client.batterySaver.value.engaged)
    }

    @Test
    fun positionExtrapolatesFromStamp() = runTest {
        val core = FakeCore(seed = 3, timers = false, now = { clock }, dispatcher = Dispatchers.Unconfined)
        val client = CoreClient(core, backgroundScope, now = { clock })
        runCurrent() // background tasks only run on runCurrent(); advanceUntilIdle stops when no foreground task is pending
        client.requestSnapshot()
        runCurrent()
        client.dispatch(Commands.seekTo(10_000))
        runCurrent()
        assertEquals(10_000L, client.positionNow())
        clock += 2_500
        assertEquals(12_500L, client.positionNow())
    }

    @Test
    fun positionTicksDoNotPublishANewTransportState() = runTest {
        val core = FakeCore(seed = 3, timers = false, now = { clock }, dispatcher = Dispatchers.Unconfined)
        val client = CoreClient(core, backgroundScope, now = { clock })
        runCurrent()
        client.requestSnapshot()
        runCurrent()
        val published = client.transport.value
        val tick = published.copy(
            position = published.position.copy(
                positionMs = published.position.positionMs + 750u,
                takenAt = published.position.takenAt + 750.0,
            ),
        )
        client.onEvent(Event.TransportChanged(EventTransportChangedInner(tick)))
        assertSame(published, client.transport.value)
        clock = tick.position.takenAt
        assertEquals(tick.position.positionMs.toLong(), client.positionNow())
        val paused = tick.copy(position = tick.position.copy(isPlaying = false, rate = 0.0))
        client.onEvent(Event.TransportChanged(EventTransportChangedInner(paused)))
        assertEquals(false, client.transport.value.position.isPlaying)
    }

    @Test
    fun libraryChangedInvalidatesPageCaches() = runTest {
        val core = FakeCore(seed = 3, timers = false, now = { clock }, dispatcher = Dispatchers.Unconfined)
        val client = CoreClient(core, backgroundScope, now = { clock })
        runCurrent() // background tasks only run on runCurrent(); advanceUntilIdle stops when no foreground task is pending
        client.requestSnapshot()
        runCurrent()
        val key = TrackListKey(core.library.serverId, SortOrder.Title, false)
        client.trackPages.ensure(key, 0)
        runCurrent()
        assertTrue(client.trackPages.state(key).value.known)
        client.onEvent(Event.LibraryChanged(EventLibraryChangedInner(core.library.serverId, listOf("tracks"), emptyList())))
        assertTrue("stale-while-revalidate keeps existing rows visible", client.trackPages.state(key).value.known)
        assertEquals(setOf(0), client.trackPages.state(key).value.stalePages)
        assertEquals(1, client.trackPages.state(key).value.generation)
    }

    @Test
    fun libraryChangedDoesNotWipePlaylistPagesOnATrackOnlyUpdate() = runTest {
        val core = FakeCore(seed = 3, timers = false, now = { clock }, dispatcher = Dispatchers.Unconfined)
        val client = CoreClient(core, backgroundScope, now = { clock })
        runCurrent()
        client.requestSnapshot()
        runCurrent()
        val tracks = TrackListKey(core.library.serverId, SortOrder.Title, false)
        val playlists = PlaylistTracksKey("p1")
        client.trackPages.ensure(tracks, 0)
        client.playlistTrackPages.ensure(playlists, 0)
        runCurrent()
        val playlistGen = client.playlistTrackPages.state(playlists).value.generation
        client.onEvent(Event.LibraryChanged(EventLibraryChangedInner(core.library.serverId, listOf("tracks"), emptyList())))
        assertEquals(setOf(0), client.trackPages.state(tracks).value.stalePages)
        assertEquals(playlistGen, client.playlistTrackPages.state(playlists).value.generation)
        assertEquals(emptySet<Int>(), client.playlistTrackPages.state(playlists).value.stalePages)
    }

    @Test
    fun lyricsCacheEvictsOldestDocuments() = runTest {
        val core = FakeCore(seed = 3, timers = false, now = { clock }, dispatcher = Dispatchers.Unconfined)
        val client = CoreClient(core, backgroundScope, now = { clock })
        runCurrent()
        val extra = 5
        repeat(CoreClient.LYRICS_CACHE_CAP + extra) { i ->
            client.onEvent(Event.LyricsChanged(EventLyricsChangedInner("t$i", null)))
        }
        assertEquals(CoreClient.LYRICS_CACHE_CAP, client.lyrics.value.size)
        assertFalse(client.lyrics.value.containsKey("t0"))
        assertTrue(client.lyrics.value.containsKey("t${CoreClient.LYRICS_CACHE_CAP + extra - 1}"))
    }

    @Test
    fun lyricsCacheKeepsThePlayingTracksDocument() = runTest {
        val core = FakeCore(seed = 3, startPlaying = true, timers = false, now = { clock }, dispatcher = Dispatchers.Unconfined)
        val client = CoreClient(core, backgroundScope, now = { clock })
        client.requestSnapshot()
        runCurrent()
        val playing = client.nowPlaying.value!!.track.id
        client.onEvent(Event.LyricsChanged(EventLyricsChangedInner(playing, null)))
        // Many other songs' details opened while it plays.
        repeat(CoreClient.LYRICS_CACHE_CAP + 5) { i -> client.onEvent(Event.LyricsChanged(EventLyricsChangedInner("t$i", null))) }
        assertEquals(CoreClient.LYRICS_CACHE_CAP, client.lyrics.value.size)
        assertTrue(client.lyrics.value.containsKey(playing))
    }

    @Test
    fun selectionPublishesToCore() = runTest {
        val core = FakeCore(seed = 3, timers = false, now = { clock }, dispatcher = Dispatchers.Unconfined)
        val client = CoreClient(core, backgroundScope, now = { clock })
        runCurrent() // background tasks only run on runCurrent(); advanceUntilIdle stops when no foreground task is pending
        client.toggleSelected(SelectionKind.Tracks, "t1")
        client.toggleSelected(SelectionKind.Tracks, "t2")
        assertEquals(2, client.selection.value.count)
        client.selectAll(SelectionKind.Tracks, 1000)
        assertEquals(1000, client.selection.value.count)
        client.toggleSelected(SelectionKind.Albums, "al1") // switching kind clears the old selection
        assertEquals(SelectionKind.Albums, client.selectionKind.value)
        assertEquals(1, client.selection.value.count)
        client.clearSelection()
        assertFalse(client.selection.value.active)
    }
}
