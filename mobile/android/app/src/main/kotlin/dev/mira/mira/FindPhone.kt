package dev.mira.mira

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.media.AudioAttributes
import android.media.AudioManager
import android.media.MediaPlayer
import android.media.RingtoneManager
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.VibrationEffect
import android.os.Vibrator
import android.util.Log
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel

/**
 * "Find my phone": rings as an alarm does, at full volume, so silent mode
 * doesn't mute it (Do Not Disturb set to "total silence" still does). It
 * stops when the user says so (here, on the notification or on the PC) and
 * by itself after a minute; the alarm volume is put back.
 *
 * Channel "mira/ring": start(from), stop(); calls back "ended".
 */
object FindPhone {
    private const val CHANNEL = "find"
    private const val ID = 9
    private const val FOR_MS = 60_000L
    private val main = Handler(Looper.getMainLooper())
    private val timeUp = Runnable { app?.let { stop(it) } }
    private var app: Context? = null
    private var ch: MethodChannel? = null
    private var player: MediaPlayer? = null
    private var ringing = false

    fun attach(c: Context, messenger: BinaryMessenger) {
        app = c
        // The app was killed while ringing: the volume is still up.
        if (!ringing) restoreVolume(c)
        ch = MethodChannel(messenger, "mira/ring").apply {
            setMethodCallHandler { call, result ->
                when (call.method) {
                    "start" -> { start(c, call.argument<String>("from") ?: "your PC"); result.success(null) }
                    "stop" -> { stop(c); result.success(null) }
                    else -> result.notImplemented()
                }
            }
        }
    }

    private fun audio(c: Context) = c.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private fun prefs(c: Context) = c.getSharedPreferences("mira-native", Context.MODE_PRIVATE)

    @Suppress("DEPRECATION")
    private fun vibrator(c: Context) = c.getSystemService(Context.VIBRATOR_SERVICE) as? Vibrator

    private fun start(c: Context, from: String) {
        main.removeCallbacks(timeUp)
        main.postDelayed(timeUp, FOR_MS)
        if (ringing) return
        ringing = true
        val am = audio(c)
        try {
            prefs(c).edit().putInt("ring_volume", am.getStreamVolume(AudioManager.STREAM_ALARM)).commit()
            am.setStreamVolume(AudioManager.STREAM_ALARM, am.getStreamMaxVolume(AudioManager.STREAM_ALARM), 0)
        } catch (e: SecurityException) {
            Log.i("MiraRing", "volume: $e") // Do Not Disturb may refuse it
        }
        val alarm = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ALARM).setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build()
        val own = Uri.parse("android.resource://${c.packageName}/${R.raw.fb_chime}")
        player = listOfNotNull(RingtoneManager.getActualDefaultRingtoneUri(c, RingtoneManager.TYPE_ALARM), own).firstNotNullOfOrNull { uri ->
            val p = MediaPlayer()
            try {
                p.setAudioAttributes(alarm)
                p.setDataSource(c, uri)
                p.isLooping = true
                p.prepare()
                p.start()
                p
            } catch (e: Exception) {
                Log.i("MiraRing", "sound: $e")
                p.release()
                null
            }
        }
        val beat = longArrayOf(0, 600, 400)
        if (Build.VERSION.SDK_INT >= 26) vibrator(c)?.vibrate(VibrationEffect.createWaveform(beat, 0), alarm)
        else @Suppress("DEPRECATION") vibrator(c)?.vibrate(beat, 0, alarm)
        show(c, from)
    }

    private fun show(c: Context, from: String) {
        val nm = c.getSystemService(NotificationManager::class.java) ?: return
        val b = if (Build.VERSION.SDK_INT >= 26) {
            // Silent: the ringing is ours.
            nm.createNotificationChannel(NotificationChannel(CHANNEL, "Find my phone", NotificationManager.IMPORTANCE_HIGH).apply {
                setSound(null, null)
                enableVibration(false)
            })
            Notification.Builder(c, CHANNEL)
        } else {
            @Suppress("DEPRECATION") Notification.Builder(c).setPriority(Notification.PRIORITY_HIGH)
        }
        val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        val open = PendingIntent.getActivity(c, 0, Intent(c, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK), flags)
        val stop = PendingIntent.getBroadcast(c, 0, Intent(c, RingStop::class.java), flags)
        @Suppress("DEPRECATION")
        nm.notify(
            ID,
            b.setSmallIcon(R.drawable.ic_timer)
                .setContentTitle("Here I am")
                .setContentText("$from is looking for this phone")
                .setCategory(Notification.CATEGORY_ALARM)
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .setContentIntent(open)
                .setDeleteIntent(stop)
                .addAction(Notification.Action.Builder(R.drawable.ic_timer, "Found it", stop).build())
                .build(),
        )
    }

    private fun restoreVolume(c: Context) {
        val v = prefs(c).getInt("ring_volume", -1)
        if (v < 0) return
        try {
            audio(c).setStreamVolume(AudioManager.STREAM_ALARM, v, 0)
        } catch (e: SecurityException) {
            Log.i("MiraRing", "volume: $e")
        }
        prefs(c).edit().remove("ring_volume").apply()
    }

    fun stop(c: Context) {
        main.removeCallbacks(timeUp)
        if (!ringing) return
        ringing = false
        player?.release()
        player = null
        vibrator(c)?.cancel()
        restoreVolume(c)
        c.getSystemService(NotificationManager::class.java)?.cancel(ID)
        ch?.invokeMethod("ended", null)
    }
}

/** "Found it" on the notification, or swiped away. */
class RingStop : BroadcastReceiver() {
    override fun onReceive(c: Context, i: Intent) = FindPhone.stop(c.applicationContext)
}
