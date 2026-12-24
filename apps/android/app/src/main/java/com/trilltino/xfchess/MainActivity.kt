package com.trilltino.xfchess

import android.os.Build.VERSION
import android.os.Build.VERSION_CODES
import android.os.Bundle
import android.view.View
import android.view.WindowManager
import androidx.annotation.Keep
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import com.google.androidgamesdk.GameActivity
import com.solana.mobilewalletadapter.clientlib.ActivityResultSender

/** GameActivity host setup follows the android-activity reference integration. */
class MainActivity : GameActivity() {

    lateinit var activityResultSender: ActivityResultSender
    private lateinit var wallets: WalletBridge

    companion object {
        init {
            // Match Cargo’s lib name and android.app.lib_name in the manifest.
            System.loadLibrary("xfchess_app")
        }
    }

    private fun hideSystemUI() {
        if (VERSION.SDK_INT >= VERSION_CODES.P) {
            window.attributes.layoutInDisplayCutoutMode =
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
        }
        val decorView: View = window.decorView
        val controller = WindowInsetsControllerCompat(window, decorView)
        controller.hide(WindowInsetsCompat.Type.systemBars())
        controller.hide(WindowInsetsCompat.Type.displayCutout())
        controller.systemBarsBehavior =
            WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        WindowCompat.setDecorFitsSystemWindows(window, false)
        hideSystemUI()

        // MWA registers an Activity Result launcher in this constructor. It
        // must happen before onStart, otherwise Android rejects registration.
        activityResultSender = ActivityResultSender(this)
        wallets = WalletBridge(this, activityResultSender)

        super.onCreate(savedInstanceState)
    }

    /** The bars come back with the wallet app or a notification; hide them again on return. */
    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) {
            hideSystemUI()
        }
    }

    /**
     * Pixels the camera cutout covers at one screen edge (0 left, 1 top, 2 right, 3 bottom).
     * Called by the game (platform/android/mod.rs cutout_insets) from its own thread.
     */
    @Keep
    @Suppress("unused")
    fun cutoutInset(edge: Int): Int {
        val cutout = display?.cutout ?: return 0
        return when (edge) {
            0 -> cutout.safeInsetLeft
            1 -> cutout.safeInsetTop
            2 -> cutout.safeInsetRight
            else -> cutout.safeInsetBottom
        }
    }

    /**
     * Called by the game (platform/android/mod.rs wallet_request) from a background
     * thread; blocks until the wallet answers. See WalletReplies for the reply format.
     */
    @Keep
    @Suppress("unused")
    fun walletRequest(op: Int, provider: Int, payload: ByteArray): ByteArray =
        wallets.handleBlocking(op, provider, payload)
}
