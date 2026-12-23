package app.hocket.playback

import android.app.Application
import android.content.Context
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import java.security.KeyStoreException
import javax.crypto.AEADBadTagException
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config

/** [KeystoreCredentialStore] over Robolectric SharedPreferences with a fake [CredentialCrypto]. */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [34], application = Application::class)
class KeystoreCredentialStoreTest {
    /** Reversible byte shift; [failWith] and [present] script the keystore's moods. */
    private class FakeCrypto : CredentialCrypto {
        var present = true
        var failWith: Exception? = null
        var encryptFailWith: Exception? = null
        override fun keyPresent() = present
        override fun encrypt(plain: ByteArray): Pair<ByteArray, ByteArray> {
            encryptFailWith?.let { throw it }
            return byteArrayOf(1, 2, 3) to ByteArray(plain.size) { (plain[it] + 1).toByte() }
        }
        override fun decrypt(iv: ByteArray, data: ByteArray): ByteArray {
            failWith?.let { throw it }
            return ByteArray(data.size) { (data[it] - 1).toByte() }
        }
    }

    private val context: Context get() = ApplicationProvider.getApplicationContext()
    private val crypto = FakeCrypto()
    private lateinit var store: KeystoreCredentialStore
    private val url = "https://music.example.net"
    private val key = ServerCredentialStore.key(url, "alice")
    private fun prefs(name: String) = context.getSharedPreferences(name, Context.MODE_PRIVATE)

    @Before
    fun setUp() {
        prefs(KeystoreCredentialStore.PREFS).edit().clear().commit()
        prefs(KeystoreCredentialStore.NAMES_PREFS).edit().clear().commit()
        prefs(KeystoreCredentialStore.LOGINS_PREFS).edit().clear().commit()
        prefs(KeystoreCredentialStore.LAN_KEYS_PREFS).edit().clear().commit()
        store = KeystoreCredentialStore(context, crypto)
    }

    @Test
    fun theLanKeyIsKeptEncryptedWithItsLoginAndGoesWithIt() {
        // No login: nothing to keep it with.
        store.saveLanKey(url, "alice", "v1.key")
        assertTrue(prefs(KeystoreCredentialStore.LAN_KEYS_PREFS).all.isEmpty())
        store.save(ServerCredential(url, "alice", "pw", null))
        assertNull(store.get(url, "alice")!!.lanKey)
        store.saveLanKey("$url/", "alice", "v1.key")
        assertEquals("v1.key", store.get(url, "alice")!!.lanKey)
        assertEquals("pw", store.get(url, "alice")!!.password)
        val stored = prefs(KeystoreCredentialStore.LAN_KEYS_PREFS).getString(key, null)!!
        assertFalse("encrypted, not in the clear", stored.contains("v1.key"))
        // Saving the login again without one (a new password) drops it; with one replaces it.
        store.save(ServerCredential(url, "alice", "new", null))
        assertNull(store.get(url, "alice")!!.lanKey)
        store.save(ServerCredential(url, "alice", "new", null, "v1.other"))
        assertEquals("v1.other", store.get(url, "alice")!!.lanKey)
        store.remove(url, "alice")
        assertTrue(prefs(KeystoreCredentialStore.LAN_KEYS_PREFS).all.isEmpty())
    }

    @Test
    fun anUnreadableLanKeyIsDroppedAndTheLoginStays() {
        store.save(ServerCredential(url, "alice", "pw", null, "v1.key"))
        prefs(KeystoreCredentialStore.LAN_KEYS_PREFS).edit().putString(key, "garbage").commit()
        val c = store.get(url, "alice")!!
        assertEquals("pw", c.password)
        assertNull(c.lanKey)
        assertTrue(prefs(KeystoreCredentialStore.LAN_KEYS_PREFS).all.isEmpty())
    }

    @Test
    fun roundTripWithTheNameInItsOwnFile() {
        store.save(ServerCredential("$url/", "alice", "s3cret", "Home"))
        val c = store.get(url, "alice")!!
        assertEquals("s3cret", c.password)
        assertEquals("Home", c.name)
        assertEquals(url, c.url)
        assertEquals(setOf(key), prefs(KeystoreCredentialStore.PREFS).all.keys)
        assertEquals(setOf(key), prefs(KeystoreCredentialStore.NAMES_PREFS).all.keys)
        assertEquals(listOf(url to "alice"), store.keys())
        assertEquals(1, store.all().size)
        store.remove(url, "alice")
        assertTrue(store.keys().isEmpty())
        assertTrue(prefs(KeystoreCredentialStore.NAMES_PREFS).all.isEmpty())
    }

    @Test
    fun transientKeystoreFailureKeepsTheEntryAndReportsItUnavailable() {
        store.save(ServerCredential(url, "alice", "pw", null))
        crypto.failWith = KeyStoreException("keystore2 restarting")
        assertTrue(store.lookup(url, "alice") is CredentialLookup.Unavailable)
        assertNull(store.get(url, "alice"))
        assertTrue(store.all().isEmpty())
        assertEquals(listOf(url to "alice"), store.unavailable())
        assertTrue("nothing was deleted", prefs(KeystoreCredentialStore.PREFS).contains(key))
        crypto.failWith = null
        assertEquals("readable again once the keystore recovers", "pw", store.get(url, "alice")?.password)
        assertTrue(store.unavailable().isEmpty())
    }

    @Test
    fun rejectedCiphertextIsDeleted() {
        store.save(ServerCredential(url, "alice", "pw", "Home"))
        crypto.failWith = AEADBadTagException("tag mismatch")
        assertEquals(CredentialLookup.Missing, store.lookup(url, "alice"))
        assertTrue(prefs(KeystoreCredentialStore.PREFS).all.isEmpty())
        assertTrue(prefs(KeystoreCredentialStore.NAMES_PREFS).all.isEmpty())
    }

    @Test
    fun missingKeyDeletesTheUnrecoverableEntry() {
        store.save(ServerCredential(url, "alice", "pw", null))
        crypto.present = false
        assertEquals(CredentialLookup.Missing, store.lookup(url, "alice"))
        assertTrue(prefs(KeystoreCredentialStore.PREFS).all.isEmpty())
    }

    @Test
    fun malformedEntryIsDeleted() {
        prefs(KeystoreCredentialStore.PREFS).edit().putString(key, "not-iv-and-data").commit()
        assertEquals(CredentialLookup.Missing, store.lookup(url, "alice"))
        assertTrue(prefs(KeystoreCredentialStore.PREFS).all.isEmpty())
    }

    @Test
    fun retainOnlyDropsEverythingElse() {
        store.save(ServerCredential(url, "alice", "pw", null))
        store.save(ServerCredential("https://other.example.net", "bob", "pw2", null))
        store.retainOnly(listOf("HTTPS://Music.Example.Net/" to "alice"))
        assertEquals(listOf(url to "alice"), store.keys())
        store.retainOnly(emptyList())
        assertTrue(store.keys().isEmpty())
    }

    @Test
    fun encryptFailureReturnsFailedReasonAndWritesNothing() {
        crypto.encryptFailWith = java.security.ProviderException("Keystore operation failed", KeyStoreException("keymaster -1000"))
        val result = store.save(ServerCredential(url, "alice", "pw", "Home"))
        assertTrue(result is CredentialSave.Failed)
        val reason = (result as CredentialSave.Failed).reason
        assertTrue(reason, reason.contains("ProviderException: Keystore operation failed"))
        assertTrue(reason, reason.contains("KeyStoreException: keymaster -1000"))
        assertTrue(prefs(KeystoreCredentialStore.PREFS).all.isEmpty())
        assertTrue(prefs(KeystoreCredentialStore.LOGINS_PREFS).all.isEmpty())
        assertTrue(prefs(KeystoreCredentialStore.NAMES_PREFS).all.isEmpty())
    }
}
