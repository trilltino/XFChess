package com.trilltino.xfchess

/**
 * The reply format the game reads (see crates/xfchess-client-bevy/src/platform/native_wallet.rs):
 * one status byte, one kind byte (0 raw bytes, 1 UTF-8 text), then the payload.
 */
object WalletReplies {
    const val OK = 0
    const val REJECTED = 1
    const val NO_WALLET = 2
    const val UNSUPPORTED = 3
    const val ERROR = 4
    const val TIMEOUT = 5

    /** The wallet refused to authorize the app; the game shows the message as it is. */
    const val NOT_AUTHORIZED = 6

    private const val KIND_BYTES: Byte = 0
    private const val KIND_TEXT: Byte = 1

    fun bytes(payload: ByteArray): ByteArray = byteArrayOf(OK.toByte(), KIND_BYTES) + payload

    fun text(payload: String): ByteArray =
        byteArrayOf(OK.toByte(), KIND_TEXT) + payload.toByteArray(Charsets.UTF_8)

    fun failure(status: Int, message: String): ByteArray =
        byteArrayOf(status.toByte(), KIND_TEXT) + message.toByteArray(Charsets.UTF_8)

    /** `{"pubkey":"<base58>"}`, the connect reply. Base58 never needs escaping. */
    fun connected(pubkeyBase58: String): ByteArray = text("{\"pubkey\":\"$pubkeyBase58\"}")

    /** The sign-in reply: the signed message in base64, the key and signature in base58. */
    fun signedIn(pubkeyBase58: String, messageBase64: String, signatureBase58: String): ByteArray =
        text("{\"pubkey\":\"$pubkeyBase58\",\"message\":\"$messageBase64\",\"signature\":\"$signatureBase58\"}")
}

/** Request numbers, shared with WalletOp in native_wallet.rs. */
object WalletOps {
    const val CONNECT = 1
    const val SIGN_MESSAGE = 2
    const val SIGN_TRANSACTION = 3
    const val SIGN_AND_SEND = 4
    const val DISCONNECT = 5
    const val AVAILABLE = 6
    const val SIGN_IN = 7

    const val PROVIDER_MWA = 1
    const val PROVIDER_PRIVY = 2
}
