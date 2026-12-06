package app.hocket.ui.components

import app.hocket.core.ActionIds
import app.hocket.core.Commands
import app.hocket.core.PlaylistNamer
import app.hocket.core.api.ActionDescriptor
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The playlist tools' dialogs: which actions ask first, and the names an edit saves. */
class PlaylistToolsTest {
    private fun action(id: String, destructive: Boolean = false, undoable: Boolean = false) =
        ActionDescriptor(id, id, "", "library", true, null, undoable, destructive)

    @Test
    fun theUiHandledToolsOpenTheirDialogs() {
        val one = Commands.playlists(listOf("p1"))
        val two = Commands.playlists(listOf("p1", "p2"))
        assertEquals(MenuDialog.EditPlaylist("p1"), MenuDialog.of(action(ActionIds.EDIT_PLAYLIST), one))
        assertEquals(MenuDialog.PlaylistCover("p1"), MenuDialog.of(action(ActionIds.CHANGE_PLAYLIST_COVER), one))
        assertEquals(MenuDialog.SortPlaylist("p1"), MenuDialog.of(action(ActionIds.SORT_PLAYLIST), one))
        assertEquals(MenuDialog.MoveToFolder(listOf("p1", "p2")), MenuDialog.of(action(ActionIds.MOVE_TO_FOLDER), two))
        assertEquals(MenuDialog.DeletePlaylists(listOf("p1", "p2")), MenuDialog.of(action(ActionIds.DELETE_PLAYLIST, destructive = true), two))
        assertEquals(MenuDialog.NewPlaylist(emptyList()), MenuDialog.of(action(ActionIds.NEW_PLAYLIST), one))
        // One playlist's tools have nothing to act on for several.
        assertNull(MenuDialog.of(action(ActionIds.EDIT_PLAYLIST), two))
    }

    @Test
    fun onlyDestructiveActionsWithoutUndoConfirm() {
        assertTrue(MenuDialog.hosted(action(ActionIds.DELETE_SAVED_QUEUE, destructive = true)))
        assertFalse(MenuDialog.hosted(action(ActionIds.REMOVE_FROM_PLAYLIST, destructive = true, undoable = true)))
        assertFalse(MenuDialog.hosted(action(ActionIds.UNPIN, destructive = true)))
        assertFalse(MenuDialog.hosted(action(ActionIds.REMOVE_PLAYLIST_DUPLICATES, undoable = true)))
        assertFalse(MenuDialog.hosted(action(ActionIds.DUPLICATE_PLAYLIST)))
    }

    @Test
    fun anEditKeepsTheFolder() {
        val folders = PlaylistNamer(true)
        assertEquals("Rock/90s/Loud", editedPlaylistName("Rock/90s/Grunge", " Loud ", folders))
        // A slash typed in the name is part of it, not a new folder.
        assertEquals("Rock/AC\\/DC", editedPlaylistName("Rock/Grunge", "AC/DC", folders))
        // Unchanged: the raw name as it was (spacing and all).
        assertEquals("Rock / Grunge", editedPlaylistName("Rock / Grunge", "Grunge", folders))
        // Folders off: the name as typed.
        assertEquals("Rock/Loud", editedPlaylistName("Rock/Grunge", "Rock/Loud", PlaylistNamer.Off))
    }
}
