package app.hocket.playback

import android.app.Application
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.CoreHandle
import app.hocket.core.CoreKind
import app.hocket.core.api.Command
import app.hocket.core.api.Event
import app.hocket.core.api.Query
import app.hocket.core.api.QueryResult
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import org.junit.After
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config

/**
 * [CoreHost.shutdown] while a [DeferredCore] is still opening its real core: the next core must not
 * open the data dir until that stale open has finished and been closed.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [34], application = Application::class)
class CoreHostShutdownTest {
    private val log = mutableListOf<String>()

    private fun note(entry: String) = synchronized(log) { log += entry }
    private fun logged(): List<String> = synchronized(log) { log.toList() }

    private inner class GatedCore(private val name: String, private val closeGate: CountDownLatch?) : CoreHandle {
        override val kind = CoreKind.Fake
        override val events: SharedFlow<Event> = MutableSharedFlow()
        override fun dispatch(command: Command) = Unit
        override suspend fun query(query: Query): QueryResult = QueryResult.Text("")
        override fun close() {
            closeGate?.await(5, TimeUnit.SECONDS)
            note("close $name")
        }
    }

    private fun waitFor(what: String, condition: () -> Boolean) {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
        while (!condition()) {
            check(System.nanoTime() < deadline) { "timed out waiting for $what; log: ${logged()}" }
            Thread.sleep(5)
        }
    }

    @Before
    fun setUp() {
        CoreHost.resetForTests()
        CoreHost.credentials = InMemoryCredentialStore()
    }

    @After
    fun tearDown() {
        CoreHost.shutdown()
        CoreHost.coreFactory = null
        CoreHost.credentials = null
        CoreHost.resetForTests()
    }

    @Test
    fun aShutdownWhileTheDeferredCoreOpensWaitsForThatOpenBeforeTheNextOne() {
        val app: Application = ApplicationProvider.getApplicationContext()
        val flushA = CountDownLatch(1)
        val openB = CountDownLatch(1)
        var opens = 0
        CoreHost.coreFactory = {
            when (++opens) {
                1 -> GatedCore("A", flushA)
                2 -> {
                    note("open B")
                    openB.await(5, TimeUnit.SECONDS)
                    note("opened B")
                    GatedCore("B", null)
                }
                else -> {
                    note("open C")
                    GatedCore("C", null)
                }
            }
        }

        CoreHost.acquire(app)
        CoreHost.shutdown() // A flushes, held on flushA
        val first = CoreHost.acquire(app)
        assertTrue("a start during the flush is deferred", first is DeferredCore)
        flushA.countDown()
        waitFor("B's open to begin") { "open B" in logged() }

        CoreHost.shutdown() // while B is still opening
        val second = CoreHost.acquire(app)
        assertTrue("a start while the stale core opens is deferred too", second is DeferredCore)
        openB.countDown()
        waitFor("the second deferred core to attach") { (second as DeferredCore).attached }

        val entries = logged()
        assertTrue("the stale core is closed before the next opens: $entries", entries.indexOf("close B") in 0 until entries.indexOf("open C"))
        assertTrue("the first deferred core never attached", !(first as DeferredCore).attached)
    }
}
