package app.hocket.core.client

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SelectionTest {
    @Test
    fun toggleAndCount() {
        val s = Selection().toggle("a").toggle("b").toggle("a")
        assertEquals(setOf("b"), s.ids)
        assertEquals(1, s.count)
        assertTrue(s.active)
        assertFalse(s.clear().active)
    }

    @Test
    fun selectAllIsAPredicateWithExclusions() {
        val s = Selection().selectAll(50_000).toggle("x")
        assertTrue(s.contains("anything"))
        assertFalse(s.contains("x"))
        assertEquals(49_999, s.count)
        assertFalse(s.isAll)
        assertTrue(Selection().selectAll(3).isAll)
    }

    @Test
    fun resolveAgainstKnownIds() {
        val all = listOf("a", "b", "c")
        assertEquals(listOf("b"), Selection().toggle("b").resolve(all))
        assertEquals(listOf("a", "c"), Selection().selectAll(3).toggle("b").resolve(all))
    }

    @Test
    fun removeAndSetSelectedHandleNormalAndInvertedSelections() {
        val base = Selection(ids = setOf("a", "b"), total = 5)
        val added = base.setSelected(listOf("b", "c", "d"), selected = true)
        assertEquals(setOf("a", "b", "c", "d"), added.ids)
        assertEquals(4, added.count)

        val removed = added.setSelected(listOf("c", "d"), selected = false)
        assertEquals(setOf("a", "b"), removed.ids)
        assertEquals(2, removed.count)

        val all = Selection().selectAll(5)
        val excluded = all.setSelected(listOf("b", "c"), selected = false)
        assertTrue(excluded.inverted)
        assertEquals(setOf("b", "c"), excluded.ids)
        assertEquals(3, excluded.count)
        assertFalse(excluded.contains("b"))
        assertTrue(excluded.contains("a"))

        val restored = excluded.setSelected(listOf("b"), selected = true)
        assertEquals(setOf("c"), restored.ids)
        assertEquals(4, restored.count)
        assertTrue(restored.contains("b"))
    }
}
