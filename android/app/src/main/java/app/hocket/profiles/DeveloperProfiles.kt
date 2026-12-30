package app.hocket.profiles

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.util.Log
import app.hocket.MainActivity
import app.hocket.playback.CoreHost
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.io.File
import kotlin.system.exitProcess

/**
 * Developer profiles for the running process: [ProfileStore] behind a lock, its registry as a flow
 * for the UI, and the restart a switch needs. [install] runs from `HocketApp.attachBaseContext`,
 * before any content provider, service or the core opens a file, so the swap it applies is safe.
 *
 * Global (outside every profile): the profile list and [ProfileRegistry.developerMode]. Everything
 * else (the core's database, logins, settings, downloads, caches, logs, the device id) belongs to a
 * profile, because it all lives in the data dir that is swapped.
 */
object DeveloperProfiles {
    private const val TAG = "DeveloperProfiles"

    /** Left out of a copy: the stream cache (rebuilt on demand) and the device id (so the copy is a new device). */
    val COPY_SKIP = setOf("cache", "no_backup/errata-v2", "shared_prefs/${CoreHost.PREFS}.xml")

    private var store: ProfileStore? = null
    private val lock = Mutex()
    private val _registry = MutableStateFlow(ProfileRegistry())
    val registry: StateFlow<ProfileRegistry> = _registry.asStateFlow()

    enum class Busy { Copying, Restarting }

    /** Set while a profile is being copied or the app is on its way to a restart: the UI blocks. */
    private val _busy = MutableStateFlow<Busy?>(null)
    val busy: StateFlow<Busy?> = _busy.asStateFlow()

    /** Applies a pending switch or reset; called once per process, before anything reads app data. */
    fun install(dataDir: File) {
        val s = ProfileStore(dataDir)
        store = s
        _registry.value = try {
            s.applyPending()
        } catch (e: Exception) {
            // Whatever is in place runs; the next start tries the swap again.
            Log.e(TAG, "profile swap failed", e)
            runCatching { s.read() }.getOrElse { ProfileRegistry() }
        }
        // What a wipe set aside and copies a killed process left half made: gone, off the start path.
        Thread({ runCatching { s.clearLeftovers() }.onFailure { Log.w(TAG, "clearing leftovers failed", it) } }, "hocket-profiles-gc").start()
    }

    /** False in a process that never ran [install] (tests on a bare Application): nothing is stored. */
    val installed: Boolean get() = store != null

    val live: Profile?
        get() = _registry.value.let { r -> r.live?.let(r::profile) }

    private suspend fun <T> edit(block: (ProfileStore) -> T): T = withContext(Dispatchers.IO) {
        lock.withLock {
            val s = store ?: error("profiles not installed")
            try {
                block(s)
            } finally {
                _registry.value = s.read()
            }
        }
    }

    suspend fun setDeveloperMode(on: Boolean) = edit { it.setDeveloperMode(on) }

    suspend fun rename(id: String, name: String) = edit { it.rename(id, name) }

    suspend fun delete(id: String) = edit { it.delete(id) }

    /** A new, empty profile, switched to at once: the app restarts into first-run setup. */
    suspend fun createAndSwitch(context: Context, name: String) {
        val profile = edit { it.create(name) }
        switchTo(context, profile.id)
    }

    /** Restarts into [id]. */
    suspend fun switchTo(context: Context, id: String) {
        edit { it.select(id) }
        restart(context)
    }

    /**
     * Empties [id]. The running profile is wiped as the app restarts (so this does not return);
     * any other is emptied now.
     */
    suspend fun reset(context: Context, id: String) {
        val running = edit { s -> s.reset(id); id == s.read().live }
        if (running) restart(context)
    }

    /**
     * Copies [sourceId] into a new profile and restarts into the copy. When the source is the running
     * profile, the core is shut down first so its database is copied whole, not mid-write.
     */
    suspend fun duplicateAndSwitch(context: Context, sourceId: String, name: String) {
        _busy.value = Busy.Copying
        try {
            withContext(NonCancellable) {
                edit { s ->
                    if (sourceId == s.read().live) CoreHost.closeForRestart()
                    s.duplicate(sourceId, name, COPY_SKIP).also { s.select(it.id) }
                }
            }
        } catch (e: Exception) {
            // The core may be gone (it was shut down for the copy): start over in the same profile.
            Log.e(TAG, "profile copy failed", e)
        }
        restart(context)
    }

    /**
     * Flushes the core, then ends the process and opens the app again in a new one, where [install]
     * applies whatever the registry now asks for. A full restart rather than recreating the UI: the
     * playback service and the native logger outlive an activity, and both hold the old data open.
     */
    suspend fun restart(context: Context) {
        _busy.value = Busy.Restarting
        val app = context.applicationContext
        // Once the core starts shutting down there is no way back but the restart: nothing may cancel it.
        withContext(NonCancellable) {
            try {
                withContext(Dispatchers.IO) { CoreHost.closeForRestart() }
                app.startActivity(Intent.makeRestartActivityTask(ComponentName(app, MainActivity::class.java)))
            } catch (e: Exception) {
                Log.e(TAG, "restart failed", e)
            }
            exitProcess(0)
        }
    }

    /** Tests: the store over a temporary dir, without a process restart. */
    internal fun installForTests(dataDir: File) {
        store = ProfileStore(dataDir)
        _registry.value = store!!.read()
        _busy.value = null
    }

    /** Tests: back to a process that never installed profiles. */
    internal fun resetForTests() {
        store = null
        _registry.value = ProfileRegistry()
        _busy.value = null
    }
}
