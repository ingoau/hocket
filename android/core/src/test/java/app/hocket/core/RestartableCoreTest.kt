package app.hocket.core

import app.hocket.core.api.Command
import app.hocket.core.api.Event
import app.hocket.core.api.Query
import app.hocket.core.api.QueryResult
import app.hocket.core.client.CoreClient
import app.hocket.core.fake.FakeCore
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** [RestartableCore]: the UI's handle while the service's cores come and go under it. */
@OptIn(ExperimentalCoroutinesApi::class)
class RestartableCoreTest {
    private class ScriptedCore(val name: String) : CoreHandle {
        override val kind = CoreKind.Fake
        override val events = MutableSharedFlow<Event>(extraBufferCapacity = 16)
        val dispatched = mutableListOf<Command>()
        var answer: suspend () -> QueryResult = { QueryResult.Text(name) }
        override fun dispatch(command: Command) { dispatched += command }
        override suspend fun query(query: Query): QueryResult = answer()
        override fun close() = Unit
    }

    @Test
    fun commandsBetweenCoresGoToTheNextOneOnceItIsOpen() = runTest {
        val ui = RestartableCore(backgroundScope)
        val a = ScriptedCore("a").also { ui.attach(it); ui.open(it) }
        ui.dispatch(Command.Undo)
        ui.detach()
        ui.dispatch(Command.Redo)
        val b = ScriptedCore("b").also(ui::attach)
        ui.dispatch(Command.RequestSnapshot)
        ui.dispatch(Command.Undo)
        assertEquals("only the snapshot goes ahead of the sign-in", listOf<Command>(Command.RequestSnapshot), b.dispatched)
        ui.open(a)
        assertEquals("a core that is gone doesn't open", 1, b.dispatched.size)
        ui.open(b)
        assertEquals(listOf(Command.RequestSnapshot, Command.Redo, Command.Undo), b.dispatched)
        assertEquals(listOf<Command>(Command.Undo), a.dispatched)
    }

    @Test
    fun whatWasHeldIsDroppedWhenTheUserLeaves() = runTest {
        val ui = RestartableCore(backgroundScope)
        // Attached but still opening (a deferred core), and with none at all.
        val core = ScriptedCore("a")
        ui.dispatch(Command.Undo)
        ui.attach(core)
        ui.dispatch(Command.Redo)
        ui.dispatch(Command.SignOut)
        val hidden = Commands.setVisibility(visible = false, focused = false)
        ui.dispatch(hidden)
        ui.dropHeld()
        ui.open(core)
        assertEquals("only taps are dropped", listOf(Command.SignOut, hidden), core.dispatched)
    }

    @Test
    fun aQueryCutOffByTheStopIsAnsweredByTheNextCore() = runTest {
        val ui = RestartableCore(backgroundScope)
        val cut = CompletableDeferred<QueryResult>()
        ScriptedCore("a").also { it.answer = { cut.await() }; ui.attach(it); ui.open(it) }
        val answer = async { ui.query(Query.YtmJsHostScript) }
        runCurrent()
        ui.detach()
        cut.completeExceptionally(IllegalStateException("core is shut down"))
        runCurrent()
        assertFalse(answer.isCompleted)
        ScriptedCore("b").also { ui.attach(it); ui.open(it) }
        assertEquals(QueryResult.Text("b"), answer.await())
    }

    @Test
    fun aClientKeepsItsStateUntilTheNextCoreSendsIts() = runTest {
        fun fake() = FakeCore(seed = 3, timers = false, dispatcher = Dispatchers.Unconfined)
        val ui = RestartableCore(backgroundScope)
        val client = CoreClient(ui, backgroundScope)
        runCurrent()
        fake().also { ui.attach(it); ui.open(it) }
        client.requestSnapshot()
        runCurrent()
        val account = client.account.value!!
        assertTrue(client.isPlaying.value)

        ui.detach()
        client.onCoreStopped()
        runCurrent()
        assertTrue(client.restarting.value)
        assertTrue(client.started.value)
        assertEquals(account, client.account.value)
        assertFalse("nothing plays without a core", client.isPlaying.value)
        assertTrue(client.jobs.value.isEmpty())

        val generation = client.libraryGeneration.value
        fake().also { ui.attach(it); client.onCoreRestarted(); ui.open(it) }
        runCurrent()
        assertFalse(client.restarting.value)
        assertTrue("screens refetch", client.libraryGeneration.value > generation)
        assertTrue(client.isPlaying.value)
    }
}
