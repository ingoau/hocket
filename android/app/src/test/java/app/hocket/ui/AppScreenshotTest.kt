package app.hocket.ui

import app.hocket.core.api.TrackRef

import android.graphics.Bitmap
import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTouchInput
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.Commands
import app.hocket.core.SettingKeys
import app.hocket.ui.nav.AppRoot
import app.hocket.ui.nav.LocalFakeCoreBanner
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File

/**
 * Renders the main app screens (home, library, album, the mini player, the full player in each
 * mode, its sheets and gestures) to PNGs on the fake core, for visual review. Not an assertion
 * test: it only runs when an output directory is given, e.g.
 *
 *     HOCKET_SCREENSHOT_DIR=/tmp/shots ./gradlew :app:testDebugUnitTest --tests '*AppScreenshotTest*' --rerun
 *
 * (`HOCKET_SCREENSHOT_ONLY=11-queue,12-lyrics` writes only the shots whose names contain one of those.)
 *
 * The debug build's "Core not built" banner (Robolectric can only run the fake core) is switched off
 * here ([LocalFakeCoreBanner]), so the captures show the screens as a user sees them.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class AppScreenshotTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private val outDir: File? = (System.getProperty("hocket.screenshotDir") ?: System.getenv("HOCKET_SCREENSHOT_DIR"))
        ?.takeIf { it.isNotBlank() }?.let(::File)

    @Test
    @Config(qualifiers = "+night")
    fun dark() = captureAll("dark")

    @Test
    @Config(qualifiers = "+notnight")
    fun light() = captureAll("light")

    /** Taller phones than the reference: the controls stay packed at the bottom, the artwork centred above. */
    @Test
    @Config(qualifiers = "w411dp-h960dp-night-xxhdpi")
    fun tall() = captureTall("w411dp-h960dp")

    @Test
    @Config(qualifiers = "w440dp-h1000dp-night-xxhdpi")
    fun veryTall() = captureTall("w440dp-h1000dp")

    private fun captureTall(size: String) {
        val dir = outDir
        assumeTrue("set HOCKET_SCREENSHOT_DIR (or -Dhocket.screenshotDir) to write screenshots", dir != null)
        dir!!.mkdirs()
        val core = TestCore(startPlaying = true)
        compose.setThemedContent(core) { CompositionLocalProvider(LocalFakeCoreBanner provides false) { AppRoot(core.client) } }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        awaitTag("miniPlayer")
        compose.onNodeWithTag("miniPlayer.info").performSemanticsAction(SemanticsActions.OnClick)
        awaitTag("player.playPause")
        settle()
        shot(dir, "android-dark-16-player-artwork-$size")
        click("player.mode.queue")
        settle()
        shot(dir, "android-dark-17-queue-$size")
    }

    /** A song by two artists: its artist line, and the song's details linking both. */
    @Test
    @Config(qualifiers = "+night")
    fun duetDark() = captureDuet("dark")

    @Test
    @Config(qualifiers = "+notnight")
    fun duetLight() = captureDuet("light")

    /** Hold-or-swipe-up quick menus on Play/Pause (shuffle & repeat) and the queue switcher (3 recent queues). */
    @Test
    @Config(qualifiers = "+night")
    fun quickMenusDark() = captureQuickMenus("dark")

    @Test
    @Config(qualifiers = "+notnight")
    fun quickMenusLight() = captureQuickMenus("light")

    private fun captureQuickMenus(theme: String) {
        val dir = outDir
        assumeTrue("set HOCKET_SCREENSHOT_DIR (or -Dhocket.screenshotDir) to write screenshots", dir != null)
        dir!!.mkdirs()
        val core = TestCore(startPlaying = true)
        compose.setThemedContent(core) { CompositionLocalProvider(LocalFakeCoreBanner provides false) { AppRoot(core.client) } }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        val albums = core.fake.library.albums
        core.fake.saveAlbumQueue(albums[0].id, 0, 12_000u, at = 10_000.0)
        core.fake.saveAlbumQueue(albums[1].id, 0, 15_000u, at = 20_000.0)
        core.client.dispatch(Commands.setShuffle(true))
        awaitTag("miniPlayer")
        compose.onNodeWithTag("miniPlayer.info").performSemanticsAction(SemanticsActions.OnClick)
        awaitTag("player.playPause")
        settle()

        // 1. Play/Pause menu open (settled via hold / TalkBack) showing Shuffle active & Repeat off.
        compose.onNodeWithTag("player.playPause").performSemanticsAction(SemanticsActions.OnLongClick)
        awaitTag("player.playPause.menu")
        settle()
        shot(dir, "android-$theme-quick-menu-play-pause")
        click("player.playPause.menu.repeat")
        settle()
        compose.onNodeWithTag("player.playPause.menu").performSemanticsAction(SemanticsActions.Dismiss)
        settle()

        // 2. Play/Pause menu mid-swipe-up with the gliding hover pill on Shuffle.
        val playBounds = compose.onNodeWithTag("player.playPause").fetchSemanticsNode().boundsInRoot
        compose.onNodeWithTag("player.playPause").performTouchInput {
            down(center)
            moveBy(Offset(0f, -32f * compose.activity.resources.displayMetrics.density), delayMillis = 32)
        }
        awaitTag("player.playPause.menu.shuffle")
        settle()
        val shuffleBounds = compose.onNodeWithTag("player.playPause.menu.shuffle").fetchSemanticsNode().boundsInRoot
        compose.onNodeWithTag("player.playPause").performTouchInput {
            moveTo(Offset(shuffleBounds.center.x - playBounds.left, shuffleBounds.center.y - playBounds.top), delayMillis = 32)
        }
        settle()
        shot(dir, "android-$theme-quick-menu-play-pause-hover")
        compose.onNodeWithTag("player.playPause").performTouchInput {
            moveTo(center, delayMillis = 32)
            up()
        }
        settle()

        // 3. Queue switcher recent-queues menu open (top 3 recent queues).
        compose.onNodeWithTag("player.mode.queue").performSemanticsAction(SemanticsActions.OnLongClick)
        awaitTag("player.queue.menu")
        settle()
        shot(dir, "android-$theme-quick-menu-queues")
        compose.onNodeWithTag("player.queue.menu").performSemanticsAction(SemanticsActions.Dismiss)
        settle()

        // 4. Queue switcher menu mid-swipe-up with the gliding hover pill on the 2nd queue.
        val secondQueue = app.hocket.ui.queue.recentOtherQueues(core.client.savedQueues.value, core.client.queue.value.savedQueueId, limit = 3)[1]
        val queueBounds = compose.onNodeWithTag("player.mode.queue").fetchSemanticsNode().boundsInRoot
        compose.onNodeWithTag("player.mode.queue").performTouchInput {
            down(center)
            moveBy(Offset(0f, -32f * compose.activity.resources.displayMetrics.density), delayMillis = 32)
        }
        awaitTag("player.queue.menu.${secondQueue.id}")
        settle()
        val itemBounds = compose.onNodeWithTag("player.queue.menu.${secondQueue.id}").fetchSemanticsNode().boundsInRoot
        compose.onNodeWithTag("player.mode.queue").performTouchInput {
            moveTo(Offset(itemBounds.center.x - queueBounds.left, itemBounds.center.y - queueBounds.top), delayMillis = 32)
        }
        settle()
        shot(dir, "android-$theme-quick-menu-queues-hover")
        compose.onNodeWithTag("player.mode.queue").performTouchInput {
            moveTo(center, delayMillis = 32)
            up()
        }
        settle()

        fun swipeAndCapture(anchorTag: String, menuTag: String, hoverTag: String?, shotName: String) {
            val anchorBounds = compose.onNodeWithTag(anchorTag).fetchSemanticsNode().boundsInRoot
            val d = compose.activity.resources.displayMetrics.density
            compose.onNodeWithTag(anchorTag).performTouchInput {
                down(center)
                moveBy(Offset(0f, -32f * d), delayMillis = 32)
            }
            awaitTag(hoverTag ?: menuTag)
            settle()
            if (hoverTag != null) {
                val targetBounds = compose.onNodeWithTag(hoverTag).fetchSemanticsNode().boundsInRoot
                compose.onNodeWithTag(anchorTag).performTouchInput {
                    moveTo(Offset(targetBounds.center.x - anchorBounds.left, targetBounds.center.y - anchorBounds.top), delayMillis = 32)
                }
                settle()
            }
            shot(dir, shotName)
            compose.onNodeWithTag(anchorTag).performTouchInput {
                moveTo(center, delayMillis = 32)
                up()
            }
            settle()
        }

        // 5. Device output switcher quick menu (swipe-up only).
        swipeAndCapture("player.connect", "player.connect.menu", "player.connect.menu.device.laptop", "android-$theme-quick-menu-devices")

        // 6. Player More (...) always-shown song actions quick menu (swipe-up only).
        swipeAndCapture("player.more", "player.more.menu", "player.more.menu.love", "android-$theme-quick-menu-more")

        // 7. Player Add to playlist toggle quick menu (leading artwork + trailing check/add icon).
        val firstPlaylistId = kotlinx.coroutines.runBlocking {
            val all = (core.client.query(app.hocket.core.Queries.playlists("")) as app.hocket.core.api.QueryResult.Playlists).data
            all.first { !it.isSmart && it.isMine }.id
        }
        // Put current track in the first playlist so both checked and unchecked states show.
        core.client.nowPlaying.value?.track?.let { t ->
            core.client.dispatch(Commands.playlistAdd(firstPlaylistId, listOf(TrackRef(t.serverId, t.id))))
        }
        settle()
        swipeAndCapture("player.addToPlaylist", "player.addToPlaylist.menu", "player.addToPlaylist.menu.$firstPlaylistId", "android-$theme-quick-menu-playlists")

        // Collapse the player to capture bottom-bar and stash quick menus.
        click("player.collapse")
        awaitTag("navBar.library")
        settle()

        // Seed library pins (Album = Play, Artist = Shuffle, Playlist = Open), recent searches, and stash.
        val artists = core.fake.library.artists
        val pinsJson = app.hocket.ui.screens.library.LibraryPins.encode(
            listOf(
                app.hocket.ui.screens.library.PinEntry(app.hocket.ui.screens.library.PinKind.Album.id, albums[0].id, app.hocket.ui.screens.library.PinTap.Play.id),
                app.hocket.ui.screens.library.PinEntry(app.hocket.ui.screens.library.PinKind.Artist.id, artists[0].id, app.hocket.ui.screens.library.PinTap.Shuffle.id),
                app.hocket.ui.screens.library.PinEntry(app.hocket.ui.screens.library.PinKind.Playlist.id, firstPlaylistId, app.hocket.ui.screens.library.PinTap.Open.id),
            ),
        )
        core.client.dispatch(Commands.setSetting(app.hocket.core.SettingKeys.LIBRARY_PINS, pinsJson))
        val recentSearchPrefs = app.hocket.RecentSearchPrefs(compose.activity)
        recentSearchPrefs.clear()
        recentSearchPrefs.remember("late night jazz")
        recentSearchPrefs.remember("ambient electronics")
        recentSearchPrefs.remember("synthwave")
        val stashRefs = core.fake.library.tracks.take(2).map { TrackRef(it.serverId, it.id) }
        core.client.dispatch(app.hocket.core.api.Command.StashAdd(app.hocket.core.api.CommandStashAddInner(stashRefs)))
        awaitTag("stash.chip")
        settle()

        // 8. Library tab quick menu (pinned items with artwork leading slot + tap-action trailing slot).
        swipeAndCapture("navBar.library", "navBar.library.menu", "navBar.library.menu.album.${albums[0].id}", "android-$theme-quick-menu-library-pins")

        // 9. Search tab quick menu (recent searches).
        swipeAndCapture("navBar.search", "navBar.search.menu", "navBar.search.menu.0", "android-$theme-quick-menu-search")

        // 10. Home tab quick menu (off-bar quick jumps).
        swipeAndCapture("navBar.home", "navBar.home.menu", "navBar.home.menu.downloads", "android-$theme-quick-menu-home")

        // 11. Stash chip quick menu.
        swipeAndCapture("stash.chip", "stash.chip.menu", "stash.chip.menu.play", "android-$theme-quick-menu-stash")

        recentSearchPrefs.clear()
    }

    private fun captureDuet(theme: String) {
        val dir = outDir
        assumeTrue("set HOCKET_SCREENSHOT_DIR (or -Dhocket.screenshotDir) to write screenshots", dir != null)
        dir!!.mkdirs()
        val core = TestCore(startPlaying = true)
        val lib = core.fake.library
        compose.setThemedContent(core) { CompositionLocalProvider(LocalFakeCoreBanner provides false) { AppRoot(core.client) } }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        val duet = lib.tracks.first { (it.artists?.size ?: 0) == 2 }
        core.client.dispatch(Commands.playTracks((listOf(duet.id)).map { TrackRef(lib.serverId, it) }, 0, "Duet"))
        compose.waitUntil(5_000) { core.client.nowPlaying.value?.track?.id == duet.id }
        awaitTag("miniPlayer")
        compose.onNodeWithTag("miniPlayer.info").performSemanticsAction(SemanticsActions.OnClick)
        awaitTag("player.playPause")
        settle()
        shot(dir, "android-$theme-06c-player-two-artists")
        click("player.artistLine")
        awaitTag("player.about.artistLink.1")
        settle()
        shot(dir, "android-$theme-06d-info-sheet-two-artists")
        dismissSheet()
    }

    /** A title too long for the line: one line, ellipsis-free, scrolling after a pause. */
    @Test
    @Config(qualifiers = "+night")
    fun longTitle() {
        val dir = outDir
        assumeTrue("set HOCKET_SCREENSHOT_DIR (or -Dhocket.screenshotDir) to write screenshots", dir != null)
        dir!!.mkdirs()
        val core = TestCore(startPlaying = true)
        val lib = core.fake.library
        lib.tracks[0] = lib.tracks[0].copy(title = LONG_TITLE)
        compose.setThemedContent(core) { CompositionLocalProvider(LocalFakeCoreBanner provides false) { AppRoot(core.client) } }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        core.client.dispatch(Commands.playTracks((listOf(lib.tracks[0].id)).map { TrackRef(lib.serverId, it) }, 0, "Long"))
        compose.waitUntil(5_000) { core.client.nowPlaying.value?.track?.title == LONG_TITLE }
        awaitTag("miniPlayer")
        compose.onNodeWithTag("miniPlayer.info").performSemanticsAction(SemanticsActions.OnClick)
        awaitTag("player.playPause")
        // At rest (before the first pass), then part of the way through a pass.
        compose.mainClock.autoAdvance = false
        repeat(30) { compose.mainClock.advanceTimeByFrame() }
        shot(dir, "android-dark-18-player-long-title")
        compose.mainClock.advanceTimeBy(1_800L + 4_000L)
        shot(dir, "android-dark-18b-player-long-title-scrolling")
        compose.mainClock.autoAdvance = true
    }

    /** The player on a narrow phone (display size "largest") at font scale 1.5. */
    @Test
    @Config(qualifiers = "w360dp-h760dp-night-xxhdpi")
    fun largeFont() {
        val dir = outDir
        assumeTrue("set HOCKET_SCREENSHOT_DIR (or -Dhocket.screenshotDir) to write screenshots", dir != null)
        dir!!.mkdirs()
        val core = TestCore(startPlaying = true)
        compose.setContent {
            val base = androidx.compose.ui.platform.LocalDensity.current
            CompositionLocalProvider(androidx.compose.ui.platform.LocalDensity provides androidx.compose.ui.unit.Density(base.density, fontScale = 1.5f)) {
                app.hocket.ui.theme.HocketTheme(client = core.client) {
                    CompositionLocalProvider(LocalCoreClient provides core.client, LocalFakeCoreBanner provides false) { AppRoot(core.client) }
                }
            }
        }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        awaitTag("miniPlayer")
        compose.onNodeWithTag("miniPlayer.info").performSemanticsAction(SemanticsActions.OnClick)
        awaitTag("player.playPause")
        settle()
        shot(dir, "android-dark-14-player-narrow-font-1.5")
        click("player.mode.queue")
        settle()
        shot(dir, "android-dark-15-queue-narrow-font-1.5")
    }

    private fun captureAll(theme: String) {
        val dir = outDir
        assumeTrue("set HOCKET_SCREENSHOT_DIR (or -Dhocket.screenshotDir) to write screenshots", dir != null)
        dir!!.mkdirs()
        val prefix = "android-$theme"
        val core = TestCore(startPlaying = true)
        compose.setThemedContent(core) { CompositionLocalProvider(LocalFakeCoreBanner provides false) { AppRoot(core.client) } }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        awaitTag("miniPlayer")
        settle()
        shot(dir, "$prefix-01-home")

        step {
            compose.onNodeWithTag("navBar.library").performClick()
            compose.waitUntil(5_000) { runCatching { compose.onNodeWithText("Albums").assertExists() }.isSuccess }
            settle()
            compose.onAllNodesWithTag("library.album")[0].performClick()
            awaitTag("detail.header")
            settle()
            shot(dir, "$prefix-02-album")
        }

        step {
            // The mini player half-way through a skip swipe: the next song sliding in.
            halfSwipe("miniPlayer", fraction = 0.3f) { shot(dir, "$prefix-03-mini-swipe-next-peek") }
        }

        step {
            compose.onNodeWithTag("miniPlayer.info").performSemanticsAction(SemanticsActions.OnClick)
            awaitTag("player.playPause")
            settle()
            shot(dir, "$prefix-04-player-artwork-local")
        }

        step {
            halfSwipe("player.artwork", fraction = 0.45f) { shot(dir, "$prefix-05-player-swipe-next-peek") }
        }

        step {
            click("player.title")
            awaitTag("player.about")
            settle()
            shot(dir, "$prefix-06-info-sheet")
            dismissSheet()
        }

        step {
            click("player.more")
            awaitTag("songMenu.header")
            settle()
            shot(dir, "$prefix-07-song-menu")
            dismissSheet()
        }

        step {
            click("player.switchQueue")
            awaitTag("queueSwitcher.sheet")
            settle()
            shot(dir, "$prefix-08-queue-selector")
            dismissSheet()
        }

        step {
            // Dragging along the stars: the rating follows the finger before it is committed.
            val stars = compose.onNodeWithTag("rating").fetchSemanticsNode().boundsInRoot
            compose.onNodeWithTag("rating").performTouchInput {
                down(Offset(4f, height / 2f))
                moveBy(Offset(stars.width * 0.15f, 0f))
                moveBy(Offset(stars.width * 0.45f, 0f))
            }
            compose.mainClock.advanceTimeBy(300)
            compose.waitForIdle()
            shot(dir, "$prefix-09-stars-dragging")
            compose.onNodeWithTag("rating").performTouchInput { cancel() }
            compose.waitForIdle()
        }

        step {
            core.client.dispatch(Commands.setSetting(SettingKeys.DISPLAY_PLAYER_RATING, "false"))
            settle()
            shot(dir, "$prefix-10-player-stars-hidden")
            click("player.mode.queue")
            settle()
            shot(dir, "$prefix-10b-queue-stars-hidden")
            click("player.mode.queue")
            settle()
            core.client.dispatch(Commands.setSetting(SettingKeys.DISPLAY_PLAYER_RATING, "true"))
            settle()
        }

        step {
            click("player.mode.queue")
            settle()
            shot(dir, "$prefix-11-queue")
        }

        step {
            // The lyrics page animates forever: step the clock rather than waiting for idle.
            compose.mainClock.autoAdvance = false
            click("player.mode.lyrics")
            repeat(60) { compose.mainClock.advanceTimeByFrame() }
            shot(dir, "$prefix-12-lyrics")
            // The lyrics' timing, from the song menu while they show.
            click("player.more")
            repeat(60) { compose.mainClock.advanceTimeByFrame() }
            click("player.lyricsTiming")
            // The sheet's window animates in on the looper's clock as well as the test's.
            repeat(30) {
                compose.mainClock.advanceTimeByFrame()
                org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(50))
            }
            shot(dir, "$prefix-12b-lyrics-timing-sheet")
            dismissSheet(frames = true)
            click("player.mode.lyrics")
            repeat(60) { compose.mainClock.advanceTimeByFrame() }
            compose.mainClock.autoAdvance = true
            settle()
        }

        step {
            // Another device plays: "Playing on Laptop" and the accent device button.
            core.client.dispatch(Commands.handoffTo("laptop"))
            core.client.requestSnapshot()
            compose.waitUntil(5_000) { !core.client.ownsTransport.value }
            // Let the "Now playing on Laptop" toast go first.
            compose.mainClock.advanceTimeBy(8_000)
            settle()
            shot(dir, "$prefix-13-player-artwork-remote")
        }
    }

    /** Puts a finger down on [tag], drags it left by [fraction] of its width, runs [whileHeld], lets go. */
    private fun halfSwipe(tag: String, fraction: Float, whileHeld: () -> Unit) {
        val width = compose.onNodeWithTag(tag).fetchSemanticsNode().size.width
        compose.onNodeWithTag(tag).performTouchInput {
            down(center)
            moveBy(Offset(-viewConfiguration.touchSlop - 1f, 0f))
            repeat(6) { moveBy(Offset(-width * fraction / 6f, 0f)) }
        }
        compose.mainClock.advanceTimeBy(100)
        compose.waitForIdle()
        whileHeld()
        compose.onNodeWithTag(tag).performTouchInput { cancel() }
        settle()
    }

    @Suppress("UNCHECKED_CAST")
    private fun rootViews(): List<android.view.View> {
        val global = Class.forName("android.view.WindowManagerGlobal").getMethod("getInstance").invoke(null)
        val field = global.javaClass.getDeclaredField("mViews").apply { isAccessible = true }
        return (field.get(global) as List<android.view.View>).toList()
    }

    /** Closes the sheet on top with its own back handling (the activity's dispatcher would not reach it). */
    private fun dismissSheet(frames: Boolean = false) {
        val views = rootViews().filter { it !== compose.activity.window.decorView }
        views.lastOrNull()?.let { v ->
            val down = android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_BACK)
            val up = android.view.KeyEvent(android.view.KeyEvent.ACTION_UP, android.view.KeyEvent.KEYCODE_BACK)
            compose.runOnUiThread { v.dispatchKeyEvent(down); v.dispatchKeyEvent(up) }
        }
        if (frames) repeat(60) { compose.mainClock.advanceTimeByFrame() } else settle()
    }

    /** A semantics click, its state handed to composition even while the clock is stepped by hand. */
    private fun click(tag: String) {
        compose.onNodeWithTag(tag).performSemanticsAction(SemanticsActions.OnClick)
        compose.runOnUiThread { androidx.compose.runtime.snapshots.Snapshot.sendApplyNotifications() }
    }

    private fun back() {
        compose.activityRule.scenario.onActivity { it.onBackPressedDispatcher.onBackPressed() }
        settle()
    }

    private fun step(block: () -> Unit) {
        runCatching(block).onFailure { println("screenshot step failed: $it"); it.stackTrace.take(12).forEach { e -> println("   at $e") } }
    }

    private fun settle() {
        compose.mainClock.advanceTimeBy(1_500)
        compose.waitForIdle()
    }

    private fun awaitTag(tag: String) {
        compose.waitUntil(5_000) { compose.onAllNodesWithTag(tag).fetchSemanticsNodes().isNotEmpty() }
        compose.waitForIdle()
    }

    /**
     * The activity's window, with every other window (a sheet is a window of its own) drawn over it.
     * Robolectric's capture draws a sheet's window blank, so those are drawn here with the view's
     * own draw, which renders Compose's layers under Robolectric's native graphics.
     */
    /** `HOCKET_SCREENSHOT_ONLY=11-queue,12-lyrics`: write only the shots whose names contain one of these. */
    private val only: List<String>? = (System.getProperty("hocket.screenshotOnly") ?: System.getenv("HOCKET_SCREENSHOT_ONLY"))
        ?.split(',')?.map { it.trim() }?.filter { it.isNotEmpty() }?.takeIf { it.isNotEmpty() }

    private fun shot(dir: File, name: String) {
        if (only != null && only.none { name.contains(it) }) return
        val bitmap = compose.onAllNodes(isRoot())[0].captureToImage().asAndroidBitmap().copy(Bitmap.Config.ARGB_8888, true)
        val canvas = android.graphics.Canvas(bitmap)
        val activityDecor = compose.activity.window.decorView
        for (view in rootViews()) {
            if (view === activityDecor || view.width == 0) continue
            val at = IntArray(2).also { view.getLocationOnScreen(it) }
            canvas.save()
            canvas.translate(at[0].toFloat(), at[1].toFloat())
            view.draw(canvas)
            canvas.restore()
        }
        val file = File(dir, "$name.png")
        file.outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
        println("screenshot: ${file.absolutePath}")
    }

    private companion object {
        const val LONG_TITLE = "The Lighthouse Keeper's Daughter (Live at the Harbour Room)"
    }
}
