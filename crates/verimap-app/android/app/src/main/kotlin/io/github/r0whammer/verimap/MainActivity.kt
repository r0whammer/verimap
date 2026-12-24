package io.github.r0whammer.verimap

import android.os.Bundle
import android.view.WindowManager
import androidx.core.view.WindowCompat
import com.google.androidgamesdk.GameActivity

/** Hosts the shared Rust app, which draws everything. */
class MainActivity : GameActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Keep clear of the system bars and the on-screen keyboard.
        WindowCompat.setDecorFitsSystemWindows(window, true)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
    }

    companion object {
        init {
            System.loadLibrary("verimap_android")
        }
    }
}
