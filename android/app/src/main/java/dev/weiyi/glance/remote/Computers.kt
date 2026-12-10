package dev.weiyi.glance.remote

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.zIndex

/** How far apart the chips of the PCs are. */
private val GAP = 8.dp

/**
 * The PCs paired with, in a row: the one looked at lit; one more to add; and the settings. A PC's chip held a moment
 * is lifted and moved along the row, the others making room for it where it would go, and put there as it is let go
 * ([reorder]: from where to where among them).
 */
@Composable
fun Computers(pcs: List<Pc>, chosen: Int, choose: (Int) -> Unit, reorder: (Int, Int) -> Unit, add: () -> Unit, settings: () -> Unit) {
    val haptics = LocalHapticFeedback.current
    val gap = with(LocalDensity.current) { GAP.toPx() }
    // Each chip's width as laid out (px), by its PC's key.
    val widths = remember { mutableStateMapOf<String, Int>() }
    // The chip held: its PC's key, and how far it has been moved (px).
    var held by remember { mutableStateOf<String?>(null) }
    var moved by remember { mutableFloatStateOf(0f) }
    val listed by rememberUpdatedState(pcs)
    val put by rememberUpdatedState(reorder)
    val sizes = pcs.map { widths[it.key] ?: 0 }
    val from = pcs.indexOfFirst { it.key == held }
    val to = if (from < 0) -1 else movedTo(sizes, from, moved, gap)
    val room = if (from < 0) 0f else sizes[from] + gap
    val moveEarlier = stringResource(R.string.move_earlier)
    val moveLater = stringResource(R.string.move_later)
    Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 6.dp, top = 8.dp).heightIn(min = 44.dp), verticalAlignment = Alignment.CenterVertically) {
        Row(Modifier.weight(1f).horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(GAP)) {
            pcs.forEachIndexed { at, pc ->
                key(pc.key) {
                    val lifted = pc.key == held
                    // Out of the way of the chip held, where it would go past this one.
                    val aside = when {
                        from < 0 || lifted -> 0f
                        at in (from + 1)..to -> -room
                        at in to until from -> room
                        else -> 0f
                    }
                    val shift by animateFloatAsState(aside, tween(160), label = "aside")
                    val lift by animateFloatAsState(if (lifted) 1f else 0f, tween(120), label = "lift")
                    Box(
                        Modifier
                            .onSizeChanged { widths[pc.key] = it.width }
                            .zIndex(if (lifted) 1f else 0f)
                            .graphicsLayer {
                                translationX = if (lifted) moved else shift
                                scaleX = 1f + 0.06f * lift
                                scaleY = 1f + 0.06f * lift
                            }
                            .pointerInput(pc.key) {
                                detectDragGesturesAfterLongPress(
                                    onDragStart = {
                                        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                                        held = pc.key
                                        moved = 0f
                                    },
                                    onDragEnd = {
                                        val list = listed
                                        val start = list.indexOfFirst { it.key == pc.key }
                                        val end = if (start < 0) -1 else movedTo(list.map { widths[it.key] ?: 0 }, start, moved, gap)
                                        held = null
                                        moved = 0f
                                        if (start >= 0 && end != start) put(start, end)
                                    },
                                    onDragCancel = {
                                        held = null
                                        moved = 0f
                                    },
                                ) { change, amount ->
                                    change.consume()
                                    val list = listed
                                    val start = list.indexOfFirst { it.key == pc.key }
                                    if (start >= 0) {
                                        val each = list.map { widths[it.key] ?: 0 }
                                        // (No further than either end of the row.)
                                        val before = (0 until start).sumOf { (each[it] + gap).toDouble() }.toFloat()
                                        val after = (start + 1 until list.size).sumOf { (each[it] + gap).toDouble() }.toFloat()
                                        moved = (moved + amount.x).coerceIn(-before, after)
                                    }
                                }
                            }
                            .semantics {
                                customActions = listOfNotNull(
                                    CustomAccessibilityAction(moveEarlier) { put(at, at - 1); true }.takeIf { at > 0 },
                                    CustomAccessibilityAction(moveLater) { put(at, at + 1); true }.takeIf { at < pcs.size - 1 },
                                )
                            },
                    ) {
                        Chip(pc.name, at == chosen, ground = Card, lit = Accent) { choose(at) }
                    }
                }
            }
            Chip(stringResource(R.string.add), false, ground = Card, sign = Sign.PLUS, press = add)
        }
        SignButton(Sign.GEAR, stringResource(R.string.settings), press = settings)
    }
}

/**
 * Where among chips [widths] wide (px, [gap] apart) the one at [from] goes, moved [by] px along the row: past each
 * neighbour the way it moves whose middle its leading edge has passed.
 */
fun movedTo(widths: List<Int>, from: Int, by: Float, gap: Float): Int {
    var to = from
    if (by > 0) {
        // How far its right edge must go to pass the middle of the next chip on.
        var passing = 0f
        for (at in from + 1 until widths.size) {
            if (by < passing + gap + widths[at] / 2f) break
            passing += gap + widths[at]
            to = at
        }
    } else if (by < 0) {
        var passing = 0f
        for (at in from - 1 downTo 0) {
            if (-by < passing + gap + widths[at] / 2f) break
            passing += gap + widths[at]
            to = at
        }
    }
    return to
}

/** [list] with what was at [from] put at [to], the others moving up or down for it. */
fun <T> reordered(list: List<T>, from: Int, to: Int): List<T> {
    if (from !in list.indices || to !in list.indices) return list
    return list.toMutableList().apply { add(to, removeAt(from)) }
}
