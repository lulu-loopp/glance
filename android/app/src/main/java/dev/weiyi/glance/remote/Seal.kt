package dev.weiyi.glance.remote

import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

/**
 * What a paired PC holds for this phone to take, sealed on the way as its page's is (see the helper's `seal`): its
 * phone channel is plain HTTP, and what crosses it may be read by anyone on the network. Each thing is enciphered
 * with ChaCha20 (RFC 8439, its counter from 0) under a key made from the one paired by, beginning with a number used
 * once. Whether it is what was sealed is the answer's signature's to say, over the sealed bytes. (Written out here:
 * the system's own ChaCha20 begins with Android 9.)
 */
object Seal {
    /** How long the number used once is that each sealed thing begins with. */
    const val NONCE = 12

    /** The key what is held is sealed with, of the PC paired by [paired] (its key, in hex): made from it, never it. */
    fun key(paired: String): ByteArray = Mac.getInstance("HmacSHA256").apply { init(SecretKeySpec(unhex(paired), "HmacSHA256")) }.doFinal("glance transfer".toByteArray())

    /** The bytes [text] writes in hex: none of what is no hex. */
    fun unhex(text: String): ByteArray {
        val bytes = ByteArray(text.length / 2)
        for (at in bytes.indices) bytes[at] = text.substring(2 * at, 2 * at + 2).toIntOrNull(16)?.toByte() ?: return ByteArray(0)
        return bytes
    }

    /** What [sealed] was, under [key]: none where it is too short to be sealed. */
    fun open(key: ByteArray, sealed: ByteArray): ByteArray? {
        if (sealed.size < NONCE || key.size != 32) return null
        val words = IntArray(16)
        words[0] = 0x61707865
        words[1] = 0x3320646e
        words[2] = 0x79622d32
        words[3] = 0x6b206574
        for (at in 0 until 8) words[4 + at] = little(key, 4 * at)
        for (at in 0 until 3) words[13 + at] = little(sealed, 4 * at)
        val plain = sealed.copyOfRange(NONCE, sealed.size)
        val stream = ByteArray(64)
        var counter = 0
        var at = 0
        while (at < plain.size) {
            words[12] = counter++
            block(words, stream)
            for (byte in 0 until minOf(64, plain.size - at)) plain[at + byte] = (plain[at + byte].toInt() xor stream[byte].toInt()).toByte()
            at += 64
        }
        return plain
    }

    private fun little(bytes: ByteArray, at: Int): Int =
        (bytes[at].toInt() and 0xff) or ((bytes[at + 1].toInt() and 0xff) shl 8) or ((bytes[at + 2].toInt() and 0xff) shl 16) or ((bytes[at + 3].toInt() and 0xff) shl 24)

    /** One block of the cipher's stream, of the state [words], into [out]. */
    private fun block(words: IntArray, out: ByteArray) {
        val x = words.copyOf()
        fun quarter(a: Int, b: Int, c: Int, d: Int) {
            x[a] += x[b]
            x[d] = Integer.rotateLeft(x[d] xor x[a], 16)
            x[c] += x[d]
            x[b] = Integer.rotateLeft(x[b] xor x[c], 12)
            x[a] += x[b]
            x[d] = Integer.rotateLeft(x[d] xor x[a], 8)
            x[c] += x[d]
            x[b] = Integer.rotateLeft(x[b] xor x[c], 7)
        }
        repeat(10) {
            // (The columns, then the diagonals.)
            quarter(0, 4, 8, 12)
            quarter(1, 5, 9, 13)
            quarter(2, 6, 10, 14)
            quarter(3, 7, 11, 15)
            quarter(0, 5, 10, 15)
            quarter(1, 6, 11, 12)
            quarter(2, 7, 8, 13)
            quarter(3, 4, 9, 14)
        }
        for (at in 0 until 16) {
            val word = x[at] + words[at]
            out[4 * at] = word.toByte()
            out[4 * at + 1] = (word ushr 8).toByte()
            out[4 * at + 2] = (word ushr 16).toByte()
            out[4 * at + 3] = (word ushr 24).toByte()
        }
    }
}
