package dev.weiyi.glance.remote

import android.content.Context
import android.os.SystemClock
import org.json.JSONObject
import java.security.Signature
import java.util.concurrent.ConcurrentHashMap

/**
 * Where a paired PC told this phone it may be reached across networks (see the helper's `docs/p2p.md`): its room on
 * Glance's introducer and that room's key, and the certificate it presents there, by its fingerprint. Told sealed in
 * the PC's signed answers ([Pcs.knowMeet]).
 */
data class Meet(val room: String, val key: String, val fingerprint: String) {
    fun toJson(): JSONObject = JSONObject().put("room", room).put("key", key).put("fingerprint", fingerprint)

    companion object {
        private fun hex(text: String) = text.length == 64 && text.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }

        /** What [json] says, where it says all of it. */
        fun from(json: JSONObject?): Meet? {
            json ?: return null
            return Meet(json.optString("room"), json.optString("key"), json.optString("fingerprint")).takeIf { hex(it.room) && hex(it.key) && hex(it.fingerprint) }
        }

        /** What a PC paired by [paired] (its key) told sealed as [sealed] (hex, see the helper's `meet_for`). */
        fun opened(paired: String, sealed: String): Meet? {
            val bytes = Seal.unhex(sealed).takeIf { it.size * 2 == sealed.length } ?: return null
            val opened = Seal.open(Seal.key(paired), bytes) ?: return null
            return runCatching { from(JSONObject(opened.decodeToString())) }.getOrNull()
        }
    }
}

/**
 * A paired PC reached across networks: where it answers at none of its addresses, nor on the network the phone is on,
 * its room is knocked at and a tunnel made to it (the punch, then QUIC, by the p2p crate through JNI), this phone
 * presenting its certificate ([Own], its key signing in the key store). The app's requests then go to the tunnel's
 * ports on 127.0.0.1 (the phone channel, and the nearby channel for sending) till the PC is reached at an address
 * again ([letGo]). One knock at a time for each PC, and one not reached is knocked at again no sooner than 50 s after
 * (the crate's `AGAIN_AFTER`).
 */
object Across {
    /** Where a tunnel to a PC is asked: the nearby channel's port and the phone channel's, on 127.0.0.1. */
    class Way(val nearby: Int, val phone: Int)

    /**
     * Why a PC was last not reached across networks, by its key: `offline`, `absent`, `refused` or `blocked`, or `unmet`
     * (it never told its room, and was not found where it would tell it: it is off, or its Glance too old to).
     */
    private val why = ConcurrentHashMap<String, String>()

    /**
     * Where each PC told it may be reached, by its key, as last kept or told: a [Pc] held on a page since before its
     * PC told it is reached across networks all the same.
     */
    private val meets = ConcurrentHashMap<String, Meet>()

    /** How long after a PC was asked where it is met it may be asked again, as the crate has it for a knock. */
    private const val ASKED_AGAIN = 50_000L

    /** The PC with that key told [meet] (see [Pcs.knowMeet]). */
    fun know(key: String, meet: Meet) {
        meets[key] = meet
    }

    /** The PC with that key is kept with [meet]: what it told since the app started, if anything, is newer. */
    fun read(key: String, meet: Meet) {
        meets.putIfAbsent(key, meet)
    }

    /** When each PC, by its key, was last asked where it is met (see [introduced]). */
    private val asked = ConcurrentHashMap<String, Long>()

    /** What each PC, by its key, is asked that under. */
    private val asking = ConcurrentHashMap<String, Any>()

    private fun meetOf(pc: Pc): Meet? = meets[pc.key] ?: pc.meet

    private val loaded by lazy { runCatching { System.loadLibrary("glance_p2p") }.isSuccess }

    /** What signs as this phone's certificate: its key, in the key store. */
    fun interface Signs {
        fun sign(message: ByteArray): ByteArray?
    }

    @JvmStatic private external fun reach(room: String, key: String, pin: String, certificate: ByteArray, signs: Signs): String

    @JvmStatic private external fun introduce(paired: String, me: String): String

    @JvmStatic private external fun wayTo(pin: String): String

    @JvmStatic private external fun letGo(pin: String)

    private fun way(said: String): Way? {
        val ports = runCatching { JSONObject(said).optJSONArray("ports") }.getOrNull() ?: return null
        return Way(ports.optInt(0), ports.optInt(1)).takeIf { it.nearby in 1..65535 && it.phone in 1..65535 }
    }

    /** The tunnel to [pc], where one is open. */
    fun way(pc: Pc): Way? {
        val meet = meetOf(pc) ?: return null
        if (!loaded) return null
        return way(wayTo(meet.fingerprint))
    }

    /**
     * [pc] reached across networks: the tunnel to it, or none (see [why]). One that never told this phone its room (the
     * app updated away from it, say), or is no longer in the one it told, is asked for it first. Blocks.
     */
    fun reach(pc: Pc): Way? {
        if (!loaded) return null
        val known = meetOf(pc)
        known?.let { met(pc, it) }?.let { return it }
        if (known != null && why[pc.key] != "absent") return null
        val told = introduced(pc, known) ?: return null
        if (told == known) return null
        return met(pc, told)
    }

    /**
     * Where [pc] is met, asked at the room it keeps for this phone alone, made from the key they are paired by (see the
     * helper's `docs/p2p.md`): no sooner than [ASKED_AGAIN] after it last was. [known]: what it told before,
     * if anything. Asked by one at a time: another waits, and takes what the first was told.
     */
    private fun introduced(pc: Pc, known: Meet?): Meet? = synchronized(asking.computeIfAbsent(pc.key) { Any() }) {
        meetOf(pc)?.takeIf { it != known }?.let { return it }
        val now = SystemClock.elapsedRealtime()
        if (asked[pc.key]?.let { now - it < ASKED_AGAIN } == true) return null
        asked[pc.key] = now
        val said = runCatching { JSONObject(introduce(pc.key, Own.fingerprint())) }.getOrNull()
        val told = Meet.from(said)
        if (told != null) {
            // (Not found in the room it told before: that it was not does not keep it from being knocked at in this one.
            // Here, once for all that wait on this: the tunnel one of them then makes is not closed by another.)
            if (known != null && told != known) letGo(known.fingerprint)
            know(pc.key, told)
        } else if (known == null) why[pc.key] = said?.optString("why").orEmpty().let { if (it == "offline") it else "unmet" }
        told
    }

    /** [pc] reached in the room [meet] says, or none (see [why]). */
    private fun met(pc: Pc, meet: Meet): Way? {
        val signs = Signs { message -> runCatching { Signature.getInstance("SHA256withECDSA").run { initSign(Own.key()); update(message); sign() } }.getOrNull() }
        val said = reach(meet.room, meet.key, meet.fingerprint, Own.certificate().encoded, signs)
        val way = way(said)
        if (way != null) why.remove(pc.key) else runCatching { JSONObject(said).optString("why") }.getOrNull()?.takeIf { it.isNotEmpty() }?.let { why[pc.key] = it }
        return way
    }

    /**
     * [pc], which told its room, told the certificate this phone knocks by (it takes a knock only from a paired phone's
     * app by the one it told: see `/v1/nearby/trust`), once for each PC and certificate, as it answers. Blocks.
     */
    fun tell(context: Context, pc: Pc) {
        val kept = context.getSharedPreferences("across", Context.MODE_PRIVATE)
        val mine = Own.fingerprint()
        if (kept.getString("told_${pc.key.take(16)}", null) == mine) return
        runCatching { pc.said("/v1/nearby/trust", JSONObject().put("fingerprint", mine).put("alias", Own.alias(context))) }
            .onSuccess { kept.edit().putString("told_${pc.key.take(16)}", mine).apply() }
    }

    /** Why [pc] was last not reached across networks, where it was not (see [why]). */
    fun why(pc: Pc): String? = why[pc.key]

    /** The tunnel to [pc] let go of: it is reached at an address again, or no longer paired. */
    fun letGo(pc: Pc) {
        why.remove(pc.key)
        val meet = meetOf(pc) ?: return
        if (loaded) letGo(meet.fingerprint)
    }
}
