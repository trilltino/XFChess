package com.trilltino.xfchess

import com.solana.mobilewalletadapter.clientlib.protocol.JsonRpc20Client
import com.solana.mobilewalletadapter.common.ProtocolContract
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test
import java.util.concurrent.ExecutionException

/** The game decodes these bytes (native_wallet.rs decode_reply); keep both sides in step. */
class WalletRepliesTest {

    @Test
    fun replies_start_with_status_then_kind() {
        assertArrayEquals(byteArrayOf(0, 0, 7, 8), WalletReplies.bytes(byteArrayOf(7, 8)))
        assertArrayEquals(byteArrayOf(0, 1, 'h'.code.toByte(), 'i'.code.toByte()), WalletReplies.text("hi"))
        assertArrayEquals(byteArrayOf(5, 1, 'x'.code.toByte()), WalletReplies.failure(WalletReplies.TIMEOUT, "x"))
    }

    @Test
    fun connect_reply_is_the_json_the_game_parses() {
        val reply = WalletReplies.connected("9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin")
        assertEquals(
            "{\"pubkey\":\"9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin\"}",
            String(reply.copyOfRange(2, reply.size), Charsets.UTF_8),
        )
    }

    @Test
    fun sign_in_reply_is_the_json_the_game_parses() {
        val reply = WalletReplies.signedIn("Key", "bWVz+2FnZQ==", "Sig")
        assertEquals(
            "{\"pubkey\":\"Key\",\"message\":\"bWVz+2FnZQ==\",\"signature\":\"Sig\"}",
            String(reply.copyOfRange(2, reply.size), Charsets.UTF_8),
        )
    }

    @Test
    fun a_wallet_that_cannot_sign_in_differs_from_one_that_declined() {
        val params = JsonRpc20Client.JsonRpc20RemoteException(-32602, "bad params", null)
        assertEquals(true, WalletBridge.signInUnsupported(ExecutionException(params)))
        val declined = JsonRpc20Client.JsonRpc20RemoteException(ProtocolContract.ERROR_NOT_SIGNED, "declined", null)
        assertEquals(false, WalletBridge.signInUnsupported(ExecutionException(declined)))
    }

    @Test
    fun a_declined_request_is_reported_as_rejected_even_when_wrapped() {
        val declined = JsonRpc20Client.JsonRpc20RemoteException(ProtocolContract.ERROR_NOT_SIGNED, "declined", null)
        val reply = WalletBridge.classifyMwaFailure("failed", ExecutionException(declined))
        assertEquals(WalletReplies.REJECTED.toByte(), reply[0])
    }

    @Test
    fun a_refused_authorization_is_not_called_a_decline() {
        val refused = JsonRpc20Client.JsonRpc20RemoteException(ProtocolContract.ERROR_AUTHORIZATION_FAILED, "no", null)
        val reply = WalletBridge.classifyMwaFailure("Auth token invalid", ExecutionException(refused))
        assertEquals(WalletReplies.NOT_AUTHORIZED.toByte(), reply[0])
    }

    @Test
    fun a_wallet_without_devnet_or_a_method_is_unsupported() {
        val cluster = JsonRpc20Client.JsonRpc20RemoteException(ProtocolContract.ERROR_CLUSTER_NOT_SUPPORTED, "no", null)
        assertEquals(WalletReplies.UNSUPPORTED.toByte(), WalletBridge.classifyMwaFailure(null, cluster)[0])
        val method = JsonRpc20Client.JsonRpc20RemoteException(-32601, "method not found", null)
        assertEquals(WalletReplies.UNSUPPORTED.toByte(), WalletBridge.classifyMwaFailure(null, method)[0])
    }

    @Test
    fun other_failures_keep_their_message() {
        val reply = WalletBridge.classifyMwaFailure("socket closed", RuntimeException("socket closed"))
        assertEquals(WalletReplies.ERROR.toByte(), reply[0])
        assertEquals("socket closed", String(reply.copyOfRange(2, reply.size), Charsets.UTF_8))
    }

    @Test
    fun a_cancelled_google_sign_in_is_rejected() {
        assertEquals(
            WalletReplies.REJECTED.toByte(),
            WalletBridge.classifyPrivyFailure(RuntimeException("User cancelled the flow"))[0],
        )
    }

    @Test
    fun op_numbers_match_the_game() {
        assertEquals(listOf(1, 2, 3, 4, 5, 6), listOf(
            WalletOps.CONNECT, WalletOps.SIGN_MESSAGE, WalletOps.SIGN_TRANSACTION,
            WalletOps.SIGN_AND_SEND, WalletOps.DISCONNECT, WalletOps.AVAILABLE,
        ))
        assertEquals(1, WalletOps.PROVIDER_MWA)
        assertEquals(2, WalletOps.PROVIDER_PRIVY)
    }
}
