package dev.mira.mira

import android.content.Context
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.os.Handler
import android.os.Looper

/**
 * The room's light, for the screensaver's night mode ("when the room is
 * dark"). One reading on request (about once a minute while the
 * screensaver shows), never a listener left running.
 */
object Light {
    private fun sensor(context: Context): Pair<SensorManager, Sensor>? {
        val sm = context.getSystemService(Context.SENSOR_SERVICE) as? SensorManager ?: return null
        val s = sm.getDefaultSensor(Sensor.TYPE_LIGHT) ?: return null
        return sm to s
    }

    fun available(context: Context): Boolean = sensor(context) != null

    /** The current lux, or null (no sensor, or no reading within a second). */
    fun read(context: Context, done: (Float?) -> Unit) {
        val (sm, s) = sensor(context) ?: return done(null)
        val main = Handler(Looper.getMainLooper())
        var finished = false
        lateinit var listener: SensorEventListener
        fun finish(v: Float?) {
            if (finished) return
            finished = true
            sm.unregisterListener(listener)
            main.removeCallbacksAndMessages(null)
            done(v)
        }
        listener = object : SensorEventListener {
            override fun onSensorChanged(e: SensorEvent) = finish(e.values.firstOrNull())
            override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) {}
        }
        sm.registerListener(listener, s, SensorManager.SENSOR_DELAY_NORMAL, main)
        main.postDelayed({ finish(null) }, 1000)
    }
}
