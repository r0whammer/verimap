package io.github.r0whammer.verimap

import android.content.Intent
import android.os.Bundle
import android.os.Process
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

    /**
     * Ends the whole app. The Rust side (winit 0.30) keeps running when Android
     * takes the activity away, and super.onDestroy would wait for it forever.
     * Android also does this while the app is in use, to apply a new setting.
     * Then the app starts again.
     */
    override fun onDestroy() {
        if (isChangingConfigurations) {
            startActivity(Intent.makeRestartActivityTask(componentName))
        }
        Process.killProcess(Process.myPid())
    }

    companion object {
        init {
            System.loadLibrary("verimap_android")
        }
    }
}
