package app.hocket.playback

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.util.Base64
import android.util.Log
import java.security.KeyStore
import java.security.UnrecoverableKeyException
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * One stored login. The password never appears in logs, toasts or `toString`, nor does [lanKey]: the
 * LAN key the core derived from this password ([Event.LanKeyDerived]), as secret as it is.
 */
class ServerCredential(val url: String, val username: String, val password: String, val name: String?, val lanKey: String? = null) {
    override fun toString(): String = "ServerCredential(url=$url, username=$username)"
}

/** Outcome of looking a stored login up. */
sealed class CredentialLookup {
    data class Found(val credential: ServerCredential) : CredentialLookup()

    /** Nothing is stored for the key. */
    object Missing : CredentialLookup()

    /**
     * A login is stored but cannot be read right now (the keystore threw something other than a
     * tag failure: `keystore2` restarting, OEM quirks after boot or an OS upgrade). It is kept; the
     * user is asked for the password again instead of being silently signed out.
     */
    data class Unavailable(val reason: String) : CredentialLookup()
}

/** Outcome of saving a login to the credential store. */
sealed class CredentialSave {
    object Saved : CredentialSave()

    /** Secure storage refused to save the login (e.g. a broken or unavailable Android Keystore). */
    data class Failed(val reason: String) : CredentialSave()
}

/**
 * Where passwords live on Android. The core persists server metadata only (design: credentials in
 * the platform keystore); the app replays `AddServer` from here on every core start.
 *
 * Passwords are AES/GCM-encrypted with a non-exportable key in the Android Keystore and kept in
 * private SharedPreferences, keyed by the account they sign in (the core's `AccountId`, see
 * [AccountIds]).
 */
interface ServerCredentialStore {
    /** Every stored `(url, username)`, readable or not. Urls are normalised (no trailing slash). */
    fun keys(): List<Pair<String, String>>
    fun lookup(url: String, username: String): CredentialLookup
    fun get(url: String, username: String): ServerCredential? = (lookup(url, username) as? CredentialLookup.Found)?.credential

    /** Every readable login. Stored-but-unreadable ones are listed by [unavailable] instead. */
    fun all(): List<ServerCredential> = keys().mapNotNull { (url, user) -> get(url, user) }

    /** Keys whose login is stored but cannot be read right now (see [CredentialLookup.Unavailable]). */
    fun unavailable(): List<Pair<String, String>> = keys().filter { (url, user) -> lookup(url, user) is CredentialLookup.Unavailable }

    /** Every stored key looked up once: what [all] and [unavailable] give, for one pass over the keystore. */
    fun lookupAll(): Map<Pair<String, String>, CredentialLookup> = keys().associateWith { (url, user) -> lookup(url, user) }
    /** Stores the login. A [ServerCredential.lanKey] it has replaces the one kept; without one, the kept one goes. */
    fun save(credential: ServerCredential): CredentialSave

    /**
     * Keeps [key] as the stored login's LAN key (nothing happens when there is no such login). A
     * key that can't be kept is just derived again by the core next time: no error.
     */
    fun saveLanKey(url: String, username: String, key: String) {
        get(url, username)?.let { c -> save(ServerCredential(c.url, c.username, c.password, c.name, key)) }
    }
    fun remove(url: String, username: String)

    /** Drops every credential whose account id is not in [keep]. */
    fun retainOnly(keep: Collection<Pair<String, String>>) {
        val keepIds = keep.map { (url, user) -> key(url, user) }.toSet()
        keys().filter { (url, user) -> key(url, user) !in keepIds }.forEach { (url, user) -> remove(url, user) }
    }

    companion object {
        /** The account a login signs in: what stores and login sets are keyed by. */
        fun key(url: String, username: String) = AccountIds.navidrome(url, username)
    }
}

/** In-memory store for tests and previews. */
class InMemoryCredentialStore : ServerCredentialStore {
    private val map = LinkedHashMap<String, ServerCredential>()
    override fun keys() = map.values.map { it.url to it.username }
    override fun lookup(url: String, username: String): CredentialLookup =
        map[ServerCredentialStore.key(url, username)]?.let { CredentialLookup.Found(it) } ?: CredentialLookup.Missing
    override fun save(credential: ServerCredential): CredentialSave {
        val c = ServerCredential(credential.url.trimEnd('/'), credential.username, credential.password, credential.name, credential.lanKey)
        map[ServerCredentialStore.key(c.url, c.username)] = c
        return CredentialSave.Saved
    }
    override fun saveLanKey(url: String, username: String, key: String) {
        val k = ServerCredentialStore.key(url, username)
        map[k]?.let { c -> map[k] = ServerCredential(c.url, c.username, c.password, c.name, key) }
    }
    override fun remove(url: String, username: String) { map.remove(ServerCredentialStore.key(url, username)) }
}

/**
 * The cipher seam of [KeystoreCredentialStore]: AES/GCM with an Android Keystore key in production,
 * a fake in tests. [decrypt] throws [AEADBadTagException] for tampered or foreign ciphertext and any
 * other exception for a transient keystore failure.
 */
interface CredentialCrypto {
    /** False when the key is gone (keystore wiped, data restored on another device): the ciphertext is unrecoverable. */
    fun keyPresent(): Boolean
    /** Returns `iv` to `ciphertext`. */
    fun encrypt(plain: ByteArray): Pair<ByteArray, ByteArray>
    fun decrypt(iv: ByteArray, data: ByteArray): ByteArray
}

class AndroidKeystoreCrypto : CredentialCrypto {
    private companion object {
        const val ALIAS = "hocket-credentials-v1"
        const val GCM_TAG_BITS = 128
    }

    // The opened keystore and the key, kept between calls (each open and key fetch is a keystore2
    // round trip, and a cold start decrypts every stored login). Dropped on any failure, so a key
    // that went away is looked up afresh.
    @Volatile private var store: KeyStore? = null
    @Volatile private var cachedKey: SecretKey? = null

    private fun keystore(): KeyStore = store ?: KeyStore.getInstance("AndroidKeyStore").apply { load(null) }.also { store = it }

    private fun <T> keystoreCall(block: () -> T): T = try { block() } catch (e: Exception) { store = null; cachedKey = null; throw e }

    private fun key(): SecretKey = cachedKey ?: freshKey().also { cachedKey = it }

    private fun generateKey(): SecretKey {
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        gen.init(
            KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        return gen.generateKey()
    }

    private fun freshKey(): SecretKey =
        (keystore().getKey(ALIAS, null) as? SecretKey) ?: generateKey()

    private fun encryptWith(secretKey: SecretKey, plain: ByteArray): Pair<ByteArray, ByteArray> {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, secretKey)
        return cipher.iv to cipher.doFinal(plain)
    }

    // When the keystore itself cannot be opened nothing is known about the key: report it present so
    // the failure is treated as transient rather than as a reason to delete data.
    override fun keyPresent(): Boolean = try { keystoreCall { keystore().containsAlias(ALIAS) } } catch (e: Exception) { true }

    override fun encrypt(plain: ByteArray): Pair<ByteArray, ByteArray> = keystoreCall {
        try {
            // A fresh key for saves (rare): one that went away since it was cached is regenerated here.
            encryptWith(freshKey().also { cachedKey = it }, plain)
        } catch (e: KeyPermanentlyInvalidatedException) {
            // Only regenerate when the alias itself is permanently unusable (never on a transient
            // Keystore/InvalidKeyException failure, which must not wipe an otherwise healthy key).
            regenerateAndEncrypt(plain)
        } catch (e: UnrecoverableKeyException) {
            regenerateAndEncrypt(plain)
        }
    }

    private fun regenerateAndEncrypt(plain: ByteArray): Pair<ByteArray, ByteArray> {
        cachedKey = null
        runCatching { keystore().deleteEntry(ALIAS) }
        return encryptWith(generateKey().also { cachedKey = it }, plain)
    }

    override fun decrypt(iv: ByteArray, data: ByteArray): ByteArray = keystoreCall {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(GCM_TAG_BITS, iv))
        cipher.doFinal(data)
    }
}

/**
 * Ciphertext lives in `hocket-credentials` (`url|user` -> `base64(iv):base64(data)`); display names
 * in a separate `hocket-credential-names` file so [keys] never mistakes a name for a login, and the
 * LAN key, encrypted the same way, in `hocket-credential-lan-keys`. All of them are excluded from
 * backup and device transfer (the key does not travel). A LAN key that can't be read is dropped on
 * its own: the core derives it again, and the login stays.
 *
 * A stored login is deleted only when it can never be read again: the ciphertext is malformed, GCM
 * rejects it ([AEADBadTagException]: tampered, or encrypted with a key that no longer exists), or
 * the key alias is gone. Any other keystore failure is reported as [CredentialLookup.Unavailable]
 * and the entry is kept.
 */
class KeystoreCredentialStore(context: Context, private val crypto: CredentialCrypto = AndroidKeystoreCrypto()) : ServerCredentialStore {
    companion object {
        private const val TAG = "CredentialStore"
        const val PREFS = "hocket-credentials"
        const val NAMES_PREFS = "hocket-credential-names"
        /** Account id → `url|username`: the login each stored password belongs to. */
        const val LOGINS_PREFS = "hocket-credential-logins"
        /** Account id → the encrypted LAN key the core derived from its password. */
        const val LAN_KEYS_PREFS = "hocket-credential-lan-keys"
    }

    private val prefs = context.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    private val names = context.applicationContext.getSharedPreferences(NAMES_PREFS, Context.MODE_PRIVATE)
    private val logins = context.applicationContext.getSharedPreferences(LOGINS_PREFS, Context.MODE_PRIVATE)
    private val lanKeys = context.applicationContext.getSharedPreferences(LAN_KEYS_PREFS, Context.MODE_PRIVATE)

    override fun keys(): List<Pair<String, String>> = logins.all.values
        .mapNotNull { v -> (v as? String)?.split("|", limit = 2)?.takeIf { it.size == 2 }?.let { it[0] to it[1] } }

    override fun lookup(url: String, username: String): CredentialLookup {
        val k = ServerCredentialStore.key(url, username)
        val stored = prefs.getString(k, null) ?: return CredentialLookup.Missing
        val parts = stored.split(":", limit = 2)
        val (iv, data) = try {
            if (parts.size != 2) throw IllegalArgumentException("no iv")
            Base64.decode(parts[0], Base64.NO_WRAP) to Base64.decode(parts[1], Base64.NO_WRAP)
        } catch (e: IllegalArgumentException) {
            return drop(k, "stored credential is malformed")
        }
        if (!crypto.keyPresent()) return drop(k, "keystore key is gone (wiped or restored from another device)")
        val plain = try {
            crypto.decrypt(iv, data)
        } catch (e: AEADBadTagException) {
            return drop(k, "credential rejected by the keystore key")
        } catch (e: Exception) {
            Log.w(TAG, "credential unreadable right now (${e.javaClass.simpleName}); keeping it, re-login needed")
            return CredentialLookup.Unavailable(e.javaClass.simpleName)
        }
        return CredentialLookup.Found(ServerCredential(url.trimEnd('/'), username, String(plain, Charsets.UTF_8), names.getString(k, null), readLanKey(k)))
    }

    /** The login's LAN key, or null (none, or unreadable: then it is dropped, and derived again). */
    private fun readLanKey(k: String): String? {
        val stored = lanKeys.getString(k, null) ?: return null
        return try {
            val parts = stored.split(":", limit = 2)
            if (parts.size != 2) throw IllegalArgumentException("no iv")
            String(crypto.decrypt(Base64.decode(parts[0], Base64.NO_WRAP), Base64.decode(parts[1], Base64.NO_WRAP)), Charsets.UTF_8)
        } catch (e: Exception) {
            Log.w(TAG, "stored LAN key unreadable (${e.javaClass.simpleName}); dropping it")
            lanKeys.edit().remove(k).apply()
            null
        }
    }

    private fun encrypted(plain: String): String {
        val (iv, data) = crypto.encrypt(plain.toByteArray(Charsets.UTF_8))
        return Base64.encodeToString(iv, Base64.NO_WRAP) + ":" + Base64.encodeToString(data, Base64.NO_WRAP)
    }

    override fun saveLanKey(url: String, username: String, key: String) {
        val k = ServerCredentialStore.key(url, username)
        if (!logins.contains(k)) return
        try {
            lanKeys.edit().putString(k, encrypted(key)).apply()
        } catch (e: Exception) {
            Log.w(TAG, "could not store the LAN key (${e.javaClass.simpleName}); the core derives it again next time")
        }
    }

    private fun drop(k: String, why: String): CredentialLookup {
        Log.w(TAG, "$why; dropping it")
        removeKey(k)
        return CredentialLookup.Missing
    }

    override fun save(credential: ServerCredential): CredentialSave {
        val k = ServerCredentialStore.key(credential.url, credential.username)
        return try {
            val password = encrypted(credential.password)
            // Only a cache of the core's: one that can't be encrypted is left out, never failing the login.
            val lanKey = credential.lanKey?.let { key ->
                runCatching { encrypted(key) }.onFailure { Log.w(TAG, "could not store the LAN key (${it.javaClass.simpleName})") }.getOrNull()
            }
            prefs.edit().putString(k, password).apply()
            lanKeys.edit().apply { if (lanKey != null) putString(k, lanKey) else remove(k) }.apply()
            logins.edit().putString(k, credential.url.trimEnd('/') + "|" + credential.username).apply()
            names.edit().apply { if (credential.name != null) putString(k, credential.name) else remove(k) }.apply()
            CredentialSave.Saved
        } catch (e: Exception) {
            Log.e(TAG, "could not store credential", e)
            CredentialSave.Failed(describeFailure(e))
        }
    }

    private fun describeFailure(e: Throwable): String =
        generateSequence(e) { it.cause }.take(4).map { t ->
            val name = t.javaClass.simpleName.ifEmpty { t.javaClass.name }
            val msg = t.message?.trim()?.takeIf { it.isNotEmpty() }
            if (msg != null) "$name: $msg" else name
        }.distinct().joinToString(" — ")

    override fun remove(url: String, username: String) = removeKey(ServerCredentialStore.key(url, username))

    private fun removeKey(k: String) {
        prefs.edit().remove(k).apply()
        names.edit().remove(k).apply()
        logins.edit().remove(k).apply()
        lanKeys.edit().remove(k).apply()
    }
}
