package app.hocket.playback

import android.app.Application
import android.os.Bundle
import android.provider.MediaStore
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.Commands
import app.hocket.core.CoreHandle
import app.hocket.core.Queries
import app.hocket.core.QuickPlay
import app.hocket.core.SettingKeys
import app.hocket.core.api.Command
import app.hocket.core.api.ContextKind
import app.hocket.core.api.FilterField
import app.hocket.core.api.FilterNode
import app.hocket.core.api.OfflineState
import app.hocket.core.api.MediaSessionAction
import app.hocket.core.api.Query
import app.hocket.core.api.QueryResult
import app.hocket.core.fake.FakeCore
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config

/**
 * The browse tree, search and play/enqueue resolution over the fake core's library: what Android
 * Auto or any MediaBrowser sees, and the commands a tap there sends.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [34], application = Application::class)
class LibraryBrowserTest {
    private val app: Application get() = ApplicationProvider.getApplicationContext()
    private val fake = FakeCore(timers = false)
    private val sent = mutableListOf<Command>()
    private val core = object : CoreHandle by fake {
        override fun dispatch(command: Command) { sent += command }
        override suspend fun query(query: Query): QueryResult {
            val result = fake.query(query)
            return if (signedOut && result is QueryResult.SnapshotResult) QueryResult.SnapshotResult(result.data.copy(account = null)) else result
        }
    }
    private var signedOut = false
    private val server = fake.library.serverId
    private var serverId: String? = server
    private val browser = LibraryBrowser(app, { core }, { serverId }, CoroutineScope(SupervisorJob() + Dispatchers.Unconfined))

    @Test
    fun rootListsTheFourSections() = runBlocking {
        val sections = browser.children(MediaId.ROOT, 0, 100)!!
        assertEquals(listOf("albums", "artists", "playlists", "genres"), sections.map { it.mediaId })
        assertTrue(sections.all { it.mediaMetadata.isBrowsable == true && it.mediaMetadata.isPlayable == false })
        assertEquals("Albums", sections[0].mediaMetadata.title.toString())
    }

    @Test
    fun rootTabsCarryIcons() = runBlocking {
        val sections = browser.children(MediaId.ROOT, 0, 100)!!
        for (s in sections) {
            val uri = s.mediaMetadata.artworkUri
            assertEquals(s.mediaId, "android.resource", uri?.scheme)
            assertEquals("browse_${s.mediaId}", uri?.lastPathSegment)
        }
        assertEquals("browse_recent", browser.recentRoot().mediaMetadata.artworkUri?.lastPathSegment)
        assertEquals("browse_suggested", browser.suggestedRoot().mediaMetadata.artworkUri?.lastPathSegment)
    }

    @Test
    fun offlineTheRootLeadsWithWhatPlaysOffline() = runBlocking {
        browser.offline = true
        val sections = browser.children(MediaId.ROOT, 0, 100)!!
        assertEquals(listOf("offline", "albums", "artists", "playlists"), sections.map { it.mediaId })
        val available = fake.library.tracks.filter { it.offline == OfflineState.Downloaded || it.offline == OfflineState.Cached }
        val tracks = browser.children("offline", 0, 1000)!!
        assertEquals(available.size, tracks.size)
        assertTrue(tracks.isNotEmpty())
        assertEquals(available.map { it.id }.toSet(), tracks.map { browser.trackIdFor(it.mediaId) }.toSet())
        // A track there plays everything available offline, from that track.
        assertTrue(browser.playNow(listOf(tracks[2].mediaId), 0))
        val play = sent.last() as Command.PlayContext
        assertEquals(2u, play.data.args.startIndex)
        val kind = play.data.args.context.kind as ContextKind.Filter
        assertEquals(FilterField.AvailableOffline, ((kind.data.filter.root as FilterNode.All).data.first() as FilterNode.Rule).data.field)
        assertEquals(tracks[2].mediaMetadata.title, browser.item(tracks[2].mediaId)?.mediaMetadata?.title)
        browser.offline = false
        assertEquals(listOf("albums", "artists", "playlists", "genres"), browser.children(MediaId.ROOT, 0, 100)!!.map { it.mediaId })
    }

    @Test
    fun sectionsPageThroughTheLibrary() = runBlocking {
        val first = browser.children("albums", 0, 5)!!
        val second = browser.children("albums", 1, 5)!!
        assertEquals(5, first.size)
        assertTrue("pages do not overlap", first.map { it.mediaId }.intersect(second.map { it.mediaId }.toSet()).isEmpty())
        val album = fake.library.albums.first()
        val item = first.first { it.mediaId == MediaId.Album(server, album.id).format() }
        assertEquals(album.name, item.mediaMetadata.title.toString())
        assertTrue(item.mediaMetadata.isBrowsable == true && item.mediaMetadata.isPlayable == true)
        assertEquals("content", item.mediaMetadata.artworkUri?.scheme)
        assertEquals(fake.library.genres.size, browser.children("genres", 0, 1000)!!.size)
        assertEquals(fake.library.playlists.size, browser.children("playlists", 0, 1000)!!.size)
        assertTrue(browser.children("artists", 0, 10)!!.isNotEmpty())
    }

    @Test
    fun noServerMeansEmptySectionsAndUnknownIdsAreErrors() = runBlocking {
        serverId = null
        signedOut = true
        assertEquals(emptyList<Any>(), browser.children("albums", 0, 10))
        assertNull(browser.children("nonsense", 0, 10))
        assertNull(browser.item("album/x"))
    }

    @Test
    fun anAlbumsChildrenAreItsTracksInOrder() = runBlocking {
        val album = fake.library.albums.first()
        val tracks = browser.children(MediaId.Album(server, album.id).format(), 0, 100)!!
        assertEquals(fake.library.albumTracks(album.id).map { it.title }, tracks.map { it.mediaMetadata.title.toString() })
        assertEquals(MediaId.AlbumTrack(server, album.id, 1).format(), tracks[1].mediaId)
        assertTrue(tracks.all { it.mediaMetadata.isPlayable == true && it.mediaMetadata.isBrowsable == false })
        assertEquals(tracks[1].mediaMetadata.title, browser.item(tracks[1].mediaId)?.mediaMetadata?.title)
    }

    @Test
    fun aTrackInsideAnAlbumPlaysTheAlbumFromThere() = runBlocking {
        val album = fake.library.albums.first()
        assertTrue(browser.playNow(listOf(MediaId.AlbumTrack(server, album.id, 2).format()), 0))
        val play = sent.single() as Command.PlayContext
        assertEquals(2u, play.data.args.startIndex)
        assertEquals(album.name, play.data.args.context.label)
        assertEquals(album.id, (play.data.args.context.kind as ContextKind.Album).data.id)
    }

    @Test
    fun playlistsGenresAndQueueEntriesPlay() = runBlocking {
        val playlist = fake.library.playlists.first()
        assertTrue(browser.playNow(listOf(MediaId.Playlist(server, playlist.id).format()), 0))
        assertTrue((sent.last() as Command.PlayContext).data.args.context.kind is ContextKind.Playlist)
        assertTrue(browser.playNow(listOf(MediaId.Genre(server, "Rock").format()), 0))
        assertEquals("Rock", ((sent.last() as Command.PlayContext).data.args.context.kind as ContextKind.Genre).data.name)
        assertTrue(browser.playNow(listOf(MediaId.QueueItem("k1").format()), 0))
        assertEquals("k1", (sent.last() as Command.JumpToQueueItem).data.key)
        assertFalse("a section is not playable", browser.playNow(listOf("albums"), 0))
    }

    @Test
    fun playlistFoldersBrowseAsFolders() = runBlocking {
        val base = fake.library.playlists.first()
        fake.library.playlists += base.copy(id = "f1", name = "Rock/90s/Grunge")
        fake.library.playlists += base.copy(id = "f2", name = "Rock/Classics")
        fake.library.playlists += base.copy(id = "f3", name = "AC\\/DC essentials")
        // Off: one flat list under the raw names.
        assertTrue(browser.children("playlists", 0, 100)!!.any { it.mediaMetadata.title.toString() == "Rock/Classics" })
        fake.dispatch(Commands.setSetting(SettingKeys.LIBRARY_PLAYLIST_FOLDERS, "true"))
        kotlinx.coroutines.withTimeout(5_000) {
            while ((fake.query(Queries.setting(SettingKeys.LIBRARY_PLAYLIST_FOLDERS)) as? QueryResult.SettingDetail)?.data?.value != "true") kotlinx.coroutines.delay(10)
        }
        val root = browser.children("playlists", 0, 100)!!
        val rock = root.first()
        assertEquals("Rock", rock.mediaMetadata.title.toString())
        assertEquals(MediaId.PlaylistFolder(server, listOf("Rock")).format(), rock.mediaId)
        assertTrue(rock.mediaMetadata.isBrowsable == true && rock.mediaMetadata.isPlayable == false)
        assertTrue(root.any { it.mediaMetadata.title.toString() == "AC/DC essentials" })
        assertTrue(root.none { it.mediaMetadata.title.toString().contains("Classics") })
        assertEquals(listOf("90s", "Classics"), browser.children(rock.mediaId, 0, 100)!!.map { it.mediaMetadata.title.toString() })
        assertEquals("Rock", browser.item(rock.mediaId)!!.mediaMetadata.title.toString())
        assertEquals(listOf("Grunge"), browser.children(MediaId.PlaylistFolder(server, listOf("Rock", "90s")).format(), 0, 100)!!.map { it.mediaMetadata.title.toString() })
        // Played, the queue says where from under the shown name.
        assertTrue(browser.playNow(listOf(MediaId.Playlist(server, "f2").format()), 0))
        assertEquals("Classics", (sent.last() as Command.PlayContext).data.args.context.label)
    }

    @Test
    fun aListOfLoneTracksPlaysAsOneList() = runBlocking {
        val ids = fake.library.tracks.take(3).map { MediaId.Track(server, it.id).format() }
        assertTrue(browser.playNow(ids, 1))
        val play = sent.single() as Command.PlayTracks
        assertEquals(fake.library.tracks.take(3).map { it.id }, play.data.tracks.map { it.id })
        assertEquals(1u, play.data.start_index)
    }

    @Test
    fun enqueueingAnAlbumAddsItsTracks() = runBlocking {
        val album = fake.library.albums.first()
        assertTrue(browser.enqueueNow(listOf(MediaId.Album(server, album.id).format()), next = true))
        assertEquals(fake.library.albumTracks(album.id).map { it.id }, (sent.single() as Command.PlayNext).data.tracks.map { it.id })
        val t = fake.library.tracks.first()
        assertTrue(browser.enqueueNow(listOf(MediaId.Track(server, t.id).format()), next = false))
        assertEquals(listOf(t.id), (sent.last() as Command.PlayLater).data.tracks.map { it.id })
        assertFalse("artists are too broad to enqueue", browser.enqueueNow(listOf(MediaId.Artist(server, "ar0").format()), next = false))
    }

    @Test
    fun searchReturnsPlayableLocalResults() = runBlocking {
        val track = fake.library.tracks.first()
        val results = browser.search(track.title)
        assertTrue(results.any { it.mediaId == MediaId.Track(server, track.id).format() })
        assertTrue(browser.search("  ").isEmpty())
    }

    @Test
    fun voiceRequestsResolveToOneItem() = runBlocking {
        assertEquals(LibraryBrowser.RESUME, browser.resolveSearch("", null)?.mediaId)
        assertTrue(browser.playNow(listOf(LibraryBrowser.RESUME), 0))
        assertEquals(MediaSessionAction.Play, (sent.last() as Command.MediaSessionCommand).data.action)

        val album = fake.library.albums.first()
        val focusAlbum = Bundle().apply { putString(MediaStore.EXTRA_MEDIA_FOCUS, MediaStore.Audio.Albums.ENTRY_CONTENT_TYPE) }
        assertEquals(MediaId.Album(server, album.id).format(), browser.resolveSearch(album.name, focusAlbum)?.mediaId)

        val genre = fake.library.genres.first()
        val focusGenre = Bundle().apply { putString(MediaStore.EXTRA_MEDIA_FOCUS, MediaStore.Audio.Genres.ENTRY_CONTENT_TYPE); putString(MediaStore.EXTRA_MEDIA_GENRE, genre.name.uppercase()) }
        assertEquals(MediaId.Genre(server, genre.name).format(), browser.resolveSearch(genre.name, focusGenre)?.mediaId)

        assertNotNull(browser.resolveSearch(fake.library.tracks.first().title, null))
        assertNull(browser.resolveSearch("zzzz-no-such-thing", null))
    }

    @Test
    fun artworkIsOnlyForThisAppAndConnectedControllers() {
        ArtworkProvider.revokeAll()
        assertTrue(ArtworkProvider.isAllowed(app.packageName, app.packageName))
        assertFalse(ArtworkProvider.isAllowed("com.example.snoop", app.packageName))
        assertFalse(ArtworkProvider.isAllowed(null, app.packageName))
        ArtworkProvider.allow("com.google.android.projection.gearhead")
        assertTrue(ArtworkProvider.isAllowed("com.google.android.projection.gearhead", app.packageName))
        assertEquals("content://${app.packageName}.artwork/320/al%2F1", ArtworkProvider.uri(app, "al/1").toString())
    }

    @Test
    fun theNowPlayingCoverIsAContentUriForTheCoreFile() {
        val uri = ArtworkProvider.fileUri(app, "file:///data/cache/art/640/abc.jpg")
        assertEquals("content", uri.scheme)
        assertEquals("${app.packageName}.artwork", uri.authority)
        assertEquals("file", uri.pathSegments[0])
        // Stable per file, so Media3 sees the same URI and loads nothing again.
        assertEquals(uri, ArtworkProvider.fileUri(app, "/data/cache/art/640/abc.jpg"))
        assertEquals("/data/cache/art/640/abc.jpg", ArtworkProvider.fileFor(uri.lastPathSegment!!))
        assertNull(ArtworkProvider.fileFor("unknown"))
    }

    @Test
    fun theRecentRootIsTheSessionToResume() = runBlocking {
        val album = fake.library.albums.first()
        fake.dispatch(Commands.playContext(Commands.albumContext(server, album.id, album.name)))
        val items = browser.children(MediaId.RECENT, 0, 10)!!
        assertEquals(listOf(LibraryBrowser.RESUME), items.map { it.mediaId })
        assertEquals(fake.library.albumTracks(album.id).first().title, items[0].mediaMetadata.title.toString())
        assertTrue(items[0].mediaMetadata.isPlayable == true)
        assertEquals(MediaId.RECENT, browser.recentRoot().mediaId)
        // Playing it resumes the session rather than starting anything new.
        assertTrue(browser.playNow(listOf(LibraryBrowser.RESUME), 0))
        assertEquals(Commands.mediaSessionCommand(MediaSessionAction.Play), sent.single())
    }

    @Test
    fun aRequestBeforeTheCoresFirstStateAsksTheCoreForTheAccount() = runBlocking {
        serverId = null
        assertTrue(browser.children("albums", 0, 10)!!.isNotEmpty())
        assertTrue(browser.children(MediaId.SUGGESTED, 0, 10)!!.isNotEmpty())
    }

    @Test
    fun nothingLoadedMeansNothingToResume() = runBlocking {
        val empty = object : CoreHandle by fake {
            override suspend fun query(query: Query): QueryResult {
                val result = fake.query(query)
                return if (result is QueryResult.SnapshotResult) QueryResult.SnapshotResult(result.data.copy(mediaSession = result.data.mediaSession.copy(metadata = null))) else result
            }
        }
        val browser = LibraryBrowser(app, { empty }, { server }, CoroutineScope(SupervisorJob() + Dispatchers.Unconfined))
        assertNull(browser.resumeItem())
        assertEquals(emptyList<Any>(), browser.children(MediaId.RECENT, 0, 10))
    }

    @Test
    fun theSuggestedRootOffersShuffleLovedThenRecentlyPlayedAlbums() = runBlocking {
        val items = browser.children(MediaId.SUGGESTED, 0, 100)!!
        assertEquals(MediaId.Shuffle(server, ShuffleKind.Loved).format(), items.first().mediaId)
        val albums = items.drop(1).map { MediaId.parse(it.mediaId) }
        assertTrue(albums.isNotEmpty() && albums.size <= LibraryBrowser.SUGGESTED_ALBUMS)
        assertTrue(albums.all { it is MediaId.Album })
        assertEquals("no album twice", albums.size, albums.toSet().size)
        assertTrue(items.all { it.mediaMetadata.isPlayable == true })
        serverId = null
        signedOut = true
        assertEquals(emptyList<Any>(), browser.children(MediaId.SUGGESTED, 0, 100))
    }

    @Test
    fun aQuickPlayShufflesItsFilter() = runBlocking {
        val id = MediaId.Shuffle(server, ShuffleKind.Loved).format()
        assertEquals("Shuffle loved songs", browser.item(id)!!.mediaMetadata.title.toString())
        assertTrue(browser.playNow(listOf(id), 0))
        val play = sent.single() as Command.PlayContext
        assertTrue(play.data.args.shuffle)
        val kind = play.data.args.context.kind as ContextKind.Filter
        assertEquals(QuickPlay.LOVED_FILTER_ID, kind.data.filter.id)
        assertEquals(server, play.data.args.context.source)
    }

    @Test
    fun ratingsResolveLibraryIdsToTracks() = runBlocking {
        val album = fake.library.albums.first()
        val tracks = fake.library.albumTracks(album.id)
        assertEquals(tracks[1].id, browser.trackIdFor(MediaId.AlbumTrack(server, album.id, 1).format()))
        assertEquals("t9", browser.trackIdFor(MediaId.Track(server, "t9").format()))
        assertNull(browser.trackIdFor(MediaId.Album(server, album.id).format()))
        assertNull(browser.trackIdFor("nonsense"))
    }
}
