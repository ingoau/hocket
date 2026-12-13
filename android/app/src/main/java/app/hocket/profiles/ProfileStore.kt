package app.hocket.profiles

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import java.io.File
import java.io.IOException
import java.util.UUID

/** One developer profile: a whole separate set of app data (library, logins, settings, caches). */
@Serializable
data class Profile(val id: String, val name: String)

/**
 * The registry, kept in [ProfileStore.REGISTRY] beside (never inside) the data it swaps.
 *
 * [live] is the profile whose data is in place in the app's data dir, or null halfway through a swap
 * (the old profile's data stashed, the new one's not all moved in yet). [target] is the profile the
 * next start runs. [wipeLive] empties the data in place at the next start (a reset of the running
 * profile). [developerMode] is global across profiles; null until first set (see [DeveloperProfiles]).
 */
@Serializable
data class ProfileRegistry(
    val profiles: List<Profile> = listOf(Profile(ProfileStore.DEFAULT_ID, ProfileStore.DEFAULT_NAME)),
    val live: String? = ProfileStore.DEFAULT_ID,
    val target: String = ProfileStore.DEFAULT_ID,
    val wipeLive: Boolean = false,
    val developerMode: Boolean? = null,
) {
    fun profile(id: String): Profile? = profiles.firstOrNull { it.id == id }
}

/**
 * Developer profiles by swapping whole data sets on disk: each profile is everything the app keeps in
 * its data dir (`files/`, `shared_prefs/`, `cache/`, `databases/`, WebView data, ...). The running
 * profile's data sits where the app expects it; every other profile's is stashed under
 * `<dataDir>/[DIR]/<id>/`. Nothing in the app knows about profiles: a switch moves the old profile's
 * entries out and the new one's in, at [applyPending] early in process start, before anything opens
 * a file. Moves are renames on one filesystem, so a switch costs the same with gigabytes of downloads.
 *
 * Every step is resumable: [applyPending] after a crash at any point ends with exactly one profile's
 * data in place and none lost. Not thread-safe; [DeveloperProfiles] serialises callers.
 */
class ProfileStore(private val dataDir: File) {
    val root = File(dataDir, DIR)
    private val registryFile = File(root, REGISTRY)

    fun read(): ProfileRegistry {
        val parsed = if (!registryFile.exists()) null else try {
            json.decodeFromString(ProfileRegistry.serializer(), registryFile.readText())
        } catch (e: Exception) {
            null
        }
        return parsed?.let(::sanitize) ?: recovered()
    }

    /**
     * No registry, or one that cannot be read: rebuilt from the stashes on disk (named by id). When
     * the default is among them, what is in place belongs to another profile, which comes back as
     * one of its own rather than being taken for the default.
     */
    private fun recovered(): ProfileRegistry {
        val stashes = root.listFiles().orEmpty().filter { it.isDirectory && !it.name.contains('.') }.map { it.name }
        if (stashes.isEmpty()) return ProfileRegistry()
        val live = if (DEFAULT_ID in stashes) RECOVERED_ID else DEFAULT_ID
        val profiles = listOf(Profile(DEFAULT_ID, DEFAULT_NAME)) +
            stashes.filter { it != DEFAULT_ID }.map { Profile(it, RECOVERED_NAME) } +
            listOfNotNull(Profile(live, RECOVERED_NAME).takeIf { live != DEFAULT_ID })
        return ProfileRegistry(profiles = profiles, live = live, target = live)
    }

    private fun sanitize(r: ProfileRegistry): ProfileRegistry {
        val profiles = if (r.profiles.any { it.id == DEFAULT_ID }) r.profiles else listOf(Profile(DEFAULT_ID, DEFAULT_NAME)) + r.profiles
        val target = if (profiles.any { it.id == r.target }) r.target else DEFAULT_ID
        return r.copy(profiles = profiles, target = target)
    }

    /** Written whole and synced, then renamed over the old one: never a moment without a registry. */
    fun write(registry: ProfileRegistry) {
        root.mkdirs()
        val tmp = File(root, "$REGISTRY.tmp")
        java.io.FileOutputStream(tmp).use { out ->
            out.write(json.encodeToString(ProfileRegistry.serializer(), registry).toByteArray())
            out.fd.sync()
        }
        if (!tmp.renameTo(registryFile)) throw IOException("could not write $registryFile")
    }

    fun stash(id: String): File = File(root, id)

    /** The entries of the data dir that belong to a profile: everything but the runtime's and ours. */
    private fun liveEntries(): List<File> = dataDir.listFiles().orEmpty().filter { it.name !in KEEP }

    /**
     * Brings the data in place in line with the registry: wipes it if asked, then swaps in [target]
     * if another profile is live. Runs at process start, before anything opens the data; cheap when
     * there is nothing to do (one small file read). Returns the registry as it now stands.
     */
    fun applyPending(): ProfileRegistry {
        var r = read()
        if (!registryFile.exists() && root.exists()) write(r)
        if (r.wipeLive && r.live != null) {
            // Set aside (renames, so the start is not held up by deleting downloads); [clearLeftovers] deletes it.
            val trash = File(root, "$TRASH${System.currentTimeMillis()}").apply { mkdirs() }
            liveEntries().forEach { entry -> move(entry, File(trash, entry.name)) }
            r = r.copy(wipeLive = false)
            write(r)
        }
        val live = r.live
        if (live == r.target) return r
        if (live != null) {
            // 1. Stash what is in place. A stash dir left from an earlier half-finished step holds
            // only entries of this same profile, so moving the rest in beside them is safe.
            val stash = stash(live).apply { mkdirs() }
            liveEntries().forEach { entry ->
                val dest = File(stash, entry.name)
                // Never merge two sets of data: a resumed step 1 only ever finds names not yet moved,
                // or an empty dir the runtime made again meanwhile.
                if (!dest.exists()) move(entry, dest)
                else if (entry.isDirectory && entry.list().isNullOrEmpty()) entry.delete()
                else throw IOException("$dest is already stashed")
            }
            r = r.copy(live = null, wipeLive = false)
            write(r)
        }
        // 2. Nothing is in place now except entries already moved in from the target: move the rest.
        val from = stash(r.target)
        from.listFiles().orEmpty().forEach { entry ->
            val dest = File(dataDir, entry.name)
            if (dest.exists()) dest.deleteRecursively()
            move(entry, dest)
        }
        from.deleteRecursively()
        r = r.copy(live = r.target)
        write(r)
        return r
    }

    private fun move(from: File, to: File) {
        if (!from.renameTo(to)) throw IOException("could not move $from to $to")
    }

    /**
     * Deletes what a reset set aside and copies a killed process left half made. Slow with big
     * downloads: off the main thread, after start.
     */
    fun clearLeftovers() {
        root.listFiles().orEmpty()
            .filter { it.isDirectory && (it.name.startsWith(TRASH) || it.name.endsWith(".tmp")) }
            .forEach { it.deleteRecursively() }
    }

    fun create(name: String): Profile {
        val profile = Profile(newId(), name.trim().ifEmpty { DEFAULT_NAME })
        val r = read()
        write(r.copy(profiles = r.profiles + profile))
        return profile
    }

    fun rename(id: String, name: String) {
        val trimmed = name.trim()
        if (trimmed.isEmpty()) return
        val r = read()
        write(r.copy(profiles = r.profiles.map { if (it.id == id) it.copy(name = trimmed) else it }))
    }

    /** Makes [id] the profile the next start runs; the swap itself happens then. */
    fun select(id: String) {
        val r = read()
        require(r.profile(id) != null) { "no profile $id" }
        write(r.copy(target = id))
    }

    /**
     * Deletes a profile's data. Not the default, and not the one in place (switch away first). If it
     * was the next start's target, the next start stays on what is live.
     */
    fun delete(id: String) {
        val r = read()
        require(id != DEFAULT_ID) { "the default profile cannot be deleted" }
        require(id != r.live) { "the running profile cannot be deleted" }
        write(r.copy(profiles = r.profiles.filterNot { it.id == id }, target = if (r.target == id) r.live ?: DEFAULT_ID else r.target))
        stash(id).deleteRecursively()
    }

    /**
     * Empties a profile, as a fresh install would start. A stashed profile's data goes now; the live
     * one's at the next start ([applyPending]), since it is in use.
     */
    fun reset(id: String) {
        val r = read()
        if (id == r.live) write(r.copy(wipeLive = true)) else stash(id).deleteRecursively()
    }

    /**
     * Copies [sourceId]'s data into a new profile named [name]. The source must not be in use while
     * this runs if it is live (the caller shuts the core down first). [skip] names entries (relative
     * paths, such as `cache` or `shared_prefs/x.xml`) left out of the copy. The copy is built under a
     * temporary name and renamed into place, so a failed copy leaves no half profile behind.
     */
    fun duplicate(sourceId: String, name: String, skip: Set<String> = emptySet()): Profile {
        val r = read()
        val source = r.profile(sourceId) ?: throw IllegalArgumentException("no profile $sourceId")
        val profile = Profile(newId(), name.trim().ifEmpty { source.name })
        val tmp = File(root, "${profile.id}.tmp").apply { deleteRecursively(); mkdirs() }
        try {
            val entries = if (sourceId == r.live) liveEntries() else stash(sourceId).listFiles().orEmpty().toList()
            entries.forEach { entry -> copyTree(entry, File(tmp, entry.name), entry.name, skip) }
            if (!tmp.renameTo(stash(profile.id))) throw IOException("could not place the copy")
        } catch (e: Exception) {
            tmp.deleteRecursively()
            throw e
        }
        write(read().let { it.copy(profiles = it.profiles + profile) })
        return profile
    }

    private fun copyTree(from: File, to: File, path: String, skip: Set<String>) {
        if (path in skip) return
        if (from.isDirectory) {
            to.mkdirs()
            from.listFiles().orEmpty().forEach { copyTree(it, File(to, it.name), "$path/${it.name}", skip) }
        } else if (from.isFile) {
            from.copyTo(to, overwrite = true)
        }
    }

    fun setDeveloperMode(on: Boolean) {
        write(read().copy(developerMode = on))
    }

    private fun newId(): String = UUID.randomUUID().toString().replace("-", "").take(12)

    companion object {
        const val DIR = "hocket-profiles"
        const val REGISTRY = "profiles.json"
        const val DEFAULT_ID = "default"
        const val DEFAULT_NAME = "Default"
        const val RECOVERED_ID = "recovered"
        const val RECOVERED_NAME = "Recovered"
        private const val TRASH = ".trash-"

        /** Data dir entries that are not a profile's: the runtime's own, and the profiles themselves. */
        val KEEP = setOf(DIR, "code_cache", "lib", "app_textures")

        private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }
    }
}
