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

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        stayAwake()
        askToRunFreely()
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

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        media = MediaPlugin(this, flutterEngine.dartExecutor.binaryMessenger)
        updater = Updater(this, flutterEngine.dartExecutor.binaryMessenger)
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
        UsbLink.start(this)
        media?.onResume() // after a call: mic and camera come back
    }

    private fun accessoryOf(i: Intent?): UsbAccessory? {
        if (i?.action != UsbManager.ACTION_USB_ACCESSORY_ATTACHED) return null
        return if (Build.VERSION.SDK_INT >= 33) i.getParcelableExtra(UsbManager.EXTRA_ACCESSORY, UsbAccessory::class.java)
        else @Suppress("DEPRECATION") i.getParcelableExtra(UsbManager.EXTRA_ACCESSORY)
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        media?.onPermissionResult(requestCode, grantResults)
    }

    override fun onDestroy() {
        media?.stopAll()
        super.onDestroy()
    }
}
