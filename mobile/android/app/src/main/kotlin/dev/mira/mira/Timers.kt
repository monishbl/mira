package dev.mira.mira

import android.app.AlarmManager
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.media.AudioAttributes
import android.net.Uri
import android.os.Build
import android.util.Log
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel

/**
 * The phone's timers and pomodoros while Mira isn't in front: an Android
 * alarm per running one, which posts a notification with Mira's own chime.
 *
 * No alarm permission: on time where Android allows that anyway (Android 11
 * and older, or Mira exempt from battery optimisation, which it asks for),
 * else an inexact alarm, which Android may hold back for some minutes while
 * the phone sleeps. (Mira's background service usually keeps the app itself
 * going, and then Dart calls "ring" when the time is up.) Alarms don't
 * survive a restart of the phone.
 *
 * Channel "mira/timers":
 *   set {alarms: [{id, at, title, text}]} → exactly these are due (at: epoch ms)
 *   ring {id, title, text} → its notification now
 */
class Timers(private val context: Context, messenger: BinaryMessenger) {
    init {
        MethodChannel(messenger, "mira/timers").setMethodCallHandler { call, result ->
            when (call.method) {
                "set" -> {
                    set(call.argument<List<Map<String, Any?>>>("alarms") ?: emptyList())
                    result.success(null)
                }
                "ring" -> {
                    notify(context, call.argument<String>("id") ?: "", call.argument<String>("title") ?: "", call.argument<String>("text") ?: "")
                    result.success(null)
                }
                else -> result.notImplemented()
            }
        }
    }

    private fun set(alarms: List<Map<String, Any?>>) {
        val am = context.getSystemService(AlarmManager::class.java) ?: return
        val prefs = context.getSharedPreferences("mira-native", Context.MODE_PRIVATE)
        val ids = alarms.mapNotNull { it["id"] as? String }.toSet()
        for (old in prefs.getStringSet("timers", emptySet()).orEmpty() - ids) {
            PendingIntent.getBroadcast(context, 0, intent(old), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_NO_CREATE)?.let {
                am.cancel(it)
                it.cancel()
            }
        }
        prefs.edit().putStringSet("timers", ids).apply()
        for (a in alarms) {
            val id = a["id"] as? String ?: continue
            val at = (a["at"] as? Number)?.toLong() ?: continue
            val i = intent(id).putExtra("title", a["title"] as? String).putExtra("text", a["text"] as? String)
            val pi = PendingIntent.getBroadcast(context, 0, i, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
            val exact = Build.VERSION.SDK_INT < 31 || am.canScheduleExactAlarms()
            try {
                if (exact) am.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pi)
                else am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pi)
            } catch (e: SecurityException) {
                Log.i("MiraTimers", "no exact alarms: $e")
                am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pi)
            }
        }
    }

    /** One alarm per timer: the id is part of what makes the intent its own. */
    private fun intent(id: String) = Intent(context, TimerAlarm::class.java).setData(Uri.fromParts("mira-timer", id, null))

    companion object {
        private const val CHANNEL = "timers"

        /** When each timer rang last: its alarm and Dart's "ring" may both
         *  come within a moment of each other (main thread only). */
        private val rang = HashMap<String, Long>()

        fun notify(c: Context, id: String, title: String, text: String) {
            val now = android.os.SystemClock.elapsedRealtime()
            if (rang.put(id, now)?.let { now - it < 3000 } == true) return
            val nm = c.getSystemService(NotificationManager::class.java) ?: return
            val sound = Uri.parse("android.resource://${c.packageName}/${R.raw.fb_chime}")
            val attrs = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ALARM).setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build()
            val buzz = longArrayOf(0, 300, 200, 300, 200, 300)
            val b = if (Build.VERSION.SDK_INT >= 26) {
                nm.createNotificationChannel(NotificationChannel(CHANNEL, "Timers", NotificationManager.IMPORTANCE_HIGH).apply {
                    setSound(sound, attrs)
                    enableVibration(true)
                    vibrationPattern = buzz
                })
                android.app.Notification.Builder(c, CHANNEL)
            } else {
                @Suppress("DEPRECATION")
                android.app.Notification.Builder(c).setSound(sound, attrs).setVibrate(buzz).setPriority(android.app.Notification.PRIORITY_HIGH)
            }
            val open = PendingIntent.getActivity(
                c, 0, Intent(c, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            nm.notify(
                id, 8,
                b.setSmallIcon(R.drawable.ic_timer)
                    .setContentTitle(title)
                    .setContentText(text)
                    .setCategory(android.app.Notification.CATEGORY_ALARM)
                    .setContentIntent(open)
                    .setAutoCancel(true)
                    .build(),
            )
        }
    }
}

/** A timer's alarm. In front, Mira rings by itself. */
class TimerAlarm : BroadcastReceiver() {
    override fun onReceive(c: Context, i: Intent) {
        if (MainActivity.inFront) return
        Timers.notify(c, i.data?.schemeSpecificPart ?: "", i.getStringExtra("title") ?: "", i.getStringExtra("text") ?: "")
    }
}
