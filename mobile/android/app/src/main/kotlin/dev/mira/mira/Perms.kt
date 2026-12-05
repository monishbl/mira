package dev.mira.mira

import android.Manifest
import android.app.Activity
import android.app.admin.DevicePolicyManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings

/**
 * The permissions the setup (and Settings → Permissions) asks for, each a
 * system prompt or a system settings page. Their state is read again when
 * Mira comes back to the front.
 *
 *   notifications  POST_NOTIFICATIONS (Android 13+): the connection notice, AI questions
 *   battery        not battery-optimized: the link lives on with the screen off
 *   overlay        "Display over other apps": comes back by itself (updates, waking with the PC)
 *   writeSettings  "Modify system settings": the screen goes off on time while the PC is away
 */
object Perms {
    private const val NOTIFY_CODE = 7702

    fun status(a: Activity): Map<String, Boolean> = mapOf(
        "notifications" to notifications(a),
        "battery" to battery(a),
        "overlay" to (Build.VERSION.SDK_INT < 29 || Settings.canDrawOverlays(a)),
        "writeSettings" to ScreenTimeout.canWrite(a),
    )

    private fun notifications(c: Context) =
        Build.VERSION.SDK_INT < 33 || c.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED

    private fun battery(c: Context) = try {
        (c.getSystemService(Context.POWER_SERVICE) as PowerManager).isIgnoringBatteryOptimizations(c.packageName)
    } catch (_: Exception) {
        false
    }

    private fun pkg(a: Activity) = Uri.parse("package:${a.packageName}")

    private fun open(a: Activity, vararg intents: Intent) {
        for (i in intents) {
            try {
                a.startActivity(i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                return
            } catch (_: Exception) {
            }
        }
    }

    @Suppress("BatteryLife") // an always-on desk panel is exactly the allowed use
    fun ask(a: Activity, id: String) {
        when (id) {
            "notifications" -> askNotifications(a)
            "battery" -> if (!battery(a)) open(
                a,
                Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, pkg(a)),
                Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS),
            )
            "overlay" -> open(a, Intent(Settings.ACTION_MANAGE_OVERLAY_PERMISSION, pkg(a)))
            "writeSettings" -> open(a, Intent(Settings.ACTION_MANAGE_WRITE_SETTINGS, pkg(a)), appDetails(a))
        }
    }

    /**
     * Android's prompt; once it has been turned down for good (no prompt
     * shows any more), the app's notification settings instead.
     */
    private fun askNotifications(a: Activity) {
        if (notifications(a)) return
        val prefs = a.getSharedPreferences("mira-native", Context.MODE_PRIVATE)
        val askedBefore = prefs.getBoolean("asked_notifications", false)
        if (Build.VERSION.SDK_INT >= 33 && (!askedBefore || a.shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS))) {
            prefs.edit().putBoolean("asked_notifications", true).apply()
            a.requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), NOTIFY_CODE)
            return
        }
        open(
            a,
            Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, a.packageName),
            appDetails(a),
        )
    }

    private fun appDetails(a: Activity) = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, pkg(a))

    /** The app's page in Android's settings (ColorOS, MIUI, One UI keep "background activity" there). */
    fun openAppDetails(a: Activity) = open(a, appDetails(a))

    /**
     * Earlier versions could be a device admin ("Turn off at once"). That's
     * gone; give it up so no stale admin is left in Android's list. (The
     * receiver class no longer exists, so it's named by string.)
     */
    fun dropOldAdmin(c: Context) {
        try {
            val dpm = c.getSystemService(Context.DEVICE_POLICY_SERVICE) as DevicePolicyManager
            val old = ComponentName(c.packageName, "dev.mira.mira.ScreenAdmin")
            if (dpm.isAdminActive(old)) dpm.removeActiveAdmin(old)
        } catch (_: Exception) {
        }
    }
}
