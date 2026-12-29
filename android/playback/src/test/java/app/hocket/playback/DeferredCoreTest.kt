package app.hocket.playback

import app.hocket.core.CoreHandle
import app.hocket.core.CoreKind
import app.hocket.core.api.Command
import app.hocket.core.api.Event
import app.hocket.core.api.EventLibraryChangedInner
import app.hocket.core.api.Query
import app.hocket.core.api.QueryResult
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** [DeferredCore]: the handle [CoreHost.acquire] returns while the previous core is still flushing. */
class DeferredCoreTest {
    private class ScriptedCore : CoreHandle {
        override val kind = CoreKind.Fake
        val flow = MutableSharedFlow<Event>(extraBufferCapacity = 16)
        override val events: SharedFlow<Event> = flow
        val dispatched = mutableListOf<Command>()
        var closed = false
        override fun dispatch(command: Command) { dispatched += command }
        override suspend fun query(query: Query): QueryResult = QueryResult.Text("answer")
        override fun close() { closed = true }
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    @After
    fun tearDown() = scope.cancel()

    @Test
    fun startupSubscribersShareSnapshotsWithoutReorderingCommands() {
        val deferred = DeferredCore(CoreKind.Native)
        assertEquals("the expected kind until attached", CoreKind.Native, deferred.kind)
        deferred.dispatch(Command.RequestSnapshot)
        deferred.dispatch(Command.Undo)
        deferred.dispatch(Command.RequestSnapshot)
        deferred.dispatch(Command.RequestSnapshot)
        val core = ScriptedCore()
        assertTrue(deferred.attach(core, scope) { core.dispatch(Command.Start) })
        assertEquals(listOf(Command.Start, Command.Undo, Command.RequestSnapshot), core.dispatched)
        deferred.dispatch(Command.RequestSnapshot)
        assertEquals(4, core.dispatched.size)
        deferred.dispatch(Command.Redo)
        assertEquals(Command.Redo, core.dispatched.last())
        assertEquals(CoreKind.Fake, deferred.kind)
    }

    @Test
    fun queriesWaitForTheCoreAndEventsFlowOnceAttached() = runBlocking {
        val deferred = DeferredCore(CoreKind.Native)
        val answer = async(Dispatchers.Default) { deferred.query(Query.YtmJsHostScript) }
        val event = async(Dispatchers.Default, start = CoroutineStart.UNDISPATCHED) { deferred.events.first() }
        val core = ScriptedCore()
        // The forwarder is subscribed before start runs, so an event emitted by start is not lost.
        val changed = Event.LibraryChanged(EventLibraryChangedInner("s", listOf("tracks"), listOf("t1")))
        deferred.attach(core, scope) { check(core.flow.tryEmit(changed)) }
        withTimeout(5_000) {
            assertEquals(QueryResult.Text("answer"), answer.await())
            assertEquals(changed, event.await())
        }
    }

    @Test
    fun closedBeforeTheFlushEndsNeverStartsTheCore() = runBlocking {
        val deferred = DeferredCore(CoreKind.Native)
        deferred.dispatch(Command.RequestSnapshot)
        deferred.close()
        val core = ScriptedCore()
        var started = false
        assertFalse(deferred.attach(core, scope) { started = true })
        assertFalse(started)
        assertTrue(core.dispatched.isEmpty())
        assertTrue(runCatching { deferred.query(Query.YtmJsHostScript) }.isFailure)
    }

    @Test
    fun closeClosesTheAttachedCore() {
        val deferred = DeferredCore(CoreKind.Native)
        val core = ScriptedCore()
        deferred.attach(core, scope) {}
        deferred.close()
        assertTrue(core.closed)
    }
}
