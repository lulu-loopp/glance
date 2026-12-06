package dev.weiyi.glance.remote

import org.junit.Assert.assertEquals
import org.junit.Test

class ComputersTest {
    private val widths = listOf(100, 60, 80, 120)
    private val gap = 8f

    @Test
    fun aChipMovedLessThanHalfItsNeighbourStays() {
        assertEquals(1, movedTo(widths, 1, 8f + 39f, gap))
        assertEquals(1, movedTo(widths, 1, -(8f + 49f), gap))
        assertEquals(1, movedTo(widths, 1, 0f, gap))
    }

    @Test
    fun aChipMovedPastItsNeighboursMiddleTakesItsPlace() {
        assertEquals(2, movedTo(widths, 1, 8f + 40f, gap))
        assertEquals(0, movedTo(widths, 1, -(8f + 50f), gap))
        // Past the next one's middle as well: two places on, and no further than the last.
        assertEquals(3, movedTo(widths, 1, 8f + 80f + 8f + 60f, gap))
        assertEquals(3, movedTo(widths, 1, 10_000f, gap))
        assertEquals(0, movedTo(widths, 3, -10_000f, gap))
    }

    @Test
    fun theOthersMoveUpOrDownForWhatIsPut() {
        assertEquals(listOf("b", "c", "a", "d"), reordered(listOf("a", "b", "c", "d"), 0, 2))
        assertEquals(listOf("d", "a", "b", "c"), reordered(listOf("a", "b", "c", "d"), 3, 0))
        assertEquals(listOf("a", "b"), reordered(listOf("a", "b"), 0, 5))
    }
}
