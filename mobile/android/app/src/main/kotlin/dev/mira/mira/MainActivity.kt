package dev.mira.mira

import android.content.Intent
import android.hardware.usb.UsbAccessory
import android.hardware.usb.UsbManager
import android.os.Build
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine

class MainActivity : FlutterActivity() {
    private var media: MediaPlugin? = null
    private var updater: Updater? = null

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
        UsbLink.start(this)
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
