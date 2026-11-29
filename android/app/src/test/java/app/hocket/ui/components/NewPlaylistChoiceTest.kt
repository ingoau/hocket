package app.hocket.ui.components

import app.hocket.core.api.AccountInfo
import app.hocket.core.api.AccountKind
import app.hocket.core.api.ProviderCapabilities
import app.hocket.core.api.ServerCapabilities
import app.hocket.core.api.TrackRef
import org.junit.Assert.assertEquals
import org.junit.Test

/** The New playlist dialog's default account (docs/providers.md, Phase 3). */
class NewPlaylistChoiceTest {
    private fun account(id: String, name: String) = AccountInfo(
        id = id, kind = AccountKind.Navidrome, priority = 0u, source = id, url = "https://$id/", username = "u", name = name,
        features = ProviderCapabilities(true, true, true, true, true, true, true, true, true, true, true, true, true, true, false, true),
        capabilities = ServerCapabilities(openSubsonic = false, extensions = emptyList(), transcodeOffset = false, formPost = false, songLyrics = false,
            sonicSimilarity = false, apiKeyAuthentication = false, transcodingExtension = false, nativeApi = false, meetsFloor = true),
        reachable = true,
    )

    @Test
    fun aNewPlaylistGoesWhereItsSongsAre() {
        val accounts = listOf(account("a", "Home"), account("b", "Work"))
        assertEquals("b", NewPlaylistChoice.initial(accounts, listOf(TrackRef("b", "1"), TrackRef("b", "2"))))
        // Songs from several accounts: the first account (the core refuses the other's songs).
        assertEquals("a", NewPlaylistChoice.initial(accounts, listOf(TrackRef("a", "1"), TrackRef("b", "2"))))
        assertEquals("a", NewPlaylistChoice.initial(accounts, emptyList()))
        assertEquals("a", NewPlaylistChoice.initial(listOf(account("a", "Home")), listOf(TrackRef("a", "1"), TrackRef("x", "2"))))
        // YouTube Music songs carry the source `ytm`; the account's id is its channel id.
        val ytm = account("UCme", "YouTube Music").copy(kind = AccountKind.YoutubeMusic, source = "ytm")
        assertEquals("UCme", NewPlaylistChoice.initial(accounts + ytm, listOf(TrackRef("ytm", "v1"), TrackRef("ytm", "v2"))))
    }
}
