package dev.weiyi.glance.remote

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SealTest {
    private fun hex(bytes: ByteArray) = bytes.joinToString("") { "%02x".format(it) }

    /** RFC 8439, 2.4.2: the cipher's own test, its counter at 1 (sealing begins at 0: the first block is the one before), as the helper's `seal` is tested. */
    @Test
    fun opensAsChaCha20Does() {
        val key = ByteArray(32) { it.toByte() }
        val nonce = byteArrayOf(0, 0, 0, 0, 0, 0, 0, 0x4a, 0, 0, 0, 0)
        val plain = "Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.".toByteArray()
        val opened = Seal.open(key, nonce + ByteArray(64) + plain)!!
        val wanted = "6e2e359a2568f98041ba0728dd0d6981e97e7aec1d4360c20a27afccfd9fae0bf91b65c5524733ab8f593dabcd62b3571639d624e65152ab8f530c359f0861d807ca0dbf500d6a6156a38e088a22b65e52bc514d16ccf806818ce91ab77937365af90bbf74a35be6b40b8eedf2785e42874d"
        assertEquals(wanted, hex(opened.copyOfRange(64, opened.size)))
        // Opening is the cipher both ways: what it opens to, opened again, is what was sealed.
        assertArrayEquals(nonce + ByteArray(64) + plain, nonce + Seal.open(key, nonce + opened)!!)
    }

    /** The key is the helper's: an HMAC-SHA256 of "glance transfer" under the key paired by. */
    @Test
    fun theKeyIsMadeAsThePcMakesIt() {
        assertEquals("5b09fe1ea5c994adf460e4c1a12b02db4e8a7903be1b302b07fa097d176ecab1", hex(Seal.key("07".repeat(32))))
    }

    @Test
    fun tooShortIsNothingSealed() {
        assertNull(Seal.open(ByteArray(32), ByteArray(11)))
        assertEquals(0, Seal.open(ByteArray(32), ByteArray(12))!!.size)
    }
}
