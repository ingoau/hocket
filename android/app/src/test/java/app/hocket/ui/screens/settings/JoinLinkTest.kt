package app.hocket.ui.screens.settings

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class JoinLinkTest {
    private val key = "0123456789abcdef".repeat(4)

    @Test
    fun aGoodLinkGivesItsAddressAndKey() {
        assertEquals(JoinLink("wss://c.example/ws", key), JoinLink.parse("hocket://coordinator?url=wss%3A%2F%2Fc.example%2Fws&key=$key"))
        // Whitespace around it (a pasted line) is ignored; the parameters come in any order.
        assertEquals(JoinLink("wss://c.example/ws", key), JoinLink.parse("  hocket://coordinator?key=$key&url=wss%3A%2F%2Fc.example%2Fws\n"))
        assertEquals(JoinLink("ws://10.0.0.2:7600/ws", key), JoinLink.parse("hocket://coordinator?url=ws%3A%2F%2F10.0.0.2%3A7600%2Fws&key=$key"))
    }

    @Test
    fun theUrlIsDecoded() {
        assertEquals("wss://c.example:8443/ws?room=home&x=1", JoinLink.parse("hocket://coordinator?url=wss%3A%2F%2Fc.example%3A8443%2Fws%3Froom%3Dhome%26x%3D1&key=$key")?.url)
        // Left as typed when nothing in it is encoded.
        assertEquals("wss://c.example/ws", JoinLink.parse("hocket://coordinator?url=wss://c.example/ws&key=$key")?.url)
    }

    @Test
    fun theKeyIsCaseInsensitiveAndComesBackLowerCase() {
        assertEquals(key, JoinLink.parse("hocket://coordinator?url=wss%3A%2F%2Fc.example&key=${key.uppercase()}")?.key)
        assertEquals(JoinLink("wss://c.example", key), JoinLink.parse("HOCKET://COORDINATOR?url=wss%3A%2F%2Fc.example&key=$key"))
    }

    @Test
    fun extraParametersAreIgnored() {
        assertEquals(JoinLink("wss://c.example/ws", key), JoinLink.parse("hocket://coordinator?v=2&url=wss%3A%2F%2Fc.example%2Fws&name=home&key=$key&x"))
    }

    @Test
    fun aMissingKeyOrUrlIsNoLink() {
        assertNull(JoinLink.parse("hocket://coordinator?url=wss%3A%2F%2Fc.example%2Fws"))
        assertNull(JoinLink.parse("hocket://coordinator?url=wss%3A%2F%2Fc.example%2Fws&key="))
        assertNull(JoinLink.parse("hocket://coordinator?key=$key"))
        assertNull(JoinLink.parse("hocket://coordinator"))
        assertNull(JoinLink.parse(""))
        assertNull(JoinLink.parse(null))
    }

    @Test
    fun aBadKeyIsNoLink() {
        val url = "url=wss%3A%2F%2Fc.example%2Fws"
        assertNull(JoinLink.parse("hocket://coordinator?$url&key=${key.dropLast(1)}"))
        assertNull(JoinLink.parse("hocket://coordinator?$url&key=${key}0"))
        assertNull(JoinLink.parse("hocket://coordinator?$url&key=${key.dropLast(1)}g"))
        assertNull(JoinLink.parse("hocket://coordinator?$url&key=ABCD-EFGH"))
    }

    @Test
    fun anotherSchemeHostOrAddressIsNoLink() {
        val q = "url=wss%3A%2F%2Fc.example%2Fws&key=$key"
        assertNull(JoinLink.parse("https://coordinator?$q"))
        assertNull(JoinLink.parse("hocket://claim?$q"))
        assertNull(JoinLink.parse("hocket://pair?$q"))
        assertNull(JoinLink.parse("hocket://coordinators?$q"))
        assertNull(JoinLink.parse("see hocket://coordinator?$q"))
        // The coordinator's address must be a WebSocket one.
        assertNull(JoinLink.parse("hocket://coordinator?url=https%3A%2F%2Fc.example%2Fws&key=$key"))
        assertNull(JoinLink.parse("hocket://coordinator?url=c.example&key=$key"))
        assertNull(JoinLink.parse("hocket://coordinator?url=wss%3A%2F%2F&key=$key"))
    }
}
