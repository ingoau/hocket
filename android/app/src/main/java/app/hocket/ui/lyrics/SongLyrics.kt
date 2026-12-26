package app.hocket.ui.lyrics

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.hocket.R
import app.hocket.core.ArtworkSizes
import app.hocket.core.api.LyricLine
import app.hocket.core.api.Lyrics
import app.hocket.core.api.TrackSummary
import app.hocket.ui.components.Artwork
import app.hocket.ui.components.ClampedText
import app.hocket.ui.components.ProvideDragSelectHost
import app.hocket.ui.components.lazyListDragSelect
import app.hocket.ui.components.segmentColor
import app.hocket.ui.icons.HocketIcons

/** Rows of lyrics on a song's lyrics card. */
private const val PREVIEW_ROWS = 3

/** Whether there is anything to read: some sources answer with no lines, or only blank ones. */
internal fun Lyrics.hasWords(): Boolean = lines.any { it.text.isNotBlank() }

/** How a song's lyrics start: the main voice's first lines, one to a row, for [LyricsPreviewCard]. */
internal fun Lyrics.opening(rows: Int = PREVIEW_ROWS): String {
    val sung = lines.filter { it.text.isNotBlank() }
    return sung.filterNot { it.background }.ifEmpty { sung }.take(rows).joinToString("\n") { it.text.trim() }
}

/**
 * A song's lyrics in its details: a card with their first rows, fading out down to "More". Tapping
 * anywhere on it goes to all of them ([onOpen], [SongLyricsPage]).
 */
@Composable
internal fun LyricsPreviewCard(doc: Lyrics, shape: Shape, onOpen: () -> Unit, modifier: Modifier = Modifier) {
    val opening = remember(doc) { doc.opening() }
    Surface(shape = shape, color = segmentColor(), modifier = modifier.fillMaxWidth()) {
        Column(Modifier.clickable(onClickLabel = stringResource(R.string.about_lyrics_open), onClick = onOpen).padding(horizontal = 16.dp, vertical = 14.dp).testTag("player.about.lyrics")) {
            Text(stringResource(R.string.about_lyrics), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
            ClampedText(opening, PREVIEW_ROWS, Modifier.padding(top = 6.dp), style = MaterialTheme.typography.titleMedium, color = MaterialTheme.colorScheme.onSurface, always = true, fadeDown = true)
        }
    }
}

/**
 * [track]'s lyrics to read, whether or not it is playing: a page of its details' sheet, as tall as
 * the sheet goes. Nothing is timed and nothing plays from here. Holding a line, or holding and
 * dragging across a few, opens the share screen ([LyricsShareDialog]) with them, as in the player.
 *
 * Accessibility: each line is one item with its text and translation, a "background vocal" state on
 * sub-voice lines and "Share lyrics" as its long-click. Tags: `songLyrics`, `songLyrics.back`,
 * `songLyrics.list`, `songLyrics.line.N`.
 */
@Composable
internal fun SongLyricsPage(track: TrackSummary, doc: Lyrics, onBack: () -> Unit, modifier: Modifier = Modifier) {
    var share by remember(doc.trackId) { mutableStateOf<LyricsShareRequest?>(null) }
    Column(modifier.fillMaxSize().testTag("songLyrics")) {
        Row(Modifier.fillMaxWidth().padding(start = 4.dp, end = 16.dp, top = 4.dp, bottom = 12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            IconButton(onClick = onBack, shapes = IconButtonDefaults.shapes(), modifier = Modifier.testTag("songLyrics.back")) { Icon(HocketIcons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.action_back)) }
            Artwork(track.coverArt, ArtworkSizes.THUMB, null, Modifier.size(48.dp), RoundedCornerShape(12.dp))
            Column(Modifier.weight(1f)) {
                // The page's name for a screen reader; the song's title is what shows.
                val name = stringResource(R.string.about_lyrics)
                Text(track.title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { heading(); contentDescription = "$name: ${track.title}" })
                track.artist?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis) }
            }
        }
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        SongLyricsList(doc, onShare = { share = it }, modifier = Modifier.weight(1f))
    }
    share?.let { LyricsShareDialog(doc, track, it, onDismiss = { share = null }) }
}

@Composable
private fun SongLyricsList(doc: Lyrics, onShare: (LyricsShareRequest) -> Unit, modifier: Modifier = Modifier) {
    val view = LocalView.current
    val listState = rememberLazyListState()
    val selection = remember(doc) { LyricsDragSelection() }
    val callbacks = rememberLyricsDragCallbacks(
        doc, selection,
        lineAt = { i -> i.takeIf { it in doc.lines.indices } },
        isPickable = { i -> doc.lines.getOrNull(i)?.text?.isNotBlank() == true },
        onShare = onShare,
    )
    val sides = remember(doc) { doc.agents.associate { it.id to it.side.toInt() } }
    Box(modifier.fillMaxWidth().onGloballyPositioned { selection.list = it }) {
        ProvideDragSelectHost { host ->
            LazyColumn(
                state = listState,
                modifier = Modifier.fillMaxSize().lazyListDragSelect(listState, host, callbacks).testTag("songLyrics.list"),
                contentPadding = PaddingValues(start = 12.dp, end = 12.dp, top = 12.dp, bottom = 32.dp),
            ) {
                itemsIndexed(doc.lines, key = { i, _ -> i }) { i, line ->
                    // A blank line is the pause between two verses.
                    if (line.text.isBlank()) Spacer(Modifier.height(24.dp))
                    else SongLyricLine(
                        i, line, end = line.agent?.let { sides[it] } == 1, selection = selection,
                        onShare = { onShare(LyricsShareRequest(i) { selection.source(view, setOf(i)) }) },
                    )
                }
            }
        }
        LyricsDragBadge(selection, Modifier.align(Alignment.TopCenter).padding(top = 8.dp))
    }
}

/** One line to read: a duet's other voice on the [end] side, background vocals smaller and quieter; a tint while picked to share. */
@Composable
private fun SongLyricLine(index: Int, line: LyricLine, end: Boolean, selection: LyricsDragSelection, onShare: () -> Unit) {
    val picked = index in selection.lines
    val scheme = MaterialTheme.colorScheme
    val tint by animateColorAsState(if (picked) scheme.secondaryContainer else scheme.secondaryContainer.copy(alpha = 0f), tween(PICK_MS), label = "lyricPicked")
    val ink by animateColorAsState(if (picked) scheme.onSecondaryContainer else if (line.background) scheme.onSurfaceVariant else scheme.onSurface, tween(PICK_MS), label = "lyricInk")
    val shareLabel = stringResource(R.string.lyrics_share)
    val background = stringResource(R.string.lyrics_state_background)
    DisposableEffect(index, selection) { onDispose { selection.place(index, null) } }
    Column(
        Modifier.fillMaxWidth()
            .background(tint, RoundedCornerShape(12.dp))
            .semantics(mergeDescendants = true) {
                if (line.background) stateDescription = background
                if (selection.active) selected = picked
                onLongClick(shareLabel) { onShare(); true }
            }
            .testTag("songLyrics.line.$index")
            .padding(horizontal = 12.dp, vertical = 6.dp)
            .onGloballyPositioned { selection.place(index, it) },
        horizontalAlignment = if (end) Alignment.End else Alignment.Start,
    ) {
        val style = if (line.background) MaterialTheme.typography.titleMedium else MaterialTheme.typography.titleLarge
        val align = if (end) TextAlign.End else TextAlign.Start
        Text(line.text.trim(), style = style.copy(lineBreak = LineBreak.Heading), fontWeight = FontWeight.SemiBold, color = ink, textAlign = align)
        line.translation?.takeIf { it.isNotBlank() }?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = if (picked) ink else scheme.onSurfaceVariant, textAlign = align, modifier = Modifier.padding(top = 2.dp)) }
    }
}

private const val PICK_MS = 120
