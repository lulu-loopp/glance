package dev.weiyi.glance.remote

import android.content.Context
import android.os.SystemClock
import org.json.JSONObject
import kotlin.concurrent.thread

/**
 * What the paired PCs hold for this phone to take (see `docs/nearby.md`, "Held for a phone"): a PC that does not reach
 * this phone (it is on a network that reaches the PC but cannot be reached from it, as behind a campus's NAT) holds what
 * it sends for it, and this phone asks each PC for it over what they are paired by while it receives (the app in front,
 * or 后台接收 on). A PC answers as soon as it holds something, or after a while with nothing, and is asked again.
 */
object Held {
    /** One thing held: its id among them, the name it is sent by, how large it is, its type, and whether it is words. */
    class Thing(val id: Int, val name: String, val size: Long, val type: String, val words: Boolean)

    /** What a PC holds: the sending's number (none other's, of that PC's runs either), and its things. */
    class Sending(val job: Long, val things: List<Thing>) {
        companion object {
            /** As the PC tells it (its helper's `Pages::offered_to`), opened: none where it is not one. */
            fun of(json: JSONObject): Sending? {
                val list = json.optJSONArray("files") ?: return null
                val things = (0 until list.length()).mapNotNull { at ->
                    val one = list.optJSONObject(at) ?: return@mapNotNull null
                    Thing(one.optInt("id"), one.optString("name"), one.optLong("size"), one.optString("type").ifBlank { "application/octet-stream" }, one.optBoolean("words"))
                }
                return Sending(json.optLong("job"), things).takeIf { json.has("job") && things.isNotEmpty() }
            }
        }
    }

    /**
     * How taking one sending goes here: the things of it that came whole (by their ids: not fetched again), and whether
     * it was cancelled here (turned down as often as it is offered, till the PC hears it). Kept while the app runs, by
     * the sending's number, not by its thread: a taking stopped (receiving turned off) and asked again goes on from
     * there. Kept while it is taken ([using]), and as long as its PC may hold it after ([seen]).
     */
    class Taking {
        val came: MutableSet<Int> = java.util.Collections.synchronizedSet(HashSet())
        @Volatile var cancelled = false
        var using = false
        var seen = SystemClock.elapsedRealtime()
    }

    /** The takings, by their PC's key and the sending's number. */
    private val takings = HashMap<String, Taking>()

    /** How long a PC holds what it holds for this phone (the helper's `page::HELD_FOR`): a taking not offered for longer is over. */
    private const val HELD_MS = 10 * 60_000L

    /** How long a PC waits, once its sending is begun, for the phone to say it has it (the helper's `page::WAITS`). */
    const val TAKEN_MS = 120_000L

    /** How long a PC that does not answer is let be before it is asked again (looked for meanwhile), and one whose sending cannot be taken now. */
    private const val AWAY_MS = 30_000L
    const val NOT_NOW_MS = 5_000L

    /**
     * The sending [job] of the PC of [key] taken ([take], whether the PC heard how it ended), with how its taking goes
     * (a new one where there is none). Those of any PC not taken nor offered for as long as a PC holds one are over.
     */
    private fun taken(key: String, job: Long, take: (Taking) -> Boolean): Boolean {
        val taking = synchronized(takings) {
            val now = SystemClock.elapsedRealtime()
            takings.values.removeIf { !it.using && now - it.seen > HELD_MS }
            takings.getOrPut("$key/$job") { Taking() }.also { it.using = true }
        }
        val heard = try {
            take(taking)
        } finally {
            synchronized(takings) {
                taking.using = false
                taking.seen = SystemClock.elapsedRealtime()
            }
        }
        // (The PC heard how it ended: it offers it no more.)
        if (heard) synchronized(takings) { takings.remove("$key/$job") }
        return heard
    }

    /** The PCs being asked, by their keys. */
    private val asking = HashSet<String>()

    /** Each PC paired with asked, on a thread of its own, where it is not already: while this phone receives. */
    fun askAll(context: Context) {
        for (pc in Pcs.all(context)) {
            if (!synchronized(asking) { asking.add(pc.key) }) continue
            thread(name = "nearby-held", isDaemon = true) {
                try {
                    ask(context, pc.key)
                } finally {
                    synchronized(asking) { asking.remove(pc.key) }
                }
            }
        }
    }

    /**
     * The PC paired by [key] asked for what it holds, again and again while this phone receives and it is paired. One
     * that does not answer is looked for after a while (it may have moved). One that answers it has no such thing to
     * ask (an older Glance), or does not take this phone's key, is asked no more (till this is asked to ask anew).
     */
    private fun ask(context: Context, key: String) {
        val sealing = Seal.key(key)
        while (Receiver.on.value) {
            val pc = Pcs.all(context).firstOrNull { it.key == key } ?: return
            val said = try {
                pc.held()
            } catch (away: Failure.Unreachable) {
                Thread.sleep(AWAY_MS)
                Nearby.reach(context, pc)
                continue
            } catch (other: Failure) {
                return
            }
            if (said.isNull("incoming")) continue
            val sending = Seal.open(sealing, Seal.unhex(said.optString("incoming")))?.let { runCatching { Sending.of(JSONObject(it.decodeToString())) }.getOrNull() }
            if (sending == null || !taken(key, sending.job) { Receiver.held(pc, sealing, sending, it) }) Thread.sleep(NOT_NOW_MS)
        }
    }
}
