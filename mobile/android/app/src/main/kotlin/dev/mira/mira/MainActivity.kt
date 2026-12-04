package dev.mira.mira

import android.content.Intent
import android.hardware.usb.UsbAccessory
import android.hardware.usb.UsbManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import android.view.WindowManager
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine

class MainActivity : FlutterActivity() {
    private var media: MediaPlugin? = null
    private var updater: Updater? = null
    private var feedback: Feedback? = null
    private var speech: Speech? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        stayAwake()
        applyFrameRate()
        askToRunFreely()
    }

    /**
     * The rate Dart asked for last (its idle 60 or your rate), saved or not.
     * onResume re-applies this, not the saved choice: re-applying the saved
     * 120 while Dart still believed it had asked for 60 left the display
     * (and the dimmed screensaver) stuck at 120 Hz until the next touch.
     */
    private var wantFps: Float? = null

    /**
     * Ask for the panel's fast refresh rate. Some phones (ColorOS) hold
     * apps at 60 Hz unless the window asks for a faster display mode.
     * [fps] null: the current wanted rate, else the saved choice (default 120).
     */
    fun applyFrameRate(fps: Float? = null, save: Boolean = true) {
        val prefs = getSharedPreferences("mira-native", MODE_PRIVATE)
        if (fps != null) wantFps = fps
        val want = fps ?: wantFps ?: prefs.getFloat("fps", 120f)
        if (fps != null && save) prefs.edit().putFloat("fps", fps).apply()
        @Suppress("DEPRECATION")
        val d = (if (Build.VERSION.SDK_INT >= 30) display else windowManager.defaultDisplay) ?: return
        val cur = d.mode
        val pick = d.supportedModes
            .filter { it.physicalWidth == cur.physicalWidth && it.physicalHeight == cur.physicalHeight }
            .minByOrNull { kotlin.math.abs(it.refreshRate - want) } ?: return
        val a = window.attributes
        if (a.preferredDisplayModeId == pick.modeId) return
        a.preferredDisplayModeId = pick.modeId
        a.preferredRefreshRate = pick.refreshRate
        window.attributes = a
    }

    /** A desk panel: the screen stays on while Mira is in front. */
    private fun stayAwake() {
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
    }

    /**
     * Once: ask Android not to put Mira to sleep or kill it to save battery
     * (one system prompt). Phones with their own battery managers may also
     * need "Allow background activity" in Mira's app settings.
     */
    private fun askToRunFreely() {
        val prefs = getSharedPreferences("mira-native", MODE_PRIVATE)
        if (prefs.getBoolean("asked_battery", false)) return
        val pm = getSystemService(POWER_SERVICE) as PowerManager
        if (pm.isIgnoringBatteryOptimizations(packageName)) return
        prefs.edit().putBoolean("asked_battery", true).apply()
        try {
            @Suppress("BatteryLife") // an always-on panel is exactly the allowed use
            startActivity(Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:$packageName")))
        } catch (_: Exception) {
        }
    }

    /** Screensaver: dim the backlight (0..1); negative = the system's own. */
    fun setBacklight(level: Float) {
        val a = window.attributes
        if (a.screenBrightness == level) return
        a.screenBrightness = level
        window.attributes = a
    }

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        media = MediaPlugin(this, flutterEngine.dartExecutor.binaryMessenger, flutterEngine.renderer)
        updater = Updater(this, flutterEngine.dartExecutor.binaryMessenger)
        feedback = Feedback(this, flutterEngine.dartExecutor.binaryMessenger)
        speech = Speech(this, flutterEngine.dartExecutor.binaryMessenger)
        UsbLink.attached(this, accessoryOf(intent))
    }

    // Plugged in while open (singleTop): the PC's accessory arrives here.
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        UsbLink.attached(this, accessoryOf(intent))
    }

    override fun onResume() {
        super.onResume()
        stayAwake()
        applyFrameRate()
        UsbLink.start(this)
        Locks.foreground(this, true)
        media?.onResume() // after a call: mic and camera come back
    }

    // Behind another app or screen off: Wi-Fi low-latency mode no longer
    // applies, and only streaming keeps the CPU awake (see Locks).
    override fun onPause() {
        Locks.foreground(this, false)
        super.onPause()
    }

    private fun accessoryOf(i: Intent?): UsbAccessory? {
        if (i?.action != UsbManager.ACTION_USB_ACCESSORY_ATTACHED) return null
        return if (Build.VERSION.SDK_INT >= 33) i.getParcelableExtra(UsbManager.EXTRA_ACCESSORY, UsbAccessory::class.java)
        else @Suppress("DEPRECATION") i.getParcelableExtra(UsbManager.EXTRA_ACCESSORY)
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        media?.onPermissionResult(requestCode, grantResults)
        speech?.onPermissionResult(requestCode, grantResults)
    }

    override fun onDestroy() {
        Locks.foreground(this, false)
        media?.stopAll()
        feedback?.release()
        updater?.release()
        speech?.release()
        super.onDestroy()
    }
}
