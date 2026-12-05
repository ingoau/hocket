package app.hocket.core

import app.hocket.core.PlaylistFolders.displayName
import app.hocket.core.PlaylistFolders.segments
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The core's `playlist_folders.rs` cases, then the folder tree, paths and the namer. */
class PlaylistFoldersTest {
    @Test
    fun splitsOnSlashes() {
        assertEquals(listOf("Rock", "90s", "Grunge"), segments("Rock/90s/Grunge"))
        assertEquals(listOf("Plain"), segments("Plain"))
    }

    @Test
    fun escapedSlashIsLiteral() {
        assertEquals(listOf("AC/DC", "Best of"), segments("""AC\/DC/Best of"""))
        assertEquals(listOf("Rock", "AC/DC"), segments("""Rock/AC\/DC"""))
        // A backslash not before a slash is kept.
        assertEquals(listOf("""a\b""", "c"), segments("""a\b/c"""))
        assertEquals(listOf("""a\/b"""), segments("""a\\/b"""))
    }

    @Test
    fun trimsAndDropsEmptySegments() {
        assertEquals(listOf("Rock", "90s"), segments(" Rock / 90s "))
        assertEquals(listOf("Rock", "90s"), segments("/Rock//90s/"))
        assertEquals(listOf("/"), segments("/"))
        assertEquals(listOf(""), segments(""))
        assertEquals(listOf("  "), segments("  "))
    }

    @Test
    fun trimsWhatRustCallsWhitespace() {
        assertEquals(listOf("Rock", "x"), segments("Rock\u0085/x"))
        assertEquals(listOf("Rock", "x"), segments("\u3000Rock\u00A0/\u2028x\u202F"))
        // Kotlin's trim would strip these; Rust's doesn't.
        assertEquals(listOf("\u001Cx"), segments("\u001Cx"))
        assertEquals(listOf("a\u001F", "b"), segments("a\u001F/b"))
    }

    @Test
    fun aNameInAFolderRoundTrips() {
        assertEquals("Plain", PlaylistFolders.nameIn(emptyList(), "Plain"))
        assertEquals("""Rock/AC\/DC/Live""", PlaylistFolders.nameIn(listOf("Rock", "AC/DC"), "Live"))
        assertEquals(listOf("Rock", "AC/DC", "Live"), segments(PlaylistFolders.nameIn(listOf("Rock", "AC/DC"), "Live")))
    }

    @Test
    fun displayNameFollowsTheSetting() {
        assertEquals("Grunge", displayName("Rock/90s/Grunge", true))
        assertEquals("Rock/90s/Grunge", displayName("Rock/90s/Grunge", false))
        assertEquals("AC/DC", displayName("""AC\/DC""", true))
        assertEquals("""AC\/DC""", displayName("""AC\/DC""", false))
    }

    @Test
    fun treeMergesFoldersAndSortsThemIgnoringCase() {
        val names = listOf("b", "Rock/90s/Grunge", "zed/x", "Rock / Classics", "a", "Rock//90s/Britpop", "Alpha/y", """AC\/DC/Live""")
        val root = PlaylistFolders.tree(names) { it }
        assertEquals(listOf("AC/DC", "Alpha", "Rock", "zed"), root.folders.map { it.name })
        // Items keep the order they came in, at every level.
        assertEquals(listOf("b", "a"), root.items)
        val rock = root.find(listOf("Rock"))!!
        assertEquals(listOf("Rock"), rock.path)
        assertEquals(listOf("90s"), rock.folders.map { it.name })
        assertEquals(listOf("Rock / Classics"), rock.items)
        assertEquals(listOf("Rock/90s/Grunge", "Rock//90s/Britpop"), root.find(listOf("Rock", "90s"))!!.items)
        assertEquals(listOf("Rock", "90s"), root.find(listOf("Rock", "90s"))!!.path)
        assertEquals(3, rock.count)
        assertEquals(names.size, root.count)
        assertEquals(names.toSet(), root.all().toSet())
        assertNull(root.find(listOf("Rock", "nope")))
        assertEquals(listOf("Rock", "90s"), root.nearest(listOf("Rock", "90s")))
        assertEquals(listOf("Rock"), root.nearest(listOf("Rock", "nope", "deeper")))
        assertEquals(emptyList<String>(), root.nearest(listOf("Gone")))
        assertEquals(root, root.find(emptyList()))
    }

    @Test
    fun aNameThatIsOnlySlashesStaysAtTheRoot() {
        val root = PlaylistFolders.tree(listOf("/", "//")) { it }
        assertTrue(root.folders.isEmpty())
        assertEquals(listOf("/", "//"), root.items)
    }

    @Test
    fun pathsRoundTrip() {
        for (path in listOf(emptyList(), listOf("Rock"), listOf("AC/DC", """a\""", "x"), listOf("\"quoted\"", "ü"))) {
            assertEquals(path, PlaylistFolders.decodePath(PlaylistFolders.encodePath(path)))
        }
        assertEquals(emptyList<String>(), PlaylistFolders.decodePath("not json"))
    }

    @Test
    fun matchesTheShownNameOrAFolder() {
        assertTrue(PlaylistFolders.matches("Rock/90s/Grunge", "grun", true))
        assertTrue(PlaylistFolders.matches("Rock/90s/Grunge", "rock", true))
        // No slash to match with folders on: none is shown.
        assertFalse(PlaylistFolders.matches("Rock/90s/Grunge", "k/9", true))
        assertTrue(PlaylistFolders.matches("Rock/90s/Grunge", "k/9", false))
        assertTrue(PlaylistFolders.matches("""AC\/DC""", "ac/dc", true))
    }

    @Test
    fun namerOffChangesNothing() {
        val off = PlaylistNamer.Off
        assertEquals("Rock/90s", off.name("Rock/90s"))
        assertEquals(emptyList<String>(), off.folder("Rock/90s"))
        assertNull(off.folderLabel("Rock/90s"))
        val on = PlaylistNamer(true)
        assertEquals("90s", on.name("Rock/90s"))
        assertEquals("Rock › AC/DC", on.folderLabel("""Rock/AC\/DC/Live"""))
        assertNull(on.folderLabel("Plain"))
    }
}
