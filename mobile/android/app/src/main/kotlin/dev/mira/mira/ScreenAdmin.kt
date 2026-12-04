package dev.mira.mira

import android.app.Activity
import android.app.admin.DeviceAdminReceiver
import android.app.admin.DevicePolicyManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent

/**
 * Optional device admin for "sleep with the PC": its only policy is
 * force-lock, so Mira can turn the screen off at once (DevicePolicyManager
 * .lockNow) instead of waiting for Android's screen timeout. The user
 * grants it from Settings → Display → Turn off at once, and can take it
 * back there (or in Android's device admin apps list).
 */
class ScreenAdmin : DeviceAdminReceiver() {
    companion object {
        private fun component(c: Context) = ComponentName(c, ScreenAdmin::class.java)
        private fun dpm(c: Context) = c.getSystemService(Context.DEVICE_POLICY_SERVICE) as DevicePolicyManager

        fun active(c: Context): Boolean = try {
            dpm(c).isAdminActive(component(c))
        } catch (_: Exception) {
            false
        }

        /** Android's own prompt (the answer shows up in [active] on resume). */
        fun ask(a: Activity) {
            if (active(a)) return
            try {
                a.startActivity(
                    Intent(DevicePolicyManager.ACTION_ADD_DEVICE_ADMIN)
                        .putExtra(DevicePolicyManager.EXTRA_DEVICE_ADMIN, component(a))
                        .putExtra(
                            DevicePolicyManager.EXTRA_ADD_EXPLANATION,
                            "Only so Mira can turn the screen off the moment your PC is locked or asleep. Mira uses nothing else.",
                        )
                )
            } catch (_: Exception) {
            }
        }

        fun drop(c: Context) {
            try {
                if (active(c)) dpm(c).removeActiveAdmin(component(c))
            } catch (_: Exception) {
            }
        }

        /** Screen off now; false if Mira isn't an admin (or Android said no). */
        fun lockNow(c: Context): Boolean {
            if (!active(c)) return false
            return try {
                dpm(c).lockNow()
                true
            } catch (_: Exception) {
                false
            }
        }
    }
}
