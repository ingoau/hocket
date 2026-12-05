package app.hocket.core

import app.hocket.core.api.Pin
import app.hocket.core.api.PinTarget
import app.hocket.core.api.Playlist
import app.hocket.core.api.Setting
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.builtins.serializer
import kotlinx.serialization.json.Json

/**
 * Playlist folders: a playlist named `Rock/90s/Grunge` is the playlist `Grunge` in the folder `90s`
 * inside the folder `Rock`, when the `library.playlistFolders` setting is on. `\/` is a literal
 * slash in a name rather than a separator. Segments are trimmed and empty ones dropped, so
 * `Rock / 90s` and `Rock//90s` both mean `Rock` › `90s`; a name with no non-empty segment (`/`)
 * stays whole.
 *
 * The same rules as the core's `playlist_folders.rs` and the desktop's `playlist-folders.ts`; keep
 * the three in step.
 */
object PlaylistFolders {
    /** The path of [name]: its folders, outermost first, then the playlist's own name. Never empty. */
    fun segments(name: String): List<String> {
        val out = ArrayList<String>()
        val cur = StringBuilder()
        var i = 0
        while (i < name.length) {
            val c = name[i]
            when {
                c == '\\' && i + 1 < name.length && name[i + 1] == '/' -> { cur.append('/'); i++ }
                c == '/' -> { out += cur.toString(); cur.clear() }
                else -> cur.append(c)
            }
            i++
        }
        out += cur.toString()
        val kept = out.map { it.trim(::isRustWhitespace) }.filter { it.isNotEmpty() }
        return kept.ifEmpty { listOf(name) }
    }

    /**
     * Rust's `char::is_whitespace` (Unicode White_Space), what the core trims segments by. Kotlin's
     * own `trim` differs: it also strips U+001C–U+001F, and keeps U+0085.
     */
    private fun isRustWhitespace(c: Char): Boolean = when (c) {
        in '\u0009'..'\u000D', ' ', '\u0085', '\u00A0', '\u1680', in '\u2000'..'\u200A', '\u2028', '\u2029', '\u202F', '\u205F', '\u3000' -> true
        else -> false
    }

    /**
     * The raw name for a playlist named [name] inside [folder] (the root: empty): each folder's
     * slashes written `\/`, then all joined with `/`. [name] is taken as typed.
     */
    fun nameIn(folder: List<String>, name: String): String = (folder.map { it.replace("/", "\\/") } + name).joinToString("/")

    /** What to call the playlist [name]: its last segment with [folders] on, the whole name off. */
    fun displayName(name: String, folders: Boolean): String = if (folders) segments(name).last() else name

    /** Whether the `library.playlistFolders` setting is on in [settings] (the core's settings by key). */
    fun enabled(settings: Map<String, Setting>): Boolean = settings[SettingKeys.LIBRARY_PLAYLIST_FOLDERS]?.value?.trim() == "true"

    /** A folder's path as one string (a route argument, a media id); [decodePath] reads it back. */
    fun encodePath(path: List<String>): String = Json.encodeToString(PATH, path)

    /** The path [encodePath] wrote; empty (the root) when [text] isn't one. */
    fun decodePath(text: String): List<String> = runCatching { Json.decodeFromString(PATH, text) }.getOrDefault(emptyList())

    private val PATH = ListSerializer(String.serializer())

    /**
     * [items] as a folder tree from their names ([nameOf]): each in the folder its path names, folders
     * with the same path merged. Folders sort by name (ignoring case); items keep their order.
     */
    fun <T> tree(items: List<T>, nameOf: (T) -> String): PlaylistFolder<T> {
        class Node(val name: String, val path: List<String>) {
            val folders = LinkedHashMap<String, Node>()
            val members = ArrayList<T>()
            fun build(): PlaylistFolder<T> = PlaylistFolder(name, path,
                folders.values.sortedWith(compareBy(String.CASE_INSENSITIVE_ORDER) { it.name }).map { it.build() }, members)
        }
        val root = Node("", emptyList())
        for (item in items) {
            var node = root
            for (segment in segments(nameOf(item)).dropLast(1)) node = node.folders.getOrPut(segment) { Node(segment, node.path + segment) }
            node.members += item
        }
        return root.build()
    }

    /** Whether [query] (already lowercased and trimmed) is in [name]'s display name or one of its folders' names. */
    fun matches(name: String, query: String, folders: Boolean): Boolean =
        if (!folders) name.lowercase().contains(query) else segments(name).any { it.lowercase().contains(query) }
}

/**
 * A folder of playlists: [name] is its own (the root's is ""), [path] its segments from the root
 * (empty for the root). [folders] are its subfolders, [items] the playlists directly in it.
 */
data class PlaylistFolder<T>(val name: String, val path: List<String>, val folders: List<PlaylistFolder<T>>, val items: List<T>) {
    /** Playlists in this folder and every folder inside it. */
    val count: Int = items.size + folders.sumOf { it.count }

    /** The folder at [path] below this one; null when there is none. */
    fun find(path: List<String>): PlaylistFolder<T>? =
        path.fold(this as PlaylistFolder<T>?) { folder, segment -> folder?.folders?.firstOrNull { it.name == segment } }

    /** [path], or as much of it as is still here (a folder renamed or emptied meanwhile). */
    fun nearest(path: List<String>): List<String> = path.indices.reversed().map { path.take(it + 1) }.firstOrNull { find(it) != null } ?: emptyList()

    /** Every playlist in this folder and its subfolders. */
    fun all(): List<T> = items + folders.flatMap { it.all() }
}

/**
 * What to call playlists under the `library.playlistFolders` setting ([folders]): their display
 * names, and the folders they sit in. Everywhere a playlist's name is shown goes through one.
 */
data class PlaylistNamer(val folders: Boolean) {
    /** What to show for the playlist named [raw]. */
    fun name(raw: String): String = PlaylistFolders.displayName(raw, folders)
    fun name(p: Playlist): String = name(p.name)

    /** A download pin's label: a playlist pin's holds the raw name (the core has no settings there). */
    fun label(pin: Pin): String = if (pin.target is PinTarget.Playlist) name(pin.label) else pin.label

    /** The folders the playlist named [raw] is in, outermost first; empty at the root or with folders off. */
    fun folder(raw: String): List<String> = if (folders) PlaylistFolders.segments(raw).dropLast(1) else emptyList()
    fun folder(p: Playlist): List<String> = folder(p.name)

    /** The folder path as shown in a flat list ("Rock › 90s"); null at the root or with folders off. */
    fun folderLabel(raw: String): String? = folder(raw).takeIf { it.isNotEmpty() }?.joinToString(FOLDER_SEPARATOR)
    fun folderLabel(p: Playlist): String? = folderLabel(p.name)

    companion object {
        val Off = PlaylistNamer(false)
        const val FOLDER_SEPARATOR = " › "

        /** The namer for the core's settings by key. */
        fun of(settings: Map<String, Setting>) = PlaylistNamer(PlaylistFolders.enabled(settings))
    }
}
