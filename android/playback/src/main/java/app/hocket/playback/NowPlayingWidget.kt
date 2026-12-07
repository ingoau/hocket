package app.hocket.playback

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.util.Log
import android.view.KeyEvent
import android.view.View
import android.widget.RemoteViews
import androidx.core.content.ContextCompat
import app.hocket.core.Commands
import app.hocket.core.api.MediaSessionAction
import app.hocket.core.api.MediaSessionState
import java.io.File
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

/**
 * What the home-screen widget shows: the session's track and, while another Connect device plays it,
 * that device. Kept in SharedPreferences (excluded from backups) so a widget placed or redrawn while
 * the service is stopped shows the last state instead of a blank; it is also how a stopped service's
 * media key path knows whether there is anything to resume ([HocketMediaButtonReceiver]).
 */
data class WidgetState(
    val title: String? = null,
    val artist: String? = null,
    val artworkPath: String? = null,
    val playing: Boolean = false,
    /** The Connect device playing the session when it is not this one. */
    val remoteDevice: String? = null,
) {
    val hasTrack: Boolean get() = title != null

    companion object {
        const val PREFS = "hocket-widget"

        fun of(state: MediaSessionState, remoteDevice: String?): WidgetState {
            val meta = state.metadata ?: return WidgetState()
            return WidgetState(meta.title, meta.artist, meta.artworkPath, state.isPlaying, remoteDevice)
        }

        fun load(context: Context): WidgetState {
            val p = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            return WidgetState(p.getString("title", null), p.getString("artist", null), p.getString("artwork", null), p.getBoolean("playing", false), p.getString("device", null))
        }
    }

    fun save(context: Context) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
            .putString("title", title).putString("artist", artist).putString("artwork", artworkPath)
            .putBoolean("playing", playing).putString("device", remoteDevice)
            .apply()
    }
}

/**
 * The now-playing home-screen widget: cover, title, artist, the Connect device playing it (when it is
 * not this one), and previous / play-pause / next. Tapping it opens the app.
 *
 * [PlaybackService] pushes every change through [update]; the provider itself only redraws the stored
 * state when the launcher asks. Covers are decoded, and views built and sent, on one background
 * thread ([worker]), in the order the changes came: never on the main thread. Buttons go to [WidgetActionReceiver] (not exported), which forwards
 * them to the running core, or starts the service for a play while it is stopped.
 */
class NowPlayingWidget : AppWidgetProvider() {
    companion object {
        private const val TAG = "NowPlayingWidget"
        /** Covers are decoded down to about this size: a widget bitmap travels over binder. */
        private const val ART_PX = 256
        @Volatile private var last: WidgetState? = null
        /** Cached presence of placed widgets; avoids Binder getAppWidgetIds + redraw when 0 widgets are placed. */
        @Volatile private var hasWidgets: Boolean? = null
        /** Generation bumped on lifecycle callbacks so a stale worker `draw()` cannot overwrite a newer `onEnabled`/`onUpdate`. */
        private val widgetGen = java.util.concurrent.atomic.AtomicLong(0L)
        /** What the placed widgets last received in full (or merged since); null when unknown. [worker] only. */
        @Volatile private var drawn: WidgetState? = null
        /** The last cover decoded, by path: play/pause and device changes do not read it again. */
        @Volatile private var art: Pair<String, Bitmap?>? = null

        /** Where widget updates are drawn: one at a time, in order, off the main thread. */
        private val worker: ExecutorService = Executors.newSingleThreadExecutor { r -> Thread(r, "hocket-widget").apply { isDaemon = true } }

        /**
         * Stores [state] and redraws every placed widget when it changed. Main thread; the drawing
         * happens on [worker]. A change of play state alone is a partial update (the button): the
         * cover is neither decoded again nor sent over binder again.
         */
        fun update(context: Context, state: WidgetState) {
            if (state == last) return
            last = state
            // Always persist state so `HocketMediaButtonReceiver` can resume Bluetooth/headset
            // playback even when no home-screen widget is placed; only skip the Binder IPC and
            // RemoteViews bitmap work when we know 0 widgets are placed.
            state.save(context)
            if (hasWidgets == false) return
            val app = context.applicationContext
            val gen = widgetGen.get()
            worker.execute { draw(app, state, gen) }
        }

        private fun draw(context: Context, state: WidgetState, gen: Long) {
            val manager = AppWidgetManager.getInstance(context) ?: return
            val ids = manager.getAppWidgetIds(ComponentName(context, NowPlayingWidget::class.java))
            if (ids.isEmpty()) {
                if (widgetGen.get() == gen) hasWidgets = false
                drawn = null
                return
            }
            if (widgetGen.get() == gen) hasWidgets = true
            val next = shown(state)
            val before = drawn
            drawn = null
            runCatching {
                if (before != null && before.copy(playing = next.playing) == next) manager.partiallyUpdateAppWidget(ids, playButton(context, next))
                else manager.updateAppWidget(ids, views(context, next))
                drawn = next
            }.onFailure { Log.w(TAG, "widget update failed: ${it.message}") }
        }

        /** Just the play / pause button for [state] (a partial update). */
        internal fun playButton(context: Context, state: WidgetState): RemoteViews = RemoteViews(context.packageName, R.layout.widget_now_playing).apply {
            setPlayButton(context, state, openIntent(context))
        }

        private fun RemoteViews.setPlayButton(context: Context, state: WidgetState, open: PendingIntent?) {
            setImageViewResource(R.id.widget_play, if (state.playing) R.drawable.widget_pause else R.drawable.widget_play)
            setContentDescription(R.id.widget_play, context.getString(if (state.playing) R.string.widget_pause else R.string.widget_play))
            // Nothing loaded: play has nothing to resume, so it opens the app instead.
            val play = if (state.hasTrack) WidgetActionReceiver.intent(context, WidgetActionReceiver.ACTION_PLAY_PAUSE) else open
            play?.let { setOnClickPendingIntent(R.id.widget_play, it) }
        }

        private fun openIntent(context: Context): PendingIntent? = context.packageManager.getLaunchIntentForPackage(context.packageName)?.let { launch ->
            PendingIntent.getActivity(context, 0, launch, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        }

        /** [decode] of [path], remembered for the last path asked for. Not on the main thread: it may read the file. */
        internal fun cover(path: String): Bitmap? {
            art?.let { (p, bitmap) -> if (p == path && bitmap?.isRecycled != true) return bitmap }
            return decode(path).also { art = path to it }
        }

        /**
         * What to draw from [stored] given whether the service runs: a stopped service plays
         * nothing, whatever was saved (the process can die without `onDestroy`: a reboot, an update,
         * the low-memory killer).
         */
        fun shown(stored: WidgetState, running: Boolean = CoreHost.current != null): WidgetState = if (running) stored else stored.copy(playing = false, remoteDevice = null)

        fun views(context: Context, state: WidgetState): RemoteViews = RemoteViews(context.packageName, R.layout.widget_now_playing).apply {
            setTextViewText(R.id.widget_title, state.title ?: context.getString(R.string.widget_nothing_playing))
            setTextViewText(R.id.widget_artist, state.artist.orEmpty())
            setViewVisibility(R.id.widget_artist, if (state.artist.isNullOrBlank()) View.GONE else View.VISIBLE)
            val device = when {
                !state.hasTrack -> null
                state.remoteDevice != null -> context.getString(R.string.widget_playing_on, state.remoteDevice)
                else -> context.getString(R.string.widget_this_device)
            }
            setTextViewText(R.id.widget_device, device.orEmpty())
            setViewVisibility(R.id.widget_device, if (device == null) View.GONE else View.VISIBLE)
            val art = state.artworkPath?.let(::cover)
            if (art != null) setImageViewBitmap(R.id.widget_art, art) else setImageViewResource(R.id.widget_art, R.drawable.widget_art_placeholder)
            setOnClickPendingIntent(R.id.widget_next, WidgetActionReceiver.intent(context, WidgetActionReceiver.ACTION_NEXT))
            setOnClickPendingIntent(R.id.widget_previous, WidgetActionReceiver.intent(context, WidgetActionReceiver.ACTION_PREVIOUS))
            val buttons = if (state.hasTrack) View.VISIBLE else View.GONE
            setViewVisibility(R.id.widget_next, buttons)
            setViewVisibility(R.id.widget_previous, buttons)
            val open = openIntent(context)
            open?.let { setOnClickPendingIntent(R.id.widget_root, it) }
            setPlayButton(context, state, open)
        }

        /** The cached cover at [path], at most [ART_PX] on its longer side; null when it is gone. */
        internal fun decode(path: String): Bitmap? = runCatching {
            val file = File(path.removePrefix("file://")).takeIf { it.isFile } ?: return null
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(file.path, bounds)
            var sample = 1
            while (bounds.outWidth / (sample * 2) >= ART_PX && bounds.outHeight / (sample * 2) >= ART_PX) sample *= 2
            val sampled = BitmapFactory.decodeFile(file.path, BitmapFactory.Options().apply { inSampleSize = sample }) ?: return null
            val longer = maxOf(sampled.width, sampled.height)
            if (longer <= ART_PX) sampled
            else Bitmap.createScaledBitmap(sampled, sampled.width * ART_PX / longer, sampled.height * ART_PX / longer, true).also { if (it !== sampled) sampled.recycle() }
        }.getOrNull()
    }

    override fun onEnabled(context: Context) {
        widgetGen.incrementAndGet()
        hasWidgets = true
        super.onEnabled(context)
    }

    override fun onDisabled(context: Context) {
        widgetGen.incrementAndGet()
        hasWidgets = false
        drawn = null
        super.onDisabled(context)
    }

    override fun onUpdate(context: Context, appWidgetManager: AppWidgetManager, appWidgetIds: IntArray) {
        widgetGen.incrementAndGet()
        val present = appWidgetIds.isNotEmpty()
        hasWidgets = present
        val app = context.applicationContext
        // The cover is decoded on the worker, after any update already queued there.
        val pending = goAsync()
        worker.execute {
            try {
                if (present) hasWidgets = true
                // A newly placed widget may be all the launcher has drawn: the next change is a full update.
                drawn = null
                val current = last ?: WidgetState.load(app)
                runCatching { appWidgetManager.updateAppWidget(appWidgetIds, views(app, shown(current))) }
                    .onFailure { Log.w(TAG, "widget redraw failed: ${it.message}") }
            } finally {
                pending.finish()
            }
        }
    }
}

/**
 * The widget's buttons. Not exported: only the widget's own PendingIntents reach it. With the
 * service running, the press is the matching session command to the core (which forwards it when
 * another device plays). With it stopped, only play means anything: the service is started with a
 * play key, as Media3's `MediaButtonReceiver` would, and resumes through playback resumption. A
 * widget press lets the app start a foreground service from the background.
 */
class WidgetActionReceiver : BroadcastReceiver() {
    companion object {
        private const val TAG = "WidgetActionReceiver"
        const val ACTION_PLAY_PAUSE = "app.hocket.playback.widget.PLAY_PAUSE"
        const val ACTION_NEXT = "app.hocket.playback.widget.NEXT"
        const val ACTION_PREVIOUS = "app.hocket.playback.widget.PREVIOUS"

        fun intent(context: Context, action: String): PendingIntent =
            PendingIntent.getBroadcast(context, action.hashCode(), Intent(context, WidgetActionReceiver::class.java).setAction(action), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)

        /**
         * The session command for [action] given the widget's [state] and whether the service is
         * [running]; null when there is none. A stopped service plays nothing, whatever was saved.
         */
        fun command(action: String?, state: WidgetState, running: Boolean): MediaSessionAction? = when (action) {
            ACTION_PLAY_PAUSE -> if (running && state.playing) MediaSessionAction.Pause else MediaSessionAction.Play
            ACTION_NEXT -> MediaSessionAction.Next
            ACTION_PREVIOUS -> MediaSessionAction.Previous
            else -> null
        }
    }

    override fun onReceive(context: Context, intent: Intent) {
        val state = WidgetState.load(context)
        val core = CoreHost.current
        val action = command(intent.action, state, running = core != null) ?: return
        if (core != null) {
            core.dispatch(Commands.mediaSessionCommand(action))
            return
        }
        // Stopped: only a play with something to resume starts the service (it then holds the
        // foreground until playback does: ForegroundHold).
        if (action != MediaSessionAction.Play || !state.hasTrack) return
        val start = Intent(Intent.ACTION_MEDIA_BUTTON)
            .setClass(context, PlaybackService::class.java)
            .putExtra(Intent.EXTRA_KEY_EVENT, KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_MEDIA_PLAY))
        try {
            ContextCompat.startForegroundService(context, start)
        } catch (e: IllegalStateException) {
            Log.w(TAG, "could not start playback from the widget: ${e.message}")
        }
    }
}
