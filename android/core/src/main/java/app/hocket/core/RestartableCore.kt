package app.hocket.core

import app.hocket.core.api.Command
import app.hocket.core.api.Event
import app.hocket.core.api.Query
import app.hocket.core.api.QueryResult
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

/**
 * The UI's one core handle for the life of the process, over whichever core is running. The playback
 * service stops its core when idle in the background; the activity often outlives it, and this lets
 * the screens carry on where they were when the next core comes up instead of starting over.
 *
 * Events flow as soon as a core is [attach]ed. Commands are held, and queries wait, from [detach]
 * until the next core is [open]ed (its sign-in has been replayed): a tap made meanwhile isn't lost,
 * nor does it reach a core that has no server yet.
 */
class RestartableCore(private val scope: CoroutineScope) : CoreHandle {
    private val lock = Any()
    private var target: CoreHandle? = null
    private var forward: Job? = null
    private val held = ArrayList<Command>()
    /** [target] once it takes commands and queries. */
    private val opened = MutableStateFlow<CoreHandle?>(null)
    // Unbounded, like the native seam: the forwarder never suspends and nothing is dropped.
    private val _events = MutableSharedFlow<Event>(extraBufferCapacity = Int.MAX_VALUE)

    override val events: SharedFlow<Event> = _events.asSharedFlow()

    /** The running core's kind; between cores, the last one's. */
    override val kind: CoreKind get() = synchronized(lock) { target?.kind ?: lastKind }
    private var lastKind = CoreKind.Native

    val attached: CoreHandle? get() = synchronized(lock) { target }

    /** Follow [core] (in place of any other). It takes no commands or queries until [open]. */
    fun attach(core: CoreHandle): Unit = synchronized(lock) {
        if (target === core) return
        detach()
        target = core
        forward = scope.launch(Dispatchers.Unconfined, start = CoroutineStart.UNDISPATCHED) {
            core.events.collect { _events.emit(it) }
        }
    }

    /** [core] is ready: what was held goes to it, in order. Nothing if it is no longer the attached one. */
    fun open(core: CoreHandle): Unit = synchronized(lock) {
        if (target !== core || opened.value === core) return
        // dispatch never blocks, so doing this under the lock keeps later commands behind these.
        held.forEach(core::dispatch)
        held.clear()
        opened.value = core
    }

    /** The core has gone. */
    fun detach(): Unit = synchronized(lock) {
        opened.value = null
        forward?.cancel()
        forward = null
        target?.let { lastKind = it.kind }
        target = null
    }

    /**
     * The user left before the core was back: forgets the held taps, which must not act later (start
     * music in the background). The app's own state and account changes still go through.
     */
    fun dropHeld() {
        synchronized(lock) { held.retainAll { it is Command.SetVisibility || it is Command.SignIn || it == Command.SignOut } }
    }

    override fun dispatch(command: Command) = synchronized(lock) {
        val core = opened.value
        when {
            core != null -> core.dispatch(command)
            // Needs no server, and the UI waits for its answer. Between cores there is nothing to
            // ask: whoever attaches the next one asks it.
            command == Command.RequestSnapshot -> target?.dispatch(command) ?: Unit
            else -> { held += command }
        }
    }

    override suspend fun query(query: Query): QueryResult {
        while (true) {
            val core = opened.filterNotNull().first()
            try {
                return core.query(query)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                // Stopped under the query: ask the next core. Otherwise it is the core's own answer.
                if (opened.value === core) throw e
            }
        }
    }

    /** Lets go of the core without stopping it (its owner does that). */
    override fun close() = synchronized(lock) {
        detach()
        held.clear()
    }
}
