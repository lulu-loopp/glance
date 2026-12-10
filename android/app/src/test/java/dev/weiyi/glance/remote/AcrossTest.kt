package dev.weiyi.glance.remote

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class AcrossTest {
    private fun hex(bytes: ByteArray) = bytes.joinToString("") { "%02x".format(it) }

    private val paired = "07".repeat(32)
    private val meet = Meet("ab".repeat(32), "cd".repeat(32), "EF".repeat(32))

    /** [plain] sealed as the helper seals for the phone paired by [key] (the cipher is the same both ways). */
    private fun sealed(key: String, plain: ByteArray): String {
        val nonce = ByteArray(Seal.NONCE) { (it * 7).toByte() }
        return hex(nonce + Seal.open(Seal.key(key), nonce + plain)!!)
    }

    /** Where a PC may be reached across networks, as it told it sealed, is read back whole. */
    @Test
    fun theRoomToldSealedIsOpened() {
        assertEquals(meet, Meet.opened(paired, sealed(paired, meet.toJson().toString().toByteArray())))
    }

    /** Sealed for another phone, cut short, not hex, or saying less than all of it, it is nothing. */
    @Test
    fun whatIsNotAllOfItIsNothing() {
        val told = meet.toJson().toString().toByteArray()
        assertNull(Meet.opened(paired, sealed("08".repeat(32), told)))
        assertNull(Meet.opened(paired, sealed(paired, told).dropLast(1)))
        assertNull(Meet.opened(paired, "zz" + sealed(paired, told).drop(2)))
        assertNull(Meet.opened(paired, sealed(paired, JSONObject().put("room", meet.room).put("key", meet.key).toString().toByteArray())))
        assertNull(Meet.opened(paired, sealed(paired, meet.copy(room = "ab").toJson().toString().toByteArray())))
    }

    /** Kept with its PC, it is read back as it was. */
    @Test
    fun keptWithItsPcItIsReadBack() {
        assertEquals(meet, Meet.from(Pc("10.0.0.2", 47631, paired, "PC", meet = meet).toJson().optJSONObject("meet")))
        assertNull(Meet.from(Pc("10.0.0.2", 47631, paired, "PC").toJson().optJSONObject("meet")))
    }
}
