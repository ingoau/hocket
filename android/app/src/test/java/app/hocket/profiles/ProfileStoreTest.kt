package app.hocket.profiles

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class ProfileStoreTest {
    @get:Rule val tmp = TemporaryFolder()

    private fun dataDir(): File = tmp.newFolder("data").apply {
        File(this, "files/hocket").mkdirs()
        File(this, "files/hocket/db.sqlite").writeText("default-db")
        File(this, "shared_prefs").mkdirs()
        File(this, "shared_prefs/hocket-core.xml").writeText("default-device")
        File(this, "shared_prefs/hocket-credentials.xml").writeText("default-login")
        File(this, "cache/stream").mkdirs()
        File(this, "cache/stream/chunk").writeText("audio")
        File(this, "code_cache").mkdirs()
        File(this, "code_cache/runtime").writeText("runtime")
    }

    private fun File.text(path: String): String? = File(this, path).takeIf { it.isFile }?.readText()

    @Test
    fun `a fresh install has only the default profile, live, and nothing to do`() {
        val data = dataDir()
        val r = ProfileStore(data).applyPending()
        assertEquals(listOf(ProfileStore.DEFAULT_ID), r.profiles.map { it.id })
        assertEquals(ProfileStore.DEFAULT_ID, r.live)
        assertEquals("default-db", data.text("files/hocket/db.sqlite"))
        assertNull(r.developerMode)
    }

    @Test
    fun `switching stashes the running profile and starts the new one empty, keeping the runtime's own dirs`() {
        val data = dataDir()
        val store = ProfileStore(data)
        val test = store.create("Test")
        store.select(test.id)
        val r = store.applyPending()
        assertEquals(test.id, r.live)
        assertNull(data.text("files/hocket/db.sqlite"))
        assertNull(data.text("shared_prefs/hocket-credentials.xml"))
        assertEquals("runtime", data.text("code_cache/runtime"))
        assertEquals("default-db", store.stash(ProfileStore.DEFAULT_ID).text("files/hocket/db.sqlite"))

        // The new profile writes its own data, then switches back: each comes back as it was.
        File(data, "files/hocket").mkdirs()
        File(data, "files/hocket/db.sqlite").writeText("test-db")
        store.select(ProfileStore.DEFAULT_ID)
        store.applyPending()
        assertEquals("default-db", data.text("files/hocket/db.sqlite"))
        assertEquals("default-login", data.text("shared_prefs/hocket-credentials.xml"))
        assertEquals("audio", data.text("cache/stream/chunk"))
        assertFalse(store.stash(ProfileStore.DEFAULT_ID).exists())
        assertEquals("test-db", store.stash(test.id).text("files/hocket/db.sqlite"))
    }

    @Test
    fun `a swap interrupted after stashing resumes without mixing the profiles`() {
        val data = dataDir()
        val store = ProfileStore(data)
        val test = store.create("Test")
        store.select(test.id)
        store.applyPending()
        File(data, "files").mkdirs()
        File(data, "files/test.txt").writeText("test")
        File(data, "shared_prefs").mkdirs()
        File(data, "shared_prefs/p.xml").writeText("test-prefs")
        store.select(ProfileStore.DEFAULT_ID)
        // Crash after step 1 (the test profile stashed, live = null) and part of step 2: `files`
        // came back, `shared_prefs` and `cache` did not.
        val stash = store.stash(test.id).apply { mkdirs() }
        File(data, "files").renameTo(File(stash, "files"))
        File(data, "shared_prefs").renameTo(File(stash, "shared_prefs"))
        store.write(store.read().copy(live = null))
        File(store.stash(ProfileStore.DEFAULT_ID), "files").renameTo(File(data, "files"))
        // Something the runtime made meanwhile is replaced by the stashed entry of the same name.
        File(data, "cache").mkdirs()

        val r = store.applyPending()
        assertEquals(ProfileStore.DEFAULT_ID, r.live)
        assertEquals("default-db", data.text("files/hocket/db.sqlite"))
        assertEquals("default-login", data.text("shared_prefs/hocket-credentials.xml"))
        assertEquals("audio", data.text("cache/stream/chunk"))
        assertEquals("test", store.stash(test.id).text("files/test.txt"))
        assertEquals("test-prefs", store.stash(test.id).text("shared_prefs/p.xml"))
    }

    @Test
    fun `a swap interrupted while stashing finishes stashing first`() {
        val data = dataDir()
        val store = ProfileStore(data)
        val test = store.create("Test")
        store.select(test.id)
        // Crash in step 1: `files` already stashed, the rest still in place, live still the default.
        val stash = store.stash(ProfileStore.DEFAULT_ID).apply { mkdirs() }
        File(data, "files").renameTo(File(stash, "files"))
        store.applyPending()
        assertNull(data.text("shared_prefs/hocket-credentials.xml"))
        assertEquals("default-db", stash.text("files/hocket/db.sqlite"))
        assertEquals("default-login", stash.text("shared_prefs/hocket-credentials.xml"))
    }

    @Test
    fun `resetting the running profile wipes it at the next start, and only it`() {
        val data = dataDir()
        val store = ProfileStore(data)
        val test = store.create("Test")
        store.select(test.id)
        store.applyPending()
        File(data, "files").mkdirs()
        File(data, "files/x").writeText("x")
        store.reset(test.id)
        assertEquals("x", data.text("files/x"))
        val r = store.applyPending()
        assertFalse(r.wipeLive)
        assertNull(data.text("files/x"))
        assertEquals("runtime", data.text("code_cache/runtime"))
        assertEquals("default-db", store.stash(ProfileStore.DEFAULT_ID).text("files/hocket/db.sqlite"))
    }

    @Test
    fun `resetting a stashed profile empties it now`() {
        val data = dataDir()
        val store = ProfileStore(data)
        val test = store.create("Test")
        store.select(test.id)
        store.applyPending()
        store.reset(ProfileStore.DEFAULT_ID)
        assertFalse(store.stash(ProfileStore.DEFAULT_ID).exists())
        store.select(ProfileStore.DEFAULT_ID)
        store.applyPending()
        assertNull(data.text("files/hocket/db.sqlite"))
    }

    @Test
    fun `duplicating the running profile copies its data but not what is skipped`() {
        val data = dataDir()
        val store = ProfileStore(data)
        val copy = store.duplicate(ProfileStore.DEFAULT_ID, "Copy", DeveloperProfiles.COPY_SKIP)
        assertEquals("Copy", store.read().profile(copy.id)?.name)
        val stash = store.stash(copy.id)
        assertEquals("default-db", stash.text("files/hocket/db.sqlite"))
        assertEquals("default-login", stash.text("shared_prefs/hocket-credentials.xml"))
        assertNull(stash.text("shared_prefs/hocket-core.xml"))
        assertFalse(File(stash, "cache").exists())
        assertFalse(File(stash, "code_cache").exists())
        assertFalse(File(stash, ProfileStore.DIR).exists())
        // The original is untouched, and a change to the copy stays in the copy.
        store.select(copy.id)
        store.applyPending()
        File(data, "files/hocket/db.sqlite").writeText("broken")
        assertEquals("default-db", store.stash(ProfileStore.DEFAULT_ID).text("files/hocket/db.sqlite"))
    }

    @Test
    fun `duplicating a stashed profile copies its stash`() {
        val data = dataDir()
        val store = ProfileStore(data)
        val test = store.create("Test")
        store.select(test.id)
        store.applyPending()
        val copy = store.duplicate(ProfileStore.DEFAULT_ID, "", DeveloperProfiles.COPY_SKIP)
        assertEquals(ProfileStore.DEFAULT_NAME, store.read().profile(copy.id)?.name)
        assertEquals("default-db", store.stash(copy.id).text("files/hocket/db.sqlite"))
        assertEquals("default-db", store.stash(ProfileStore.DEFAULT_ID).text("files/hocket/db.sqlite"))
        assertFalse(File(store.root, "${copy.id}.tmp").exists())
    }

    @Test
    fun `deleting removes a stashed profile, but never the default or the running one`() {
        val data = dataDir()
        val store = ProfileStore(data)
        val a = store.create("A")
        val b = store.create("B")
        store.select(a.id)
        store.applyPending()
        File(store.stash(b.id), "files").mkdirs()
        store.select(b.id)
        store.delete(b.id)
        val r = store.read()
        assertEquals(listOf(ProfileStore.DEFAULT_ID, a.id), r.profiles.map { it.id })
        assertEquals(a.id, r.target)
        assertFalse(store.stash(b.id).exists())
        assertTrue(runCatching { store.delete(ProfileStore.DEFAULT_ID) }.isFailure)
        assertTrue(runCatching { store.delete(a.id) }.isFailure)
    }

    @Test
    fun `rename, developer mode and a broken registry`() {
        val data = dataDir()
        val store = ProfileStore(data)
        val a = store.create("A")
        store.rename(a.id, "  Renamed ")
        store.rename(a.id, "   ")
        store.setDeveloperMode(true)
        val r = store.read()
        assertEquals("Renamed", r.profile(a.id)?.name)
        assertEquals(true, r.developerMode)
        File(store.root, ProfileStore.REGISTRY).writeText("{not json")
        val broken = store.applyPending()
        assertEquals(ProfileStore.DEFAULT_ID, broken.live)
        assertEquals("default-db", data.text("files/hocket/db.sqlite"))
    }

    @Test
    fun `a lost registry while another profile runs never takes it for the default`() {
        val data = dataDir()
        val store = ProfileStore(data)
        val test = store.create("Test")
        store.select(test.id)
        store.applyPending()
        File(data, "files").mkdirs()
        File(data, "files/test.txt").writeText("test")
        File(store.root, ProfileStore.REGISTRY).delete()
        val r = store.applyPending()
        assertEquals(ProfileStore.RECOVERED_ID, r.live)
        assertTrue(r.profiles.any { it.id == ProfileStore.RECOVERED_ID })
        // Switching back to the default stashes the recovered data on its own, untouched.
        store.select(ProfileStore.DEFAULT_ID)
        store.applyPending()
        assertEquals("default-db", data.text("files/hocket/db.sqlite"))
        assertEquals("test", store.stash(ProfileStore.RECOVERED_ID).text("files/test.txt"))
        assertNull(store.stash(ProfileStore.DEFAULT_ID).text("files/hocket/db.sqlite"))
    }

    @Test
    fun `a wipe is set aside at start and deleted later, with half-made copies`() {
        val data = dataDir()
        val store = ProfileStore(data)
        store.reset(ProfileStore.DEFAULT_ID)
        File(store.root, "abc.tmp/files").mkdirs()
        store.applyPending()
        assertNull(data.text("files/hocket/db.sqlite"))
        assertTrue(store.root.listFiles()!!.any { it.name.startsWith(".trash-") })
        store.clearLeftovers()
        assertEquals(listOf(ProfileStore.REGISTRY), store.root.list()!!.toList())
    }
}
