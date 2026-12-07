package app.hocket.core.client

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class PageCacheTest {
    @Test
    fun fetchesEachPageOnceAndServesByIndex() = runTest {
        var fetches = 0
        val cache = PageCache<String, Int>(this, pageSize = 10) { _, offset, limit ->
            fetches++
            PageCache.Page((offset until (offset + limit).coerceAtMost(25)).toList(), offset, 25)
        }
        cache.ensure("k", 0)
        cache.ensure("k", 5)
        cache.ensure("k", 12)
        advanceUntilIdle()
        val state = cache.state("k").value
        assertEquals(2, fetches)
        assertEquals(25, state.total)
        assertEquals(5, state.item(5, 10))
        assertEquals(12, state.item(12, 10))
        assertNull(state.item(22, 10))
    }

    @Test
    fun invalidateMarksPagesStaleWithoutFlashingSkeletonsAndRefetches() = runTest {
        var version = 0
        val cache = PageCache<String, Int>(this, pageSize = 10) { _, offset, limit ->
            PageCache.Page((offset until offset + limit).map { it + version * 1000 }, offset, 100)
        }
        cache.ensure("a", 0); cache.ensure("b", 0)
        advanceUntilIdle()
        version = 1
        cache.invalidate { it == "a" }
        // Stale-while-revalidate: existing rows stay visible (known == true) until refetched.
        assertEquals(1, cache.state("a").value.pages.size)
        assertEquals(setOf(0), cache.state("a").value.stalePages)
        assertEquals(1, cache.state("a").value.generation)
        assertEquals(0, cache.state("a").value.item(0, 10))
        assertEquals(emptySet<Int>(), cache.state("b").value.stalePages)
        cache.ensure("a", 3)
        advanceUntilIdle()
        assertEquals(1003, cache.state("a").value.item(3, 10))
        assertEquals(emptySet<Int>(), cache.state("a").value.stalePages)
    }

    @Test
    fun newKeysPruneIdleOnesPastTheCap() = runTest {
        val cache = PageCache<Int, Int>(this, pageSize = 10) { _, offset, limit ->
            PageCache.Page((offset until offset + limit).toList(), offset, 10)
        }
        // Fill first so keys have pages; empty-at-create prune must not drop active lists.
        repeat(PageCache.MAX_IDLE_KEYS) { k -> cache.ensure(k, 0) }
        advanceUntilIdle()
        repeat(12) { k -> cache.ensure(PageCache.MAX_IDLE_KEYS + k, 0) }
        advanceUntilIdle()
        assertEquals(PageCache.MAX_IDLE_KEYS + 12, cache.keyCount())
        cache.invalidate()
        assertEquals(PageCache.MAX_IDLE_KEYS, cache.keyCount())
        cache.ensure(10_000, 0)
        advanceUntilIdle()
        assertEquals(PageCache.MAX_IDLE_KEYS, cache.keyCount())
    }

    @Test
    fun failedFetchLeavesPageAbsentForRetry() = runTest {
        var fail = true
        val cache = PageCache<String, Int>(this, pageSize = 10) { _, offset, limit ->
            if (fail) throw IllegalStateException("boom")
            PageCache.Page((offset until offset + limit).toList(), offset, 10)
        }
        cache.ensure("k", 0)
        advanceUntilIdle()
        assertEquals(0, cache.state("k").value.pages.size)
        fail = false
        cache.ensure("k", 0)
        advanceUntilIdle()
        assertEquals(0, cache.state("k").value.item(0, 10))
    }
}
