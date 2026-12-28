package com.trilltino.xfchess

import android.content.Context
import android.net.Uri
import android.os.Looper
import android.util.Log
import com.funkatronics.encoders.Base58
import com.solana.mobilewalletadapter.clientlib.ActivityResultSender
import com.solana.mobilewalletadapter.clientlib.ConnectionIdentity
import com.solana.mobilewalletadapter.clientlib.MobileWalletAdapter
import com.solana.mobilewalletadapter.clientlib.Solana
import com.solana.mobilewalletadapter.clientlib.TransactionResult
import com.solana.mobilewalletadapter.clientlib.protocol.JsonRpc20Client
import com.solana.mobilewalletadapter.common.ProtocolContract
import com.solana.mobilewalletadapter.common.signin.SignInWithSolana
import io.privy.auth.oAuth.OAuthProvider
import io.privy.logging.PrivyLogLevel
import io.privy.sdk.Privy
import io.privy.sdk.PrivyConfig
import io.privy.wallet.solana.EmbeddedSolanaWallet
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import java.util.Base64

/**
 * Wallet requests from the game (MainActivity.walletRequest). The game blocks a
 * background thread on each call; the wallet work runs on the main thread, where
 * Mobile Wallet Adapter launches the wallet app and Privy opens Google sign-in.
 */
class WalletBridge(private val context: Context, private val sender: ActivityResultSender) {

    private val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    private val mwa = MobileWalletAdapter(
        connectionIdentity = ConnectionIdentity(
            identityUri = Uri.parse(IDENTITY_URI),
            iconUri = Uri.parse(ICON_PATH),
            identityName = IDENTITY_NAME,
        ),
    ).apply {
        // Wagers run on devnet; the wallet must sign for, and send to, devnet.
        blockchain = Solana.Devnet
        authToken = prefs.getString(KEY_MWA_TOKEN, null)
    }

    fun handleBlocking(op: Int, provider: Int, payload: ByteArray): ByteArray {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            // Blocking the main thread would deadlock the wallet launch below.
            return WalletReplies.failure(WalletReplies.ERROR, "Wallet requests must not run on the main thread")
        }
        return try {
            runBlocking {
                withTimeoutOrNull(TIMEOUT_MS) {
                    withContext(Dispatchers.Main) { dispatch(op, provider, payload) }
                } ?: WalletReplies.failure(WalletReplies.TIMEOUT, "The wallet did not answer in time")
            }
        } catch (t: Throwable) {
            Log.w(TAG, "Wallet request $op failed", t)
            WalletReplies.failure(WalletReplies.ERROR, t.message ?: t.toString())
        }
    }

    private suspend fun dispatch(op: Int, provider: Int, payload: ByteArray): ByteArray =
        when (provider) {
            WalletOps.PROVIDER_MWA -> mwaRequest(op, payload)
            WalletOps.PROVIDER_PRIVY -> privyRequest(op, payload)
            else -> WalletReplies.failure(WalletReplies.UNSUPPORTED, "Unknown wallet provider $provider")
        }

    // ---- Mobile Wallet Adapter (Phantom, Solflare, Seed Vault, ...) ----

    private suspend fun mwaRequest(op: Int, payload: ByteArray): ByteArray {
        // Connecting asks the wallet afresh. A saved token the wallet no longer accepts
        // would otherwise fail every attempt, with no way out but reinstalling.
        if (op == WalletOps.CONNECT || op == WalletOps.SIGN_IN) forgetMwaToken()
        val hadToken = mwa.authToken != null
        val reply = mwaOnce(op, payload)
        // A wallet that forgot this app refuses the saved token; start over once.
        if (reply.first() == WalletReplies.NOT_AUTHORIZED.toByte() && hadToken) {
            Log.i(TAG, "Saved wallet authorization refused; asking again")
            forgetMwaToken()
            return mwaOnce(op, payload)
        }
        return reply
    }

    private suspend fun mwaOnce(op: Int, payload: ByteArray): ByteArray = when (op) {
        WalletOps.AVAILABLE -> WalletReplies.bytes(byteArrayOf(1))
        WalletOps.CONNECT -> mwaResult(mwa.connect(sender)) { _, auth ->
            val key = auth.accounts.firstOrNull()?.publicKey
            if (key == null) {
                WalletReplies.failure(WalletReplies.ERROR, "The wallet authorized no account")
            } else {
                WalletReplies.connected(Base58.encodeToString(key))
            }
        }
        WalletOps.SIGN_IN -> signIn(payload)
        WalletOps.SIGN_MESSAGE -> mwaResult(
            mwa.transact(sender) { auth ->
                val key = auth.accounts.firstOrNull()?.publicKey
                    ?: throw IllegalStateException("The wallet authorized no account")
                signMessagesDetached(arrayOf(payload), arrayOf(key))
            },
        ) { signed, _ -> WalletReplies.bytes(signed.messages.first().signatures.first()) }
        WalletOps.SIGN_TRANSACTION -> mwaResult(
            mwa.transact(sender) { signTransactions(arrayOf(payload)) },
        ) { signed, _ -> WalletReplies.bytes(signed.signedPayloads.first()) }
        WalletOps.SIGN_AND_SEND -> mwaResult(
            mwa.transact(sender) { signAndSendTransactions(arrayOf(payload)) },
        ) { sent, _ -> WalletReplies.bytes(sent.signatures.first()) }
        WalletOps.DISCONNECT -> {
            // Only forget the authorization here; deauthorizing would bring the wallet
            // app to the front just to log out.
            forgetMwaToken()
            WalletReplies.bytes(ByteArray(0))
        }
        else -> WalletReplies.failure(WalletReplies.UNSUPPORTED, "Unknown wallet request $op")
    }

    /**
     * Connect and Sign In With Solana in one approval. [payload] is the JSON
     * `{"nonce": ..., "issuedAt": ...}` the server issued. A wallet without sign-in support
     * is asked to sign the same message in the same visit, by the client library itself.
     */
    private suspend fun signIn(payload: ByteArray): ByteArray {
        val request = JSONObject(String(payload, Charsets.UTF_8))
        val identity = Uri.parse(IDENTITY_URI)
        val result = mwa.signIn(
            sender,
            SignInWithSolana.Payload(
                identity.host, null, SIGN_IN_STATEMENT, identity, "1", null,
                request.getString("nonce"), request.getString("issuedAt"), null, null, null, null,
            ),
        )
        if (result is TransactionResult.Failure && signInUnsupported(result.e)) {
            Log.i(TAG, "Wallet cannot sign in: ${result.message}", result.e)
            return WalletReplies.failure(WalletReplies.UNSUPPORTED, "Sign In With Solana")
        }
        return mwaResult(result) { signed, auth ->
            // Later signatures come from the first account, so it must be the one signed in.
            val first = auth.accounts.firstOrNull()?.publicKey
            if (first == null || !first.contentEquals(signed.publicKey)) {
                WalletReplies.failure(WalletReplies.UNSUPPORTED, "Sign In With Solana for this account")
            } else {
                WalletReplies.signedIn(
                    Base58.encodeToString(signed.publicKey),
                    Base64.getEncoder().encodeToString(signed.signedMessage),
                    Base58.encodeToString(signed.signature),
                )
            }
        }
    }

    private fun <T> mwaResult(
        result: TransactionResult<T>,
        onSuccess: (T, com.solana.mobilewalletadapter.clientlib.protocol.MobileWalletAdapterClient.AuthorizationResult) -> ByteArray,
    ): ByteArray = when (result) {
        is TransactionResult.Success -> {
            result.authResult.authToken?.let { saveMwaToken(it) }
            onSuccess(result.payload, result.authResult)
        }
        is TransactionResult.NoWalletFound ->
            WalletReplies.failure(WalletReplies.NO_WALLET, "No Mobile Wallet Adapter wallet is installed")
        is TransactionResult.Failure -> {
            // The wallet's own words: the game shows a friendlier text.
            Log.w(TAG, "Wallet app answered with a failure: ${result.message}", result.e)
            classifyMwaFailure(result.message, result.e)
        }
    }

    private fun saveMwaToken(token: String) {
        prefs.edit().putString(KEY_MWA_TOKEN, token).apply()
    }

    private fun forgetMwaToken() {
        mwa.authToken = null
        prefs.edit().remove(KEY_MWA_TOKEN).apply()
    }

    // ---- Privy embedded wallet ("Continue with Google") ----

    private suspend fun privyRequest(op: Int, payload: ByteArray): ByteArray {
        if (op == WalletOps.AVAILABLE) {
            return WalletReplies.bytes(byteArrayOf(if (privyConfigured()) 1 else 0))
        }
        val privy = privy()
            ?: return WalletReplies.failure(WalletReplies.UNSUPPORTED, "Google sign-in is not set up in this build")
        // Waits for the SDK to finish starting.
        privy.getAuthState()
        if (op == WalletOps.DISCONNECT) {
            privy.logout()
            return WalletReplies.bytes(ByteArray(0))
        }
        val wallet = when (op) {
            WalletOps.CONNECT -> privyWalletAfterLogin(privy)
            else -> privy.getUser()?.embeddedSolanaWallets?.firstOrNull()?.let { Result.success(it) }
                ?: Result.failure(IllegalStateException("Signed out of Google; connect again"))
        }.getOrElse { return classifyPrivyFailure(it) }

        return when (op) {
            WalletOps.CONNECT -> WalletReplies.connected(wallet.address)
            WalletOps.SIGN_MESSAGE -> wallet.provider.signMessage(payload)
                .fold({ WalletReplies.text(it) }, { classifyPrivyFailure(it) })
            // The game sends Privy-signed transactions itself, through its own RPC.
            WalletOps.SIGN_TRANSACTION, WalletOps.SIGN_AND_SEND -> wallet.provider.signTransaction(payload)
                .fold({ WalletReplies.text(it) }, { classifyPrivyFailure(it) })
            else -> WalletReplies.failure(WalletReplies.UNSUPPORTED, "Unknown wallet request $op")
        }
    }

    private suspend fun privyWalletAfterLogin(privy: Privy): Result<EmbeddedSolanaWallet> {
        val user = privy.getUser()
            ?: privy.oAuth.login(OAuthProvider.Google, PRIVY_URL_SCHEME).getOrElse { return Result.failure(it) }
        return user.embeddedSolanaWallets.firstOrNull()?.let { Result.success(it) }
            ?: user.createSolanaWallet()
    }

    private fun privy(): Privy? {
        if (!privyConfigured()) return null
        return PrivyHolder.get(context.applicationContext)
    }

    companion object {
        private const val TAG = "XFChessWallet"
        private const val PREFS = "xfchess_wallet"
        private const val KEY_MWA_TOKEN = "mwa_auth_token"
        // The wallet shows this name and icon on its approval screens.
        // Its host must serve /.well-known/assetlinks.json naming this app's certificate, and
        // the server expects it in sign-in messages (services/backend/src/signing/siws.rs).
        const val IDENTITY_URI = "https://xfchess.com"
        // Relative to IDENTITY_URI; a file the website really serves.
        const val ICON_PATH = "apple-touch-icon.png"
        const val SIGN_IN_STATEMENT = "Sign in to XFChess."
        const val IDENTITY_NAME = "XFChess"
        // Must match the PrivyRedirectActivity intent filter and the Privy dashboard.
        const val PRIVY_URL_SCHEME = "xfchess-privy"
        // Longer than any approval should take; the game gives up after this.
        private const val TIMEOUT_MS = 120_000L

        fun privyConfigured(): Boolean =
            BuildConfig.PRIVY_APP_ID.isNotBlank() && BuildConfig.PRIVY_CLIENT_ID.isNotBlank()

        /** Map an MWA failure to a reply status, looking through wrapped causes. */
        fun classifyMwaFailure(message: String?, error: Throwable?): ByteArray {
            var cause: Throwable? = error
            while (cause != null) {
                if (cause is JsonRpc20Client.JsonRpc20RemoteException) {
                    return when (cause.code) {
                        ProtocolContract.ERROR_NOT_SIGNED ->
                            WalletReplies.failure(WalletReplies.REJECTED, "Declined in the wallet")
                        // Sent when the person declines, but also when the wallet itself
                        // refuses, so do not claim that they declined.
                        ProtocolContract.ERROR_AUTHORIZATION_FAILED ->
                            WalletReplies.failure(WalletReplies.NOT_AUTHORIZED, NOT_AUTHORIZED_TEXT)
                        ProtocolContract.ERROR_CLUSTER_NOT_SUPPORTED ->
                            WalletReplies.failure(
                                WalletReplies.UNSUPPORTED,
                                "devnet. Switch the wallet to devnet (Phantom: Settings > Developer settings > Testnet mode)",
                            )
                        JSON_RPC_METHOD_NOT_FOUND ->
                            WalletReplies.failure(WalletReplies.UNSUPPORTED, "this kind of signature")
                        else -> WalletReplies.failure(WalletReplies.ERROR, cause.message ?: "Wallet error ${cause.code}")
                    }
                }
                cause = cause.cause
            }
            return WalletReplies.failure(WalletReplies.ERROR, message ?: error?.message ?: "Wallet error")
        }

        /** Whether a sign-in failed because the wallet cannot do it, not because of the person. */
        fun signInUnsupported(error: Throwable?): Boolean =
            generateSequence(error) { it.cause }.any {
                it is JsonRpc20Client.JsonRpc20RemoteException &&
                    (it.code == JSON_RPC_METHOD_NOT_FOUND || it.code == JSON_RPC_INVALID_PARAMS) ||
                    it is JsonRpc20Client.JsonRpc20InvalidResponseException
            }

        fun classifyPrivyFailure(error: Throwable): ByteArray {
            val text = error.message ?: error.toString()
            return if (text.contains("cancel", ignoreCase = true)) {
                WalletReplies.failure(WalletReplies.REJECTED, "Google sign-in was cancelled")
            } else {
                WalletReplies.failure(WalletReplies.ERROR, text)
            }
        }

        private const val JSON_RPC_METHOD_NOT_FOUND = -32601
        private const val JSON_RPC_INVALID_PARAMS = -32602
        private const val NOT_AUTHORIZED_TEXT =
            "The wallet did not authorize XFChess. If you did not decline, unlock the wallet, " +
                "switch it to devnet (Phantom: Settings > Developer settings > Testnet mode) and try again."
    }
}

/** Privy may be initialized once per process. */
private object PrivyHolder {
    @Volatile private var instance: Privy? = null

    @Synchronized
    fun get(appContext: Context): Privy = instance ?: Privy.init(
        appContext,
        PrivyConfig(
            appId = BuildConfig.PRIVY_APP_ID,
            appClientId = BuildConfig.PRIVY_CLIENT_ID,
            logLevel = PrivyLogLevel.WARNING,
        ),
    ).also { instance = it }
}
