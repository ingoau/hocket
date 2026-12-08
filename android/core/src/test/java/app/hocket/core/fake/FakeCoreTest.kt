package app.hocket.core.fake

import app.hocket.core.groupEntries
import app.hocket.core.historyEntries
import app.hocket.core.restEntries
import app.hocket.core.ActionIds
import app.hocket.core.Commands
import app.hocket.core.QueueWindows
import app.hocket.core.SettingKeys
import app.hocket.core.Queries
import app.hocket.core.MenuItemIds
import app.hocket.core.api.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.filterIsInstance
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class FakeCoreTest {
    private var clock = 1_000_000.0

    private fun core(startWithServer: Boolean = true, startPlaying: Boolean = true) =
        FakeCore(seed = 1, startWithServer = startWithServer, startPlaying = startPlaying, timers = false, now = { clock }, dispatcher = Dispatchers.Unconfined)

    private suspend fun FakeCore.queue(): QueueView = (query(Query.Queue) as QueryResult.Queue).data
    private suspend fun FakeCore.snapshot(): Snapshot = (query(Query.Snapshot) as QueryResult.SnapshotResult).data

    @Test
    fun startEmitsSnapshotWithLibraryAndQueue() = runTest {
        val core = core()
        val started = async { core.events.filterIsInstance<Event.Started>().first() }
        core.dispatchAndWait(Command.Start)
        val snap = started.await().data.snapshot
        assertTrue(snap.account!!.capabilities.meetsFloor)
        assertNotNull(snap.queue.current)
        assertTrue(snap.queue.restEntries.isNotEmpty())
        assertEquals(1, snap.queue.groupEntries.size)
        assertNotNull(snap.resumeOffer)
        assertTrue(snap.transport.position.isPlaying)
    }

    @Test
    fun startedIsEmittedOncePerCoreAndRequestSnapshotEmitsSnapshot() = runTest {
        val core = core()
        val seen = ArrayList<Event>()
        val job = launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) { core.events.collect { seen += it } }
        core.dispatchAndWait(Command.Start)
        core.dispatchAndWait(Command.RequestSnapshot)
        core.dispatchAndWait(Command.Start)
        core.dispatchAndWait(Command.RequestSnapshot)
        advanceUntilIdle()
        assertEquals("Started exactly once", 1, seen.count { it is Event.Started })
        assertEquals("every later re-emit is a Snapshot", 3, seen.count { it is Event.Snapshot })
        assertEquals(seen.indexOfFirst { it is Event.Started }, seen.indexOfFirst { it is Event.Started || it is Event.Snapshot })
        job.cancel()
    }

    @Test
    fun setupFlowAddsServerAndSyncs() = runTest {
        val core = core(startWithServer = false)
        assertNull(core.snapshot().account)
        core.dispatchAndWait(Commands.addNavidrome("https://music.example", "ada", "pw"))
        val snap = core.snapshot()
        assertEquals("ada", snap.account?.username)
        assertTrue(snap.syncProgress!!.finished)
        assertTrue(snap.jobs.any { it.kind == JobKind.LibrarySync && it.state == JobState.Done })
    }

    @Test
    fun wrongPasswordIsAnAuthError() = runTest {
        val core = core(startWithServer = false)
        val err = async { core.events.filterIsInstance<Event.Error>().first() }
        core.dispatchAndWait(Commands.addNavidrome("https://music.example", "ada", "wrong"))
        assertEquals(ErrorKind.Auth, err.await().data.kind)
        assertNull(core.snapshot().account)
    }

    @Test
    fun oldServerFailsTheFloor() = runTest {
        val core = core(startWithServer = false)
        core.dispatchAndWait(Commands.addNavidrome("https://old.example", "ada", "pw"))
        assertFalse(core.snapshot().account!!.capabilities.meetsFloor)
    }

    @Test
    fun aSecondAccountIsRefusedUntilLoggedOut() = runTest {
        val core = core(startWithServer = false)
        core.dispatchAndWait(Commands.addNavidrome("https://music.example", "ada", "pw"))
        val err = async { core.events.filterIsInstance<Event.Error>().first() }
        core.dispatchAndWait(Commands.addNavidrome("https://other.example", "bob", "pw"))
        assertEquals(ErrorKind.Auth, err.await().data.kind)
        assertTrue(err.await().data.message.contains("Log out first"))
        assertTrue("the error names the account tried, not the signed-in one", err.await().data.account_id != core.snapshot().account?.id)
        assertEquals("ada", core.snapshot().account?.username)
        // YouTube Music is another account too.
        core.dispatchAndWait(Commands.addYoutubeMusic(null))
        assertEquals(AccountKind.Navidrome, core.snapshot().account?.kind)
        // The same account signs in again (a changed password, say).
        core.dispatchAndWait(Commands.addNavidrome("https://music.example/", "ada", "new"))
        assertEquals("ada", core.snapshot().account?.username)
    }

    @Test
    fun anonymousYouTubeMusicMaySignInToGoogle() = runTest {
        val core = core(startWithServer = false)
        core.dispatchAndWait(Commands.addYoutubeMusic(null))
        assertEquals("ytm:anon", core.snapshot().account?.id)
        val changed = async { core.events.filterIsInstance<Event.AccountChanged>().first() }
        core.dispatchAndWait(Commands.addYoutubeMusic("SAPISID=abc"))
        assertEquals("UCfakeChannel", changed.await().data.account?.id)
        // A signed-in account doesn't go back to anonymous without logging out.
        core.dispatchAndWait(Commands.addYoutubeMusic(null))
        assertEquals("UCfakeChannel", core.snapshot().account?.id)
    }

    @Test
    fun signOutPreviewCountsDownloadsAndUnsentChanges() = runTest {
        val core = core()
        core.dispatchAndWait(Command.Start)
        core.unsentChanges = 3
        val preview = (core.query(Queries.signOutPreview) as QueryResult.SignOutPreview).data
        val downloaded = core.library.tracks.filter { it.offline == OfflineState.Downloaded }
        assertEquals(3u, preview.unsentChanges)
        assertEquals(downloaded.size.toUInt(), preview.downloadedTracks)
        assertEquals(downloaded.sumOf { it.sizeBytes ?: 0.0 }, preview.downloadedBytes, 0.5)
        assertEquals(core.snapshot().account, (core.query(Queries.account) as QueryResult.Account).data)
    }

    @Test
    fun signOutForgetsTheAccountAndReplaysTheSnapshot() = runTest {
        val core = core()
        core.dispatchAndWait(Command.Start)
        core.dispatchAndWait(Commands.pin(Commands.trackPin(core.library.tracks[0].id)))
        val seen = ArrayList<Event>()
        val job = launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) { core.events.collect { seen += it } }
        core.dispatchAndWait(Commands.signOut)
        advanceUntilIdle()
        val snapshot = seen.filterIsInstance<Event.Snapshot>().single()
        assertNull(snapshot.data.snapshot.account)
        assertNull(seen.filterIsInstance<Event.AccountChanged>().last().data.account)
        assertTrue("snapshot before the account change", seen.indexOf(snapshot) < seen.indexOfLast { it is Event.AccountChanged })
        assertNull(core.snapshot().account)
        assertNull((core.query(Queries.account) as QueryResult.Account).data)
        // Anyone may sign in afterwards.
        core.dispatchAndWait(Commands.addYoutubeMusic(null))
        assertEquals("ytm:anon", core.snapshot().account?.id)
        job.cancel()
    }

    @Test
    fun transitionFadesAcrossTheHandoverAndASeekCutsIt() = runTest {
        val core = core()
        core.dispatchAndWait(Command.Start)
        val before = core.queue()
        val from = before.current!!.item.key
        core.beginTransition(fadeMs = 8_000)
        val started = core.snapshot().transport.transition!!
        assertEquals(from, started.fromKey)
        assertEquals(0u, started.startMs)
        assertEquals(8_000u, started.endMs)
        assertEquals(0u, started.elapsedMs)
        assertTrue(started.isPlaying)

        // Paused, its clock holds; resumed, it goes on.
        clock += 1_000
        core.dispatchAndWait(Command.Pause)
        clock += 5_000
        val paused = core.snapshot().transport.transition!!
        assertFalse(paused.isPlaying)
        assertEquals(1_000u, paused.elapsedMs)
        core.dispatchAndWait(Command.Play)

        clock += 3_000
        core.handOverTransition()
        // The incoming item plays; the transition carries on with its clock.
        val handed = core.snapshot()
        assertEquals(started.toKey, handed.queue.current!!.item.key)
        assertEquals(4_000u, handed.transport.transition!!.elapsedMs)
        assertEquals(from, handed.transport.transition!!.fromKey)

        // Gone once the outgoing tail has faded out.
        clock += 4_000
        assertNull(core.snapshot().transport.transition)

        core.dispatchAndWait(Command.Next)
        core.beginTransition()
        assertNotNull(core.snapshot().transport.transition)
        core.dispatchAndWait(Commands.seekTo(10_000))
        assertNull(core.snapshot().transport.transition)
    }

    @Test
    fun nextAndPreviousAreInverses() = runTest {
        val core = core()
        val before = core.queue()
        core.dispatchAndWait(Command.Next)
        val after = core.queue()
        assertEquals(before.groupEntries[0].track.id, after.current!!.track.id) // the group plays first
        assertEquals(before.current!!.item.key, after.historyEntries.last().item.key)
        core.dispatchAndWait(Command.Previous)
        val back = core.queue()
        assertEquals(before.current!!.item.key, back.current!!.item.key)
        // Back at the head of the group: membership rides with the entry.
        assertEquals(before.groupEntries.map { it.item.key }, back.groupEntries.map { it.item.key })
    }

    @Test
    fun playContextSavesOutgoingQueueAndIsUndoable() = runTest {
        val core = core()
        clock += 30_000 // played into the current track so the outgoing queue isn't trivial
        val album = core.library.albums[9]
        core.dispatchAndWait(Commands.playContext(Commands.albumContext(core.library.serverId, album.id, album.name), startIndex = 1))
        val q = core.queue()
        assertEquals(album.name, q.contextLabel)
        assertEquals(core.library.albumTracks(album.id)[1].id, q.current!!.track.id)
        val saved = (core.query(Query.SavedQueues) as QueryResult.SavedQueues).data
        assertTrue(saved.any { it.label == core.library.albums[5].name })
        val undo = (core.query(Query.UndoState) as QueryResult.Undo).data
        assertTrue(undo.canUndo)
        assertEquals("Play ${album.name}", undo.undoLabel)
        core.dispatchAndWait(Command.Undo)
        assertEquals(core.library.albums[5].name, core.queue().contextLabel)
    }

    @Test
    fun removeQueueItemsAndMove() = runTest {
        val core = core()
        val q = core.queue()
        val victim = q.restEntries[0]
        core.dispatchAndWait(Commands.removeQueueItems(listOf(victim.item.key)))
        val after = core.queue()
        assertFalse(after.entries.any { it.item.key == victim.item.key })
        // Into the group: right after the current entry, in it.
        val mover = after.restEntries[2]
        core.dispatchAndWait(Commands.moveQueueItem(mover.item.key, after.current!!.item.key, inGroup = true))
        val moved = core.queue()
        assertEquals(mover.item.key, moved.groupEntries[0].item.key)
        assertEquals(2u, moved.groupCount)
        // And out again, after the first entry past the group.
        val anchor = moved.restEntries[0]
        core.dispatchAndWait(Commands.moveQueueItem(mover.item.key, anchor.item.key, inGroup = false))
        val out = core.queue()
        assertEquals(1u, out.groupCount)
        assertEquals(mover.item.key, out.restEntries[1].item.key)
        assertEquals(false, out.restEntries[1].inGroup)
    }

    @Test
    fun playNextAddToQueueAndPlayLaterPlaceSongs() = runTest {
        val core = core()
        val server = core.library.serverId
        val ids = core.library.tracks.map { it.id }
        val group0 = core.queue().groupEntries.map { it.item.key }
        core.dispatchAndWait(Commands.addToQueue((listOf(ids[10])).map { TrackRef(server, it) }))
        var q = core.queue()
        // Add to queue: the end of the group.
        assertEquals(group0 + q.groupEntries.last().item.key, q.groupEntries.map { it.item.key })
        assertEquals(ids[10], q.groupEntries.last().track.id)
        core.dispatchAndWait(Commands.playNext((listOf(ids[11])).map { TrackRef(server, it) }))
        q = core.queue()
        // Play next: straight after the current song, ahead of the group, in it.
        assertEquals(ids[11], q.groupEntries.first().track.id)
        assertEquals(group0.size + 2, q.groupCount.toInt())
        core.dispatchAndWait(Commands.playLater((listOf(ids[12])).map { TrackRef(server, it) }))
        q = core.queue()
        // Play later: the end of the whole list, not queued but added.
        val last = q.entries.last()
        assertEquals(ids[12], last.track.id)
        assertEquals(true, last.item.added)
        assertEquals(false, last.inGroup)
        assertEquals(group0.size + 2, q.groupCount.toInt())
    }

    @Test
    fun clearAndStashTheGroup() = runTest {
        val core = core()
        core.dispatchAndWait(Commands.addToQueue((listOf(core.library.tracks[20].id)).map { TrackRef(core.library.serverId, it) }))
        val total = core.queue().total
        core.dispatchAndWait(Command.ClearQueueGroup)
        assertEquals(0u, core.queue().groupCount)
        assertEquals(total - 2u, core.queue().total)
        core.dispatchAndWait(Command.Undo)
        assertEquals(2u, core.queue().groupCount)
        val ids = core.queue().groupEntries.map { it.track.id }
        core.dispatchAndWait(Command.StashQueueGroup)
        assertEquals(0u, core.queue().groupCount)
        val stash = (core.query(Query.Stash) as QueryResult.StashItems).data.map { it.track.id }
        assertTrue(stash.containsAll(ids))
    }

    @Test
    fun theQueueSectionSettingHidesAddToQueue() = runTest {
        val core = core()
        val target = Commands.tracks((listOf(core.library.tracks[0].id)).map { TrackRef("fake-server", it) })
        suspend fun ids() = (core.query(Queries.actions("contextMenu", target)) as QueryResult.Actions).data.map { it.id }
        assertTrue(ActionIds.ADD_TO_QUEUE in ids())
        core.dispatchAndWait(Commands.setSetting(SettingKeys.QUEUE_SECTION, "false"))
        assertFalse(ActionIds.ADD_TO_QUEUE in ids())
        assertTrue(ActionIds.PLAY_NEXT in ids() && ActionIds.PLAY_LATER in ids())
        // Off, a group already there stays, and Play next joins it at its head.
        val group = core.queue().groupCount
        assertTrue(group > 0u)
        core.dispatchAndWait(Commands.playNext((listOf(core.library.tracks[1].id)).map { TrackRef(core.library.serverId, it) }))
        assertEquals(group + 1u, core.queue().groupCount)
        assertEquals(core.library.tracks[1].id, core.queue().groupEntries.first().track.id)
        // A drag inside it keeps the song in it (the sender's in_group decides).
        val keys = core.queue().groupEntries.map { it.item.key }
        core.dispatchAndWait(Commands.moveQueueItem(keys[0], keys[1], inGroup = true))
        assertEquals(listOf(keys[1], keys[0]) + keys.drop(2), core.queue().groupEntries.map { it.item.key })
        // With no group, Play next starts none.
        core.dispatchAndWait(Command.ClearQueueGroup)
        core.dispatchAndWait(Commands.playNext((listOf(core.library.tracks[2].id)).map { TrackRef(core.library.serverId, it) }))
        assertEquals(0u, core.queue().groupCount)
        assertEquals(core.library.tracks[2].id, core.queue().restEntries.first().track.id)
    }

    @Test
    fun insertTracksGoesAfterAnEntryClampedToTheGroup() = runTest {
        val core = core()
        val server = core.library.serverId
        val ids = core.library.tracks.map { it.id }
        val q0 = core.queue()
        val group = q0.groupEntries.map { it.item.key }
        val rest = q0.restEntries.map { it.item.key }
        // In the group after its first entry.
        core.dispatchAndWait(Commands.insertTracks((listOf(ids[30], ids[31])).map { TrackRef(server, it) }, after = group[0], inGroup = true))
        var q = core.queue()
        assertEquals(listOf(ids[30], ids[31]), q.groupEntries.drop(1).take(2).map { it.track.id })
        assertEquals(group.size + 2, q.groupCount.toInt())
        assertTrue(q.groupEntries.drop(1).take(2).all { it.item.added == true })
        // Out of the group but aimed inside it: just after the group.
        core.dispatchAndWait(Commands.insertTracks((listOf(ids[32])).map { TrackRef(server, it) }, after = group[0], inGroup = false))
        q = core.queue()
        assertEquals(ids[32], q.restEntries.first().track.id)
        assertEquals(group.size + 2, q.groupCount.toInt())
        // An entry ahead moves (by key); in the group past its end lands at its end.
        core.dispatchAndWait(Commands.insertTracks(emptyList(), after = rest[1], inGroup = true, keys = listOf(rest[2])))
        q = core.queue()
        assertEquals(rest[2], q.groupEntries.last().item.key)
        assertEquals(1, q.entries.count { it.item.key == rest[2] })
    }

    @Test
    fun theViewIsAWindowAndQueueRangePagesTheRest() = runTest {
        val core = core()
        val many = core.library.tracks.take(400).map { it.id }
        core.dispatchAndWait(Command.PlayTracks(CommandPlayTracksInner((many).map { TrackRef(core.library.serverId, it) }, 250u, "Many", false)))
        val q = core.queue()
        assertEquals(250u, q.currentIndex)
        assertEquals(250u, q.historyCount)
        assertEquals(150u, q.windowStart)
        assertEquals(201, q.entries.size)
        val page = (core.query(Commands.queueRange(0, 150)) as QueryResult.Queue).data
        assertEquals(0u, page.windowStart)
        assertEquals(many.take(150), page.entries.map { it.track.id })
        val merged = QueueWindows.merge(q, page)
        assertEquals(0u, merged.windowStart)
        assertEquals(many.take(351), merged.entries.map { it.track.id })
        assertEquals(null, QueueWindows.missing(merged, 250, 100))
        assertEquals(351 to 49, QueueWindows.missing(merged, 250, 149))
        // Next: a new window, the list unchanged. The paged rows still line up and stay.
        core.dispatchAndWait(Command.Next)
        val next = core.queue()
        val kept = QueueWindows.realign(next, merged)!!
        assertEquals(0u, kept.windowStart)
        assertEquals(251u, kept.currentIndex)
        assertEquals(many.take(352), kept.entries.map { it.track.id })
        // An edit that changes the list: they don't.
        core.dispatchAndWait(Commands.playNext((listOf(many[0])).map { TrackRef(core.library.serverId, it) }))
        assertNull(QueueWindows.realign(core.queue(), merged))
    }

    @Test
    fun repeatAllWithShuffleTellsWhatItWrapsTo() = runTest {
        val core = core()
        core.dispatchAndWait(Commands.setShuffle(true))
        core.dispatchAndWait(Commands.setRepeat(RepeatMode.All))
        assertNull(core.queue().wrapNext)
        var guard = 0
        while (core.queue().let { it.groupEntries.isNotEmpty() || it.restEntries.isNotEmpty() } && guard++ < 500) core.dispatchAndWait(Command.Next)
        val peek = core.queue().wrapNext
        assertNotNull(peek)
        core.dispatchAndWait(Command.Next)
        assertEquals(peek!!.track.id, core.queue().current!!.track.id)
    }

    @Test
    fun shuffleKeepsCurrentAndUndoRestoresOrder() = runTest {
        val core = core()
        val before = core.queue()
        core.dispatchAndWait(Commands.setShuffle(true))
        val shuffled = core.queue()
        assertTrue(shuffled.shuffle)
        assertEquals(before.current!!.track.id, shuffled.current!!.track.id)
        core.dispatchAndWait(Commands.setShuffle(false))
        assertEquals(before.restEntries.map { it.track.id }, core.queue().restEntries.map { it.track.id })
    }

    @Test
    fun playTracksStartsAtTheRequestedPosition() = runTest {
        val core = core()
        val id = core.queue().restEntries.first().track.id
        core.dispatchAndWait(Command.PlayTracks(CommandPlayTracksInner((listOf(id)).map { TrackRef(core.library.serverId, it) }, 0u, "Lyric", false, 42_000u)))
        val t = core.snapshot().transport
        assertEquals(id, core.queue().current!!.track.id)
        assertEquals(42_000u, t.position.positionMs)
    }

    @Test
    fun seekAndPauseProduceStamps() = runTest {
        val core = core()
        core.dispatchAndWait(Commands.seekTo(60_000))
        var t = core.snapshot().transport
        assertEquals(60_000u, t.position.positionMs)
        assertTrue(t.position.isPlaying)
        clock += 5_000
        core.dispatchAndWait(Command.Pause)
        t = core.snapshot().transport
        assertEquals(65_000u, t.position.positionMs)
        assertFalse(t.position.isPlaying)
    }

    @Test
    fun ratingIsUndoableAndChangesLibrary() = runTest {
        val core = core()
        val track = core.library.tracks[10]
        core.dispatchAndWait(Commands.rateTrack(TrackRef("fake-server", track.id), 4))
        assertEquals(4u, core.library.track(track.id)!!.rating)
        core.dispatchAndWait(Command.Undo)
        assertEquals(track.rating, core.library.track(track.id)!!.rating)
    }

    @Test
    fun handoffPickerAndResume() = runTest {
        val core = core()
        core.dispatchAndWait(Command.OpenHandoffPicker)
        core.dispatchAndWait(Commands.handoffTo("laptop"))
        val snap = core.snapshot()
        assertFalse(snap.mediaSession.ownsTransport)
        assertTrue(snap.devices.first { it.id == "laptop" }.playing)
        core.dispatchAndWait(Command.ResumeHere)
        val after = core.snapshot()
        assertTrue(after.mediaSession.ownsTransport)
        assertNull(after.resumeOffer)
    }

    @Test
    fun filterPreviewReportsLocalOnlyFields() = runTest {
        val core = core()
        val filter = Filter("x", "x", FilterNode.All(listOf(
            FilterNode.Rule(FilterRule(FilterField.Downloaded, FilterOp.IsTrue, FilterValue.Bool(true))),
            FilterNode.Rule(FilterRule(FilterField.Genre, FilterOp.Is, FilterValue.Text("Jazz"))),
        )), SortOrder.Title, false, null)
        val p = (core.query(Queries.filterPreview(filter)) as QueryResult.Preview).data
        assertFalse(p.capability.serverExpressible)
        assertEquals(listOf(FilterField.Downloaded), p.capability.localOnlyFields)
        assertTrue(p.count > 0u)
    }

    @Test
    fun searchIsLocalFirst() = runTest {
        val core = core()
        val needle = core.library.tracks[0].title.take(4)
        val r = (core.query(Queries.search(core.library.serverId, needle, 10, includeServer = false, requestId = "r")) as QueryResult.Search).data
        assertFalse(r.fromServer)
        assertTrue(r.tracks.isNotEmpty())
    }

    @Test
    fun aSearchAskingForServerResultsGetsExactlyOneServerBatch() = runTest {
        val core = core()
        val batches = mutableListOf<SearchResults>()
        val job = launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) {
            core.events.filterIsInstance<Event.SearchResults>().collect { if (it.data.results.fromServer) batches += it.data.results }
        }
        val needle = core.library.tracks[0].title.take(4)
        suspend fun search(text: String, id: String, includeServer: Boolean = true) =
            core.query(Queries.search(core.library.serverId, text, 10, includeServer = includeServer, requestId = id))
        search(needle, "asked")
        search("", "blank")
        search(needle, "local-only", includeServer = false)
        core.dispatch(Commands.setNetworkState(NetworkState(NetworkKind.Offline, false, null)))
        search(needle, "offline")
        advanceUntilIdle()
        assertEquals(listOf("asked", "blank", "offline"), batches.map { it.requestId })
        // Not asked: empty, so the caller stops waiting.
        assertTrue(batches.drop(1).all { it.tracks.isEmpty() && it.albums.isEmpty() && it.artists.isEmpty() })
        job.cancel()
    }

    @Test
    fun pagingQueriesRespectOffsets() = runTest {
        val core = core()
        val p1 = (core.query(Queries.tracks(core.library.serverId, Page(0u, 50u), SortOrder.Title)) as QueryResult.Tracks).data
        val p2 = (core.query(Queries.tracks(core.library.serverId, Page(50u, 50u), SortOrder.Title)) as QueryResult.Tracks).data
        assertEquals(50, p1.items.size)
        assertEquals(50u, p2.offset)
        assertEquals(p1.total, p2.total)
        assertTrue(p1.items.map { it.id }.intersect(p2.items.map { it.id }.toSet()).isEmpty())
    }

    @Test
    fun actionsAreOrderedPerCustomisation() = runTest {
        val core = core()
        core.dispatchAndWait(Commands.setActionOrder("sidebar", listOf("love", "play")))
        val actions = (core.query(Queries.actions("sidebar", Commands.tracks((listOf("t1")).map { TrackRef("fake-server", it) }))) as QueryResult.Actions).data
        assertEquals("love", actions[0].id)
        assertEquals("play", actions[1].id)
    }

    @Test
    fun itemMenusFoldAsTheCoresAndTakeTheUsersOverrides() = runTest {
        val core = core()
        val song = Commands.tracks(listOf(TrackRef("fake-server", "t1")))
        suspend fun menu() = (core.query(Queries.menu(song, appItems = listOf(MenuItemIds.SHARE, MenuItemIds.INFO, MenuItemIds.GENIUS))) as QueryResult.Menu).data.items
        fun List<app.hocket.core.api.MenuItem>.shown() = filter { it.section != MenuSection.Play && it.section != MenuSection.Rate && it.section != MenuSection.Danger && !it.folded }.map { it.id }
        assertEquals(listOf("addToPlaylist", "goToAlbum", "goToArtist"), menu().shown())
        // Song first: the stars and Genius wait until the user adds them.
        assertTrue(menu().none { it.id == MenuItemIds.RATING || it.id == MenuItemIds.GENIUS })
        core.dispatchAndWait(Commands.setMenuItem(MenuItemIds.RATING, MenuTier.Shown))
        core.dispatchAndWait(Commands.setMenuItem(MenuItemIds.GENIUS, MenuTier.Shown))
        assertTrue(menu().any { it.id == MenuItemIds.RATING })
        assertTrue("genius" in menu().shown())
        val info = (core.query(Queries.menuItems()) as QueryResult.MenuItems).data
        assertEquals(MenuTier.Shown, info.first { it.id == MenuItemIds.GENIUS }.tier)
        assertTrue(info.none { it.id == ActionIds.PLAY })
        core.dispatchAndWait(Commands.resetMenuItems())
        assertTrue(menu().none { it.id == MenuItemIds.RATING })
    }

    @Test
    fun aNewerDevicesMenuOverridesAreKeptAndSkipped() {
        assertTrue(FakeMenu.shapeValid("""{"genius":"shown","love":"hidden"}"""))
        assertFalse(FakeMenu.shapeValid("[]"))
        assertFalse(FakeMenu.shapeValid("""{"genius":"folded"}"""))
        val newer = """{"nope":"shown","rating":"more","play":"hidden","genius":"shown"}"""
        assertTrue(FakeMenu.shapeValid(newer))
        assertEquals(mapOf("genius" to MenuTier.Shown), FakeMenu.parseOverrides(FakeMenu.parse(newer)))
        assertEquals(FakeMenu.parse("""{"nope":"shown","rating":"more","play":"hidden"}"""), FakeMenu.withOverride(FakeMenu.parse(newer), "genius", MenuTier.Hidden))
    }

    @Test
    fun underMoreStaysInShortMenusAndAlone() = runTest {
        val core = core()
        val songs = Commands.tracks(listOf(TrackRef("fake-server", "t1"), TrackRef("fake-server", "t2")))
        // As stored (SetMenuItem drops an entry equal to the default).
        core.dispatchAndWait(Commands.setSetting(SettingKeys.MENU_OVERRIDES, """{"addToPlaylist":"more"}"""))
        val items = (core.query(Queries.menu(songs, appItems = listOf(MenuItemIds.SHARE))) as QueryResult.Menu).data.items
            .filter { it.section != MenuSection.Play && it.section != MenuSection.Rate && it.section != MenuSection.Danger }
        assertEquals(listOf("stash", "download", "share"), items.filter { !it.folded }.map { it.id })
        assertEquals(listOf("addToPlaylist"), items.filter { it.folded }.map { it.id })
    }

    private fun <T> kotlinx.coroutines.test.TestScope.async(block: suspend () -> T): kotlinx.coroutines.Deferred<T> =
        this.async(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) { block() }

    // -- stream cache ------------------------------------------------------------------------------

    @Test
    fun primeCommandsAreRecordedInOrder() = runTest {
        val core = core()
        core.dispatchAndWait(Commands.primeAlbum("al1"))
        core.dispatchAndWait(Commands.primeTrack(TrackRef("fake-server", "t9")))
        assertEquals(listOf("album:al1", "track:t9"), core.primeRequests)
    }

    @Test
    fun theCacheBudgetIsAutomaticUntilSetAndAgainAfterAReset() = runTest {
        val core = core()
        suspend fun storage() = (core.query(Query.Storage) as QueryResult.Storage).data
        assertEquals(true, storage().cacheBudgetAuto)
        assertEquals(FakeCore.AUTO_CACHE_BUDGET, storage().cacheBudgetBytes!!, 0.0)
        assertTrue(storage().partialCacheBytes!! < storage().cacheBytes)
        core.dispatchAndWait(Commands.setSetting("storage.cacheMaxBytes", "4.0E9"))
        assertEquals(false, storage().cacheBudgetAuto)
        assertEquals(4e9, storage().cacheBudgetBytes!!, 0.0)
        core.dispatchAndWait(Commands.resetSetting("storage.cacheMaxBytes"))
        assertEquals(true, storage().cacheBudgetAuto)
        // Like the core: 2 GiB is a size of its own; null is automatic.
        core.dispatchAndWait(Commands.setSetting("storage.cacheMaxBytes", "2147483648.0"))
        assertEquals(false, storage().cacheBudgetAuto)
        core.dispatchAndWait(Commands.setSetting("storage.cacheMaxBytes", "null"))
        assertEquals(true, storage().cacheBudgetAuto)
        core.dispatchAndWait(Command.ClearStreamCache)
        assertEquals(0.0, storage().partialCacheBytes!!, 0.0)
    }

    @Test
    fun theAvailableOfflineBuiltInMatchesDownloadedAndCachedTracks() = runTest {
        val core = core()
        val filters = (core.query(Query.Filters) as QueryResult.Filters).data
        val builtin = filters.single { it.id == FakeCore.BUILTIN_AVAILABLE_OFFLINE }
        val preview = (core.query(Query.FilterPreview(QueryFilterPreviewInner(builtin))) as QueryResult.Preview).data
        val expected = core.library.tracks.count { it.offline == OfflineState.Downloaded || it.offline == OfflineState.Cached }
        assertEquals(expected, preview.count.toInt())
        assertFalse("local-only", preview.capability.serverExpressible)
    }

    @Test
    fun goingOfflineWithUnplayableTracksQueuedRaisesTheOfflineNotice() = runTest {
        val core = core()
        core.dispatchAndWait(Command.Start)
        val notice = async(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) { core.events.filterIsInstance<Event.PlayerNotice>().first { it.data.message != null } }
        core.dispatchAndWait(Commands.setNetworkState(NetworkState(NetworkKind.Offline, false, null)))
        val data = notice.await().data
        assertTrue(data.code == PlayerNoticeCode.OfflineSkipping || data.code == PlayerNoticeCode.NothingAvailableOffline)
        assertTrue(data.message == FakeCore.OFFLINE_SKIPPING || data.message == FakeCore.OFFLINE_NOTHING)
        val cleared = async(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) { core.events.filterIsInstance<Event.PlayerNotice>().first() }
        core.dispatchAndWait(Commands.setNetworkState(NetworkState(NetworkKind.Wifi, false, null)))
        assertNull(cleared.await().data.message)
        assertNull(cleared.await().data.code)
    }

    @Test
    fun networkChangesAreAnnouncedOnceAndReplayed() = runTest {
        val core = core()
        core.dispatchAndWait(Command.Start)
        val offline = NetworkState(NetworkKind.Offline, false, null)
        val first = async(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) { core.events.filterIsInstance<Event.NetworkChanged>().first() }
        core.dispatchAndWait(Commands.setNetworkState(offline))
        assertEquals(offline, first.await().data.network)
        // A snapshot request replays the current network.
        val replay = async(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) { core.events.filterIsInstance<Event.NetworkChanged>().first() }
        core.dispatchAndWait(Command.RequestSnapshot)
        assertEquals(offline, replay.await().data.network)
    }

    @Test
    fun offlineModeReportsOfflineWhateverThePlatformSays() = runTest {
        val core = core()
        core.dispatchAndWait(Command.Start)
        val wifi = NetworkState(NetworkKind.Wifi, false, "ssid:1")
        core.dispatchAndWait(Commands.setNetworkState(wifi))
        val offline = async(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) { core.events.filterIsInstance<Event.NetworkChanged>().first() }
        core.dispatchAndWait(Commands.setSetting(app.hocket.core.SettingKeys.NETWORK_OFFLINE_MODE, "true"))
        assertEquals(NetworkKind.Offline, offline.await().data.network?.kind)
        // Platform changes meanwhile are kept, not reported.
        core.dispatchAndWait(Commands.setNetworkState(NetworkState(NetworkKind.Cellular, true, null)))
        val back = async(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) { core.events.filterIsInstance<Event.NetworkChanged>().first() }
        core.dispatchAndWait(Commands.setSetting(app.hocket.core.SettingKeys.NETWORK_OFFLINE_MODE, "false"))
        assertEquals(NetworkState(NetworkKind.Cellular, true, null), back.await().data.network)
    }

    @Test
    fun turningOfflineModeOffWithNoPlatformReportIsUnknown() = runTest {
        val core = core()
        core.dispatchAndWait(Command.Start)
        core.dispatchAndWait(Commands.setSetting(SettingKeys.NETWORK_OFFLINE_MODE, "true"))
        assertEquals(NetworkKind.Offline, core.snapshot().network?.kind)
        val back = async(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) { core.events.filterIsInstance<Event.NetworkChanged>().first() }
        core.dispatchAndWait(Commands.setSetting(SettingKeys.NETWORK_OFFLINE_MODE, "false"))
        // Like the core: no report from the platform yet is "unknown" (treated as online), not the last state.
        assertNull(back.await().data.network)
    }

    @Test
    fun downloadsAndSyncsWaitForTheNetworkAndResumeByThemselves() = runTest {
        val core = core()
        core.dispatchAndWait(Command.Start)
        suspend fun download() = core.snapshot().jobs.first { it.kind == JobKind.Download }
        // Offline (here through offline mode): a new download and a new sync are held, queued.
        core.dispatchAndWait(Commands.setSetting(SettingKeys.NETWORK_OFFLINE_MODE, "true"))
        core.dispatchAndWait(Commands.pin(Commands.trackPin(core.library.tracks[0].id)))
        assertEquals(JobState.Queued to JobWait.Offline, download().let { it.state to it.waiting })
        core.dispatchAndWait(Commands.syncLibrary(false))
        val sync = core.snapshot().jobs.first { it.kind == JobKind.LibrarySync && it.state != JobState.Done }
        assertEquals(JobState.Queued to JobWait.Offline, sync.state to sync.waiting)
        // Resuming by hand doesn't get past the hold.
        core.dispatchAndWait(Commands.resumeJob(download().id))
        assertEquals(JobWait.Offline, download().waiting)

        // Back on mobile data with Wi-Fi only downloads (the default): the download waits for Wi-Fi,
        // the sync goes.
        core.dispatchAndWait(Commands.setNetworkState(NetworkState(NetworkKind.Cellular, true, null)))
        core.dispatchAndWait(Commands.setSetting(SettingKeys.NETWORK_OFFLINE_MODE, "false"))
        assertEquals(JobState.Queued to JobWait.Metered, download().let { it.state to it.waiting })
        assertEquals(JobState.Running to null, core.snapshot().jobs.first { it.id == sync.id }.let { it.state to it.waiting })

        // Wi-Fi only off: the download is released.
        core.dispatchAndWait(Commands.setSetting(SettingKeys.DOWNLOADS_WIFI_ONLY, "false"))
        assertEquals(JobState.Running to null, download().let { it.state to it.waiting })
        // And held again when the network goes.
        core.dispatchAndWait(Commands.setNetworkState(NetworkState(NetworkKind.Offline, false, null)))
        assertEquals(JobState.Queued to JobWait.Offline, download().let { it.state to it.waiting })
    }

    /** Artists honour the core's sort and plain direction; the default (no sort) is by name. */
    @Test
    fun artistsSortByTheQuerysOrderAndDirection() = runTest {
        val core = core()
        core.dispatchAndWait(Command.Start)
        val server = core.snapshot().account!!.id
        suspend fun artists(sort: SortOrder? = null, descending: Boolean? = null): List<Artist> =
            (core.query(Query.Artists(QueryArtistsInner(server, Page(0u, 500u), sort, descending))) as QueryResult.Artists).data.items
        val byName = artists()
        assertEquals(byName.map { it.name.lowercase() }.sorted(), byName.map { it.name.lowercase() })
        assertEquals(byName.reversed().map { it.name }, artists(SortOrder.Default, true).map { it.name })
        val most = artists(SortOrder.AlbumCount, true).map { it.albumCount }
        assertEquals(most.sortedDescending(), most)
        val fewest = artists(SortOrder.SongCount, false).map { it.songCount }
        assertEquals(fewest.sorted(), fewest)
        // Plays as the core sums them: over the albums an artist is the album artist of.
        val plays = artists(SortOrder.PlayCount, true).map { a -> core.library.artistAlbums(a.id).sumOf { it.playCount.toLong() } }
        assertEquals(plays.sortedDescending(), plays)
        // Through the client's query helper too.
        val helper = (core.query(Queries.artists(server, Page(0u, 500u), SortOrder.AlbumCount, true)) as QueryResult.Artists).data.items
        assertEquals(artists(SortOrder.AlbumCount, true), helper)
    }

    /** As the core: album and artist queries leave out `exclude`, and a list's pins lead its rows. */
    @Test
    fun pinnedAlbumsAndArtistsLeadAndTheQueryLeavesThemOut() = runTest {
        val core = core()
        core.dispatchAndWait(Command.Start)
        val server = core.snapshot().account!!.id
        val all = (core.query(Queries.albums(server, Page(0u, 1000u), SortOrder.Title)) as QueryResult.Albums).data
        val pins = listOf(all.items[4].id, all.items[1].id)
        val rest = (core.query(Queries.albums(server, Page(0u, 1000u), SortOrder.Title, exclude = pins)) as QueryResult.Albums).data
        assertEquals(all.total - 2u, rest.total)
        assertTrue(rest.items.none { it.id in pins })
        val rows = core.query(Query.ResolveTarget(QueryResolveTargetInner(Commands.rows(Commands.albumsList(SortOrder.Title, false, pins, server))))) as QueryResult.Target
        assertEquals(ActionTarget.Albums(ActionTargetAlbumsInner(pins + rest.items.map { it.id })), rows.data)
        val artists = (core.query(Queries.artists(server, Page(0u, 1000u))) as QueryResult.Artists).data.items
        val pin = artists[2].id
        val others = (core.query(Queries.artists(server, Page(0u, 1000u), exclude = listOf(pin))) as QueryResult.Artists).data.items
        assertTrue(others.none { it.id == pin })
        assertEquals(artists.size - 1, others.size)
    }

    @Test
    fun coordinatorAddressesAreCheckedAsTheCoreChecksThem() {
        val ok = { url: String, insecure: Boolean -> FakeCore.coordinatorUrlProblem(url, insecure) == null }
        assertTrue(ok("wss://c.example/ws", false))
        assertTrue("loopback is always fine", ok("ws://127.0.0.1:7600/ws", false))
        assertTrue(ok("ws://localhost:7600/ws", false))
        assertTrue(ok("ws://[::1]:7600/ws", false))
        for (lan in listOf("ws://192.168.1.5:7600/ws", "ws://10.0.0.2/ws", "ws://172.20.0.1/ws", "ws://100.70.1.2/ws", "ws://nas.local/ws", "ws://[fd00::1]/ws")) {
            assertFalse("$lan needs the setting", ok(lan, false))
            assertTrue("$lan with the setting", ok(lan, true))
        }
        for (bad in listOf("ws://music.example.com/ws", "ws://8.8.8.8/ws", "ws://172.32.0.1/ws", "https://c.example/ws", "wss://user:pw@c.example/ws", "not a url")) {
            assertFalse("$bad is refused even with the setting", ok(bad, true))
        }
    }

    @Test
    fun aJoinLinkTheCoreWouldRefuseLeavesTheCoordinatorAlone() = runTest {
        val core = FakeCore(startWithServer = true, startPlaying = false, timers = false, dispatcher = Dispatchers.Unconfined)
        val toasts = mutableListOf<String>()
        val job = launch(Dispatchers.Unconfined) { core.events.filterIsInstance<Event.Toast>().collect { toasts += it.data.toast.message } }
        val key = "ab".repeat(32)
        core.dispatch(Command.SetCoordinatorJoin(CommandSetCoordinatorJoinInner("ws://music.example.com/ws", key)))
        core.dispatch(Command.SetCoordinatorJoin(CommandSetCoordinatorJoinInner("ws://192.168.1.5:7600/ws", key)))
        core.dispatch(Command.SetCoordinatorJoin(CommandSetCoordinatorJoinInner("wss://c.example/ws", "not-a-key")))
        assertEquals(3, toasts.size)
        val state = (core.query(Query.Snapshot) as QueryResult.SnapshotResult).data.connection
        assertNull(state.coordinatorUrl)
        // With connect.allowInsecureCoordinator on, a private ws:// coordinator is taken.
        core.dispatch(Commands.setSetting(SettingKeys.CONNECT_ALLOW_INSECURE_COORDINATOR, "true"))
        core.dispatch(Command.SetCoordinatorJoin(CommandSetCoordinatorJoinInner("ws://192.168.1.5:7600/ws", key)))
        val after = (core.query(Query.Snapshot) as QueryResult.SnapshotResult).data.connection
        assertEquals("ws://192.168.1.5:7600/ws", after.coordinatorUrl)
        assertEquals(true, after.joinKey)
        job.cancel()
    }

    @Test
    fun aGoogleSignInWithoutAYouTubeSessionFailsAsTheCoreSaysSo() = runTest {
        assertTrue(FakeCore.hasYoutubeSession("SID=x; SAPISID=abc"))
        assertTrue(FakeCore.hasYoutubeSession("__Secure-3PAPISID=abc"))
        assertFalse(FakeCore.hasYoutubeSession("PREF=f6=8; SAPISID="))
        val core = FakeCore(startWithServer = false, startPlaying = false, timers = false, dispatcher = Dispatchers.Unconfined)
        val failed = mutableListOf<String>()
        val job = launch(Dispatchers.Unconfined) { core.events.filterIsInstance<Event.YtmSignInFailed>().collect { failed += it.data.message } }
        core.dispatch(Commands.addYoutubeMusic("PREF=f6=8"))
        assertEquals(1, failed.size)
        assertNull((core.query(Query.Account) as QueryResult.Account).data)
        job.cancel()
    }
}
