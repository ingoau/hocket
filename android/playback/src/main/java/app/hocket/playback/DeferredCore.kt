package app.hocket.playback

import app.hocket.core.CoreHandle
import app.hocket.core.CoreKind
import app.hocket.core.CoreStreamException
import app.hocket.core.CoreStreamInfo
import app.hocket.core.CoreStreams
import app.hocket.core.api.Command
import app.hocket.core.api.Event
import app.hocket.core.api.Query
import app.hocket.core.api.QueryResult
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.launch

/**
 * Stands in for a core that cannot be created yet: [CoreHost.acquire] right after a shutdown, while
 * the previous core is still flushing to the same data dir (a media key just after the idle stop).
 * The caller (the service's `onCreate`, on the main thread) gets this at once instead of waiting
 * for the flush: commands queue, queries wait, and events start flowing once [attach] hands over
 * to the real core. It stays the handle for that core's whole life, so identity checks against
 * [CoreHost.handle] keep holding.
 */
internal class DeferredCore(private val expected: CoreKind) : CoreHandle, CoreStreams {
    private val lock = Any()
    private var real: CoreHandle? = null
    private var closed = false
    private var forward: Job? = null
    private val queued = ArrayList<Command>()
    private val ready = CompletableDeferred<CoreHandle>()
    // Unbounded, like the native seam: the forwarder never suspends and nothing is dropped.
    private val _events = MutableSharedFlow<Event>(extraBufferCapacity = Int.MAX_VALUE)

    override val events: SharedFlow<Event> = _events.asSharedFlow()

    /** The real core's kind once attached; until then the kind [CoreHost] expects to create. */
    override val kind: CoreKind get() = synchronized(lock) { real }?.kind ?: expected

    val attached: Boolean get() = synchronized(lock) { real != null }

    override fun dispatch(command: Command) {
        val target = synchronized(lock) {
            real ?: run {
                // Everyone asking before attach is already listening when Start emits its
                // full snapshot. Keep a replay after a queued change, and share it between
                // subscribers. Once attached, even the first request may be a late joiner.
                val redundant = command == Command.RequestSnapshot &&
                    (queued.isEmpty() || queued.last() == Command.RequestSnapshot)
                if (!closed && !redundant) queued += command
                null
            }
        } ?: return
        target.dispatch(command)
    }

    override suspend fun query(query: Query): QueryResult = ready.await().query(query)

    /**
     * Hands over to [core]: subscribes to its events before [start] runs (which starts it, as for a
     * core created directly), then replays the commands that queued meanwhile, in order. False, and
     * [core] untouched, when this handle was closed first.
     */
    fun attach(core: CoreHandle, scope: CoroutineScope, start: () -> Unit): Boolean {
        synchronized(lock) {
            if (closed) return false
            forward = scope.launch(Dispatchers.Unconfined, start = CoroutineStart.UNDISPATCHED) {
                core.events.collect { _events.emit(it) }
            }
            start()
            // dispatch never blocks, so replaying under the lock keeps later commands behind these.
            queued.forEach(core::dispatch)
            queued.clear()
            real = core
        }
        ready.complete(core)
        return true
    }

    override fun close() {
        val target = synchronized(lock) {
            closed = true
            queued.clear()
            real
        }
        if (target == null) {
            ready.completeExceptionally(IllegalStateException("core closed before it started"))
            return
        }
        target.close()
        forward?.cancel()
    }

    private fun streams(): CoreStreams =
        synchronized(lock) { real } as? CoreStreams ?: throw CoreStreamException(CoreStreamException.Kind.NoServer, detail = "core not started")

    override fun streamOpen(url: String, offset: Long, length: Long?): CoreStreamInfo = streams().streamOpen(url, offset, length)

    override fun streamRead(handle: Long, maxBytes: Int): ByteArray = streams().streamRead(handle, maxBytes)

    override fun streamClose(handle: Long) {
        (synchronized(lock) { real } as? CoreStreams)?.streamClose(handle)
    }

    override fun streamLocal(url: String): Boolean = (synchronized(lock) { real } as? CoreStreams)?.streamLocal(url) ?: false
}
