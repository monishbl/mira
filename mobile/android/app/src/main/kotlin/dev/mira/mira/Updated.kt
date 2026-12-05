package dev.mira.mira

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import android.util.Log

/**
 * After an update Android stops the app; bring it back (it's a control deck,
 * usually the only thing on screen). If the system won't let it start from
 * the background, leave a notification that opens it.
 */
class Updated : BroadcastReceiver() {
    override fun onReceive(c: Context, i: Intent) {
        if (i.action != Intent.ACTION_MY_PACKAGE_REPLACED) return
        // Updated while dark for the PC: the user's screen timeout back
        // even if Mira can't reopen.
        ScreenTimeout.restore(c)
        val open = Intent(c, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        try {
            c.startActivity(open)
        } catch (e: Exception) {
            Log.i("MiraUpdate", "can't reopen directly: $e")
        }
        val nm = c.getSystemService(NotificationManager::class.java) ?: return
        if (Build.VERSION.SDK_INT >= 26) {
            nm.createNotificationChannel(NotificationChannel("updated", "App updated", NotificationManager.IMPORTANCE_HIGH))
        }
        val pi = PendingIntent.getActivity(c, 0, open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        val n = (if (Build.VERSION.SDK_INT >= 26) android.app.Notification.Builder(c, "updated") else @Suppress("DEPRECATION") android.app.Notification.Builder(c))
            .setSmallIcon(android.R.drawable.stat_sys_download_done)
            .setContentTitle("Mira updated")
            .setContentText("Tap to open")
            .setContentIntent(pi)
            .setAutoCancel(true)
            .setTimeoutAfter(60_000)
            .build()
        nm.notify(7, n)
    }
}
