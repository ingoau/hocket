package app.hocket.core.client

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/**
 * A small keyed page cache for virtualised lists.
 *
 * Lists are never paginated in the UI sense: `LazyColumn` asks for the row at index `i`, the cache
 * maps that to page `i / pageSize`, serves it from memory when present, and otherwise fetches it once
 * (in-flight pages are de-duplicated). [invalidate] drops everything for a query key prefix, which is
 * what `Event.LibraryChanged` triggers; rows visible on screen refetch on their next composition.
 *
 * `K` identifies the list (server, sort, filter...). Total counts come from a separate query and live
 * in [PagedList.total] so select-all can be a predicate with a count rather than a materialised list.
 */
class PageCache<K, T>(
    private val scope: CoroutineScope,
    val pageSize: Int = 60,
    private val fetch: suspend (key: K, offset: Int, limit: Int) -> Page<T>,
) {
    data class Page<T>(val items: List<T>, val offset: Int, val total: Int)

    /** Snapshot of everything loaded for one key. Exposed as state so lists recompose as pages land. */
    data class PagedList<T>(
        val pages: Map<Int, List<T>> = emptyMap(),
        val total: Int = -1,
        val generation: Int = 0,
        /** Pages still shown while stale-while-revalidate refreshes them in the background. */
        val stalePages: Set<Int> = emptySet(),
    ) {
        fun item(index: Int, pageSize: Int): T? = pages[index / pageSize]?.getOrNull(index % pageSize)
        val known: Boolean get() = total >= 0
    }

    companion object {
        /** Idle (empty or fully stale) keys kept after invalidation; extra ones are dropped so sort/filter churn cannot grow forever. */
        const val MAX_IDLE_KEYS = 48
    }

    /** Pages being fetched. Guarded by its own monitor: [ensure] checks it before launching anything. */
    private val inFlight = HashSet<Pair<K, Int>>()
    private val states = HashMap<K, MutableStateFlow<PagedList<T>>>()

    /** How many query keys currently have a flow (including empty ones). */
    fun keyCount(): Int = synchronized(states) { states.size }

    fun state(key: K): StateFlow<PagedList<T>> = flowFor(key).asStateFlow()

    private fun flowFor(key: K): MutableStateFlow<PagedList<T>> {
        synchronized(states) {
            states[key]?.let { return it }
            pruneIdleLocked(MAX_IDLE_KEYS - 1)
            return MutableStateFlow(PagedList<T>()).also { states[key] = it }
        }
    }

    /** Drop uncollected invalidated keys so sort/filter churn cannot grow the map forever. */
    private fun pruneIdleLocked(keep: Int) {
        if (states.size <= keep) return
        // Only drop keys invalidated at least once (generation > 0) with no active UI collectors
        // and all pages empty or stale. Brand-new keys are still filling and must not be evicted.
        val idle = states.entries
            .filter { (_, flow) ->
                val v = flow.value
                flow.subscriptionCount.value == 0 && v.generation > 0 && (v.pages.isEmpty() || v.stalePages.size >= v.pages.size)
            }
            .map { it.key }
        for (k in idle) {
            if (states.size <= keep) break
            states.remove(k)
        }
    }

    /** Ensures the page containing [index] is loaded (or refreshing if stale). Cheap to call from composition. */
    fun ensure(key: K, index: Int) {
        if (index < 0) return
        val page = index / pageSize
        val flow = flowFor(key)
        val current = flow.value
        if (current.pages.containsKey(page) && page !in current.stalePages) return
        val startedGen = current.generation
        val id = key to page
        // Composition calls this for every row, so each row of a page still loading would otherwise
        // launch a coroutine only to find the fetch already running.
        synchronized(inFlight) { if (!inFlight.add(id)) return }
        scope.async {
            try {
                val result = fetch(key, page * pageSize, pageSize)
                flow.update {
                    // If the total shrank past old stale pages, trim pages beyond the new tail.
                    val lastPage = if (result.total <= 0) -1 else (result.total - 1) / pageSize
                    val trimmed = if (it.pages.keys.any { p -> p > lastPage }) {
                        it.pages.filterKeys { p -> p <= lastPage }
                    } else {
                        it.pages
                    }
                    // If an invalidation landed while this fetch was in flight, keep `page` marked
                    // stale so the next composition triggers a fresh fetch instead of caching old data.
                    val nextStale = if (it.generation == startedGen) it.stalePages - page else it.stalePages + page
                    it.copy(
                        pages = trimmed + (page to result.items),
                        total = result.total,
                        stalePages = nextStale.filterTo(HashSet()) { p -> p <= lastPage },
                    )
                }
            } catch (e: Exception) {
                // Leave the page absent/stale; the next ensure() retries. Nothing to surface: the core owns errors.
            }
        }.invokeOnCompletion {
            // Also when cancelled before it started, so the page can never stay marked as loading.
            synchronized(inFlight) { inFlight.remove(id) }
        }
    }

    /** Fetches the first page and returns the total. Used for counts and small lists. */
    suspend fun prime(key: K): PagedList<T> {
        ensure(key, 0)
        return state(key).value
    }

    /**
     * Marks cached pages stale for every key matching [predicate] (all when null), bumping
     * generations while keeping already-loaded rows visible (stale-while-revalidate) so lists
     * never flash back to skeletons.
     */
    fun invalidate(predicate: ((K) -> Boolean)? = null) {
        synchronized(states) {
            for ((k, flow) in states) {
                if (predicate == null || predicate(k)) {
                    flow.update { it.copy(generation = it.generation + 1, stalePages = it.pages.keys) }
                }
            }
            pruneIdleLocked(MAX_IDLE_KEYS)
        }
    }

    /**
     * Surgical stale-while-revalidate for single-item updates: for each key matching [keyPredicate],
     * if [invalidateAllForKey] is true (e.g. a filtered or play-count-sorted list) mark all its
     * pages stale; otherwise mark only the loaded pages for which [pageMatches] returns true,
     * leaving untouched lists and pages completely idle with zero refetches.
     */
    fun invalidateMatching(
        keyPredicate: (K) -> Boolean,
        invalidateAllForKey: (K) -> Boolean,
        pageMatches: (List<T>) -> Boolean,
    ) {
        synchronized(states) {
            for ((k, flow) in states) {
                if (!keyPredicate(k)) continue
                if (invalidateAllForKey(k)) {
                    flow.update { it.copy(generation = it.generation + 1, stalePages = it.pages.keys) }
                } else {
                    val cur = flow.value
                    val hit = cur.pages.entries.filter { (_, items) -> pageMatches(items) }.map { it.key }
                    if (hit.isNotEmpty()) {
                        flow.update { it.copy(generation = it.generation + 1, stalePages = it.stalePages + hit) }
                    }
                }
            }
            pruneIdleLocked(MAX_IDLE_KEYS)
        }
    }
}
