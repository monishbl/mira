package dev.mira.mira

import android.annotation.SuppressLint
import android.content.Context
import android.net.wifi.WifiManager
import android.os.Build
import android.os.PowerManager

/**
 * The power locks the link needs, held only while they buy something.
 *
 * CPU (partial wake lock): only while the phone streams to or from the PC
 * (mic, camera, PC audio) or an AI ask is waiting, and only in the
 * background. In front, the keep-screen-on flag already keeps the CPU up.
 * The rest of the time the foreground service alone keeps the process
 * alive (not frozen), so the link's timers carry on, and reconnect,
 * whenever the CPU is awake. A lock held all the time cost ~1.5% CPU in
 * the background for nothing.
 *
 * Wi-Fi: while Wi-Fi carries the link (or USB just dropped and Wi-Fi takes
 * over). Without it, Wi-Fi power saving adds about a second to round
 * trips. In front: low-latency mode (API 29+; it only works in front),
 * else high-performance. In the background, high-performance only while
 * streaming. Never while USB carries the link.
 */
object Locks {
    private var cpuWanted = false
    private var wifiWanted = false
    private var front = false
    private var wake: PowerManager.WakeLock? = null
    private var wifi: WifiManager.WifiLock? = null
    private var wifiMode = 0 // 0 = none

    @Synchronized
    fun want(context: Context, cpu: Boolean, wifi: Boolean) {
        cpuWanted = cpu
        wifiWanted = wifi
        sync(context.applicationContext)
    }

    @Synchronized
    fun foreground(context: Context, on: Boolean) {
        front = on
        sync(context.applicationContext)
    }

    @SuppressLint("WakelockTimeout") // released as soon as streaming stops
    private fun sync(app: Context) {
        val needCpu = cpuWanted && !front
        if (needCpu && wake?.isHeld != true) {
            wake = (app.getSystemService(Context.POWER_SERVICE) as PowerManager)
                .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "mira:link")
                .apply {
                    setReferenceCounted(false)
                    acquire()
                }
        } else if (!needCpu) {
            wake?.let { if (it.isHeld) it.release() }
            wake = null
        }

        @Suppress("DEPRECATION") // HIGH_PERF: the pre-29 fallback; still honoured in the background
        val mode = when {
            !wifiWanted -> 0
            front && Build.VERSION.SDK_INT >= 29 -> WifiManager.WIFI_MODE_FULL_LOW_LATENCY
            front || cpuWanted -> WifiManager.WIFI_MODE_FULL_HIGH_PERF
            else -> 0
        }
        if (mode == wifiMode) return
        wifi?.let { if (it.isHeld) it.release() }
        wifi = null
        wifiMode = mode
        if (mode == 0) return
        wifi = try {
            (app.getSystemService(Context.WIFI_SERVICE) as WifiManager)
                .createWifiLock(mode, "mira:link")
                .apply {
                    setReferenceCounted(false)
                    acquire()
                }
        } catch (_: Exception) {
            wifiMode = 0
            null
        }
    }
}
