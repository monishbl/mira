package dev.mira.mira

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioManager
import android.media.MediaPlayer
import android.media.SoundPool
import android.os.Build
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel

/**
 * Touch feedback: a vibration and/or a soft sound per interaction.
 *
 * Channel "mira/feedback": play {kind: "tick"|"click"|"bump"|"chime"|"alarm", haptic: 0..1, sound: 0..1}.
 * Haptic strength scales the motor's amplitude (when the phone supports it);
 * sound plays a short UI click at that volume (SoundPool, low latency).
 * "alarm" (a timer ran out): the chime three times as an alarm sound, so it
 * is heard with the phone's touch sounds and ringer off.
 */
class Feedback(private val context: Context, messenger: BinaryMessenger) {
    private val vibrator: Vibrator? =
        if (Build.VERSION.SDK_INT >= 31) (context.getSystemService(Context.VIBRATOR_MANAGER_SERVICE) as? VibratorManager)?.defaultVibrator
        else @Suppress("DEPRECATION") (context.getSystemService(Context.VIBRATOR_SERVICE) as? Vibrator)

    private val pool = SoundPool.Builder()
        .setMaxStreams(4)
        .setAudioAttributes(
            AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_ASSISTANCE_SONIFICATION)
                .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                .build()
        )
        .build()
    private val sounds = mapOf(
        "tick" to pool.load(context, R.raw.fb_tick, 1),
        "click" to pool.load(context, R.raw.fb_click, 1),
        "bump" to pool.load(context, R.raw.fb_bump, 1),
        "chime" to pool.load(context, R.raw.fb_chime, 1),
    )

    init {
        MethodChannel(messenger, "mira/feedback").setMethodCallHandler { call, result ->
            if (call.method == "play") {
                play(
                    call.argument<String>("kind") ?: "click",
                    (call.argument<Number>("haptic") ?: 0).toFloat(),
                    (call.argument<Number>("sound") ?: 0).toFloat(),
                )
                result.success(null)
            } else result.notImplemented()
        }
    }

    private var alarm: MediaPlayer? = null

    private fun alarm() {
        alarm?.release()
        val attrs = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ALARM).setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build()
        var left = 2
        alarm = MediaPlayer.create(context, R.raw.fb_chime, attrs, AudioManager.AUDIO_SESSION_ID_GENERATE)?.apply {
            setOnCompletionListener { if (left-- > 0) it.start() }
            start()
        }
        val v = vibrator ?: return
        if (!v.hasVibrator()) return
        val buzz = longArrayOf(0, 300, 200, 300, 200, 300)
        if (Build.VERSION.SDK_INT >= 26) v.vibrate(VibrationEffect.createWaveform(buzz, -1))
        else @Suppress("DEPRECATION") v.vibrate(buzz, -1)
    }

    private fun play(kind: String, haptic: Float, sound: Float) {
        if (kind == "alarm") return alarm()
        if (haptic > 0f) vibrate(kind, haptic.coerceIn(0f, 1f))
        if (sound > 0f) sounds[kind]?.let { pool.play(it, sound, sound, 1, 0, 1f) }
    }

    private fun vibrate(kind: String, level: Float) {
        val v = vibrator ?: return
        if (!v.hasVibrator()) return
        val (ms, base) = when (kind) {
            "tick" -> 10L to 0.75f
            "bump" -> 22L to 1f
            "chime" -> 40L to 0.8f
            else -> 14L to 0.9f
        }
        if (Build.VERSION.SDK_INT >= 26 && v.hasAmplitudeControl()) {
            // Motors barely move below ~40/255: start there so the slider's
            // range feels even from the first step to Max.
            val amp = (40 + 215 * level * base).toInt().coerceIn(1, 255)
            v.vibrate(VibrationEffect.createOneShot(ms, amp))
        } else if (Build.VERSION.SDK_INT >= 29) {
            v.vibrate(VibrationEffect.createPredefined(when (kind) {
                "tick" -> VibrationEffect.EFFECT_TICK
                "bump" -> VibrationEffect.EFFECT_HEAVY_CLICK
                else -> VibrationEffect.EFFECT_CLICK
            }))
        } else {
            @Suppress("DEPRECATION") v.vibrate(ms)
        }
    }

    fun release() {
        pool.release()
        alarm?.release()
        alarm = null
    }
}
