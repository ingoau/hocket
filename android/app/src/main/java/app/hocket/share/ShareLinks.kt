package app.hocket.share

import android.app.SearchManager
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.widget.Toast
import androidx.core.content.FileProvider
import app.hocket.R
import app.hocket.core.Queries
import app.hocket.core.SettingKeys
import app.hocket.core.api.ActionTargetTracksInner
import app.hocket.core.api.ShareLink
import app.hocket.core.api.ActionTarget
import app.hocket.core.api.Query
import app.hocket.core.api.QueryResult
import app.hocket.core.client.CoreClient
import app.hocket.ui.components.MenuKind
import app.hocket.ui.components.MenuSubject
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import java.io.File
import java.net.URLEncoder

/** Which share a menu row runs. */
enum class ShareChoice { Navidrome, SongLink, Genius, File }

/** What Share can offer for this kind of item. */
data class ShareChoices(val navidrome: Boolean, val songLink: Boolean, val file: Boolean) {
    val any: Boolean get() = navidrome || songLink || file
}

/**
 * One song has every option. Songs, albums, artists and playlists, one or several, make
 * Navidrome links (one per item); one album also Squigly. Squigly gets no artist pages from us.
 * Open in Genius is a row of the song menu, not one of these.
 */
fun shareChoices(kind: MenuKind, count: Int = 1): ShareChoices = when (kind) {
    MenuKind.Song -> ShareChoices(navidrome = true, songLink = count <= 1, file = count <= 1)
    MenuKind.Songs -> ShareChoices(navidrome = true, songLink = false, file = false)
    MenuKind.Album -> ShareChoices(navidrome = true, songLink = true, file = false)
    MenuKind.Artist -> ShareChoices(navidrome = true, songLink = false, file = false)
    MenuKind.Playlist -> ShareChoices(navidrome = true, songLink = false, file = false)
    MenuKind.Other -> ShareChoices(navidrome = false, songLink = false, file = false)
}

/** The Genius app's package: Open in Genius searches in it when it's installed. */
const val GENIUS_PACKAGE = "com.genius.android"

/** What the Genius app searches for: `title artist`, unquoted, as you'd type it. Null with no title. */
fun geniusAppQuery(title: String, artist: String?): String? {
    val song = title.trim()
    if (song.isEmpty()) return null
    val who = artist?.trim().orEmpty()
    return if (who.isEmpty()) song else "$song $who"
}

/** Genius search for `"title" "artist"`. Null when there is no title. */
fun geniusSearch(title: String, artist: String?): String? {
    val song = title.trim()
    if (song.isEmpty()) return null
    val who = artist?.trim().orEmpty()
    val q = if (who.isEmpty()) "\"$song\"" else "\"$song\" \"$who\""
    return "https://genius.com/search?q=" + URLEncoder.encode(q, Charsets.UTF_8.name()).replace("+", "%20")
}

/**
 * What the core's songLink query looks up: one song or one album. Squigly takes another
 * service's link, not a search, so the core finds the item on Deezer first.
 */
fun songLinkQuery(subject: MenuSubject, target: ActionTarget): Query? = when (subject.kind) {
    MenuKind.Song -> (subject.trackId ?: (target as? ActionTarget.Tracks)?.data?.tracks?.singleOrNull()?.id)
        ?.takeIf { it.isNotEmpty() }?.let { Queries.songLink(trackId = it) }
    MenuKind.Album -> ((target as? ActionTarget.Albums)?.data?.ids?.singleOrNull() ?: subject.albumId)
        ?.takeIf { it.isNotEmpty() }?.let { Queries.songLink(albumId = it) }
    else -> null
}

/** How several shared links are put together: the synced `share.separator` and `share.labels`. */
data class ShareFormat(val oneLine: Boolean = false, val labels: Boolean = false) {
    companion object {
        /** From the settings' JSON values; unset or unknown is bare links, one per line. */
        fun of(separator: String?, labels: String?) = ShareFormat(
            oneLine = separator?.trim() == "\"space\"",
            labels = labels?.trim() == "true",
        )
    }
}

/** The settings' JSON values for [format]. */
fun ShareFormat.separatorJson(): String = if (oneLine) "\"space\"" else "\"newline\""

/**
 * The links that were made, as [format] says: `Label: link` with labels on (a link the library
 * can't name stays bare), one per line or all on one line separated by spaces.
 */
fun formatShareLinks(links: List<ShareLink>, format: ShareFormat): String = links
    .mapNotNull { l -> l.url?.takeIf { it.isNotBlank() }?.let { url -> if (format.labels && l.label.isNotBlank()) "${l.label.trim()}: $url" else url } }
    .joinToString(if (format.oneLine) " " else "\n")

/** What ShareLinks makes links for: [target], or the menu's song when the target names none (the player's menu). */
fun shareTarget(subject: MenuSubject, target: ActionTarget): ActionTarget {
    if (target != ActionTarget.None) return target
    val ref = subject.trackRef?.takeIf { subject.kind == MenuKind.Song } ?: return target
    return ActionTarget.Tracks(ActionTargetTracksInner(listOf(ref)))
}

/** One share the menu asked for: which, of what. */
data class ShareRequest(val choice: ShareChoice, val subject: MenuSubject, val target: ActionTarget, val wholeAlbums: Boolean = false)

/** Opens the system share sheet for Navidrome links (one per item), a Squigly link, or the audio file. */
object ShareActions {
    suspend fun perform(context: Context, client: CoreClient, request: ShareRequest) {
        when (request.choice) {
            ShareChoice.Navidrome -> {
                val links = links(client, shareTarget(request.subject, request.target), request.wholeAlbums)
                currentCoroutineContext().ensureActive()
                sendLinks(context, links, ShareFormat.of(client.settings.value[SettingKeys.SHARE_SEPARATOR]?.value, client.settings.value[SettingKeys.SHARE_LABELS]?.value))
            }
            ShareChoice.SongLink -> {
                val url = songLinkQuery(request.subject, request.target)
                    ?.let { (client.query(it) as? QueryResult.SongLink)?.data }
                currentCoroutineContext().ensureActive()
                if (url.isNullOrBlank()) toast(context, R.string.toast_share_failed) else sendText(context, url)
            }
            ShareChoice.Genius -> openGenius(context, request.subject)
            ShareChoice.File -> shareFile(context, client, request)
        }
    }

    /** One public Navidrome link per item of [target] (the core's ShareLinks), in order. */
    suspend fun links(client: CoreClient, target: ActionTarget, wholeAlbums: Boolean = false): List<ShareLink> =
        (client.query(Queries.shareLinks(target, wholeAlbums)) as? QueryResult.ShareLinks)?.data.orEmpty()

    /** The share sheet for the links that were made, put together as [format]; a toast when none were. */
    fun sendLinks(context: Context, links: List<ShareLink>, format: ShareFormat) {
        val text = formatShareLinks(links, format)
        if (text.isBlank()) toast(context, R.string.toast_share_failed) else sendText(context, text)
    }

    /**
     * Genius's search for this song; nothing to fetch first. The Genius app, when installed, gets
     * it as a search (its main activity takes ACTION_SEARCH). Otherwise the website, in the
     * browser: the app claims genius.com links but has no page for a search URL.
     */
    fun openGenius(context: Context, subject: MenuSubject) {
        val query = geniusAppQuery(subject.title, subject.artist)
        val url = geniusSearch(subject.title, subject.artist)
        if (query == null || url == null) {
            toast(context, R.string.toast_share_failed)
            return
        }
        val search = Intent(Intent.ACTION_SEARCH).setPackage(GENIUS_PACKAGE).putExtra(SearchManager.QUERY, query)
        if (context !is android.app.Activity) search.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val app = context.packageManager.resolveActivity(search, PackageManager.MATCH_DEFAULT_ONLY) != null
        try {
            if (app) context.startActivity(search) else openInBrowser(context, url)
        } catch (_: ActivityNotFoundException) {
            openInBrowser(context, url)
        }
    }

    /**
     * [url] in the default browser, past any app that claims its domain. With no default (the
     * probe resolves to the chooser, package "android"), the first browser installed.
     */
    private fun openInBrowser(context: Context, url: String) {
        val view = Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE)
        if (context !is android.app.Activity) view.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        // A bare https URL matches no app's links, so what handles it is the browser.
        val probe = Intent(Intent.ACTION_VIEW, Uri.parse("https://")).addCategory(Intent.CATEGORY_BROWSABLE)
        val pm = context.packageManager
        val browser = pm.resolveActivity(probe, PackageManager.MATCH_DEFAULT_ONLY)
            ?.activityInfo?.packageName?.takeIf { it != "android" }
            ?: pm.queryIntentActivities(probe, PackageManager.MATCH_DEFAULT_ONLY)
                .firstNotNullOfOrNull { it.activityInfo?.packageName?.takeIf { p -> p != "android" } }
        try {
            context.startActivity(if (browser != null) Intent(view).setPackage(browser) else view)
        } catch (_: ActivityNotFoundException) {
            if (browser != null) context.startActivity(view) else toast(context, R.string.toast_share_failed)
        }
    }

    fun sendText(context: Context, text: String) {
        val send = Intent(Intent.ACTION_SEND).apply {
            type = "text/plain"
            putExtra(Intent.EXTRA_TEXT, text)
        }
        val chooser = Intent.createChooser(send, context.getString(R.string.action_share))
        if (context !is android.app.Activity) chooser.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        context.startActivity(chooser)
    }

    private suspend fun shareFile(context: Context, client: CoreClient, request: ShareRequest) {
        val trackId = request.subject.trackId
            ?: (request.target as? ActionTarget.Tracks)?.data?.tracks?.singleOrNull()?.id
        val exported = trackId?.let { (client.query(Queries.exportAudio(it)) as? QueryResult.AudioFile)?.data }
        val src = exported?.path?.let(::File)?.takeIf { it.isFile }
        currentCoroutineContext().ensureActive()
        if (exported == null || src == null) {
            toast(context, R.string.toast_share_failed)
            return
        }
        val uri = withContext(Dispatchers.IO) {
            val root = File(context.cacheDir, "shared").apply { mkdirs() }
            val now = System.currentTimeMillis()
            // Same hour as a lyrics card: the other app has read the previous file by then.
            root.listFiles()?.filter { now - it.lastModified() > 60 * 60 * 1000L }?.forEach { it.deleteRecursively() }
            val dir = File(root, now.toString()).apply { mkdirs() }
            val dest = File(dir, exported.fileName.ifBlank { src.name })
            src.copyTo(dest, overwrite = true)
            FileProvider.getUriForFile(context, ShareImages.authority(context), dest)
        }
        val send = Intent(Intent.ACTION_SEND).apply {
            type = exported.contentType.ifBlank { "application/octet-stream" }
            putExtra(Intent.EXTRA_STREAM, uri)
            clipData = ClipData.newRawUri(exported.fileName, uri)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        currentCoroutineContext().ensureActive()
        val chooser = Intent.createChooser(send, context.getString(R.string.action_share))
        if (context !is android.app.Activity) chooser.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        context.startActivity(chooser)
    }

    private fun toast(context: Context, text: Int) {
        Toast.makeText(context, text, Toast.LENGTH_SHORT).show()
    }
}
