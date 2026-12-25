package dev.mira.mira

import android.annotation.SuppressLint
import android.content.Intent
import android.content.pm.ActivityInfo
import android.hardware.usb.UsbAccessory
import android.hardware.usb.UsbManager
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.view.Surface
import android.view.WindowManager
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine

class MainActivity : FlutterActivity() {
    private var media: MediaPlugin? = null
    private var updater: Updater? = null
    private var feedback: Feedback? = null
    private var speech: Speech? = null
    private var discovery: Discovery? = null
    private var netWatch: NetWatch? = null
    private var files: Files? = null
    private var pcMedia: PcMedia? = null

    companion object {
        /** Mira is on screen: its timers ring by themselves (see TimerAlarm). */
        @Volatile var inFront = false
            private set
    }
    private var continuity: Continuity? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        // Before anything is drawn: no turn once it's open. The way up it was
        // last: lying flat, the phone can't tell, and Android would pick one
        // side every time. Then the sensor has its say.
        applyOrientation()
        val prefs = getSharedPreferences("mira-native", MODE_PRIVATE)
        if (!prefs.getBoolean("portrait", false) && prefs.getBoolean("reversed", false)) {
            requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_REVERSE_LANDSCAPE
            window.decorView.postDelayed({ applyOrientation() }, 800)
        }
        super.onCreate(savedInstanceState)
        // Leftovers from a run that ended without cleaning up (crash, kill,
        // update): the user's screen timeout back, no device admin.
        ScreenTimeout.restore(this)
        Perms.dropOldAdmin(this)
        stayAwake()
        applyFrameRate()
    }

    /**
     * Landscape follows the phone whichever end is up, with the phone's
     * rotation lock on too (a desk panel has no portrait to be locked to).
     * With portrait allowed the lock is obeyed. [portrait] null: as last set.
     */
    fun applyOrientation(portrait: Boolean? = null) {
        val prefs = getSharedPreferences("mira-native", MODE_PRIVATE)
        if (portrait != null) prefs.edit().putBoolean("portrait", portrait).apply()
        requestedOrientation = if (portrait ?: prefs.getBoolean("portrait", false)) ActivityInfo.SCREEN_ORIENTATION_FULL_USER
        else ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
    }

    /** Which landscape it's in, for the next start. */
    private fun rememberWayUp() {
        @Suppress("DEPRECATION")
        val r = (if (Build.VERSION.SDK_INT >= 30) display else windowManager.defaultDisplay)?.rotation ?: return
        // (Phones: 90 and 270 degrees. Portrait says nothing about it.)
        if (r == Surface.ROTATION_90 || r == Surface.ROTATION_270)
            getSharedPreferences("mira-native", MODE_PRIVATE).edit().putBoolean("reversed", r == Surface.ROTATION_270).apply()
    }

    /**
     * The rate Dart asked for last (its idle 60 or your rate), saved or not.
     * onResume re-applies this, not the saved choice: re-applying the saved
     * 120 while Dart still believed it had asked for 60 left the display
     * (and the dimmed screensaver) stuck at 120 Hz until the next touch.
     */
    private var wantFps: Float? = null

    /**
     * Ask for the panel's fast refresh rate. Some phones (ColorOS) hold
     * apps at 60 Hz unless the window asks for a faster display mode.
     * [fps] null: the current wanted rate, else the saved choice (default 120).
     */
    fun applyFrameRate(fps: Float? = null, save: Boolean = true) {
        val prefs = getSharedPreferences("mira-native", MODE_PRIVATE)
        if (fps != null) wantFps = fps
        val want = fps ?: wantFps ?: prefs.getFloat("fps", 120f)
        if (fps != null && save) prefs.edit().putFloat("fps", fps).apply()
        @Suppress("DEPRECATION")
        val d = (if (Build.VERSION.SDK_INT >= 30) display else windowManager.defaultDisplay) ?: return
        val cur = d.mode
        val pick = d.supportedModes
            .filter { it.physicalWidth == cur.physicalWidth && it.physicalHeight == cur.physicalHeight }
            .minByOrNull { kotlin.math.abs(it.refreshRate - want) } ?: return
        val a = window.attributes
        if (a.preferredDisplayModeId == pick.modeId) return
        a.preferredDisplayModeId = pick.modeId
        a.preferredRefreshRate = pick.refreshRate
        window.attributes = a
    }

    /** A desk panel: the screen stays on while Mira is in front (not while it sleeps with the PC). */
    private fun stayAwake() {
        if (pcAsleep) return
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
    }

    // ---- sleep with the PC -------------------------------------------------

    /** Dark for the PC: keep-screen-on is off, so the screen may go off. */
    private var pcAsleep = false
    private var resumed = false

    /** The last pause came from the screen going off (Mira was what it showed). */
    private var pausedByScreenOff = false

    /** Mira is on screen, or was when the screen went off. */
    private fun ours(): Boolean = resumed || pausedByScreenOff

    /** Mira was on screen when it went dark for the PC (it may light it again). */
    private var sleptOurs = false

    /** While dark: the screen timeout to use (ms; 0 = Android's own). */
    private var darkTimeoutMs = 0

    /**
     * Nobody at the PC ([on]): let the screen go off. The backlight drops
     * to 0 behind Dart's black, keep-screen-on goes, and Android's screen
     * timeout turns it off: shortened to [timeoutMs] meanwhile when Mira
     * may ("Modify system settings"; see ScreenTimeout), the user's own
     * put back as soon as Mira lights again or leaves the front. Mira may
     * come back over the lock screen afterwards.
     *
     * Someone's back (![on]): keep-screen-on again, and with [wake] the
     * screen is turned on and Mira brought to the front. Only when Mira is
     * what the screen showed: no screen is turned off, or on, from under
     * another app.
     */
    fun pcSleep(on: Boolean, timeoutMs: Int, wake: Boolean) {
        pcAsleep = on
        darkTimeoutMs = if (on) timeoutMs else 0
        if (on) {
            window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            if (!ours()) return
            sleptOurs = true
            setBacklight(0f)
            showOverLockScreen(true)
            ScreenTimeout.shorten(this, timeoutMs)
            return
        }
        ScreenTimeout.restore(this)
        stayAwake()
        if (wake && (ours() || sleptOurs)) {
            wakeScreen()
            // Lit: later resumes needn't turn the screen on (Mira still
            // shows over the lock screen until you leave it).
            window.decorView.postDelayed({
                if (!pcAsleep && Build.VERSION.SDK_INT >= 27) setTurnScreenOn(false)
            }, 3000)
        }
        sleptOurs = false
    }

    /** A PC asks to pair: screen on and Mira in front (over the lock screen
     *  for the moment), so the code can be read. */
    fun wakeForPairing() {
        if (pcAsleep) return
        showOverLockScreen(true)
        wakeScreen()
        window.decorView.postDelayed({
            if (!pcAsleep && Build.VERSION.SDK_INT >= 27) setTurnScreenOn(false)
        }, 3000)
    }

    private fun showOverLockScreen(on: Boolean) {
        if (Build.VERSION.SDK_INT >= 27) {
            setShowWhenLocked(on)
            setTurnScreenOn(on)
        } else {
            val f = WindowManager.LayoutParams.FLAG_SHOW_WHEN_LOCKED or WindowManager.LayoutParams.FLAG_TURN_SCREEN_ON
            @Suppress("DEPRECATION")
            if (on) window.addFlags(f) else window.clearFlags(f)
        }
    }

    /** Screen on (a short wake lock that wakes it), Mira in front. */
    @SuppressLint("WakelockTimeout")
    private fun wakeScreen() {
        val pm = getSystemService(POWER_SERVICE) as PowerManager
        if (!pm.isInteractive) {
            try {
                @Suppress("DEPRECATION") // the one way to wake the screen from an app
                pm.newWakeLock(
                    PowerManager.SCREEN_BRIGHT_WAKE_LOCK or PowerManager.ACQUIRE_CAUSES_WAKEUP or PowerManager.ON_AFTER_RELEASE,
                    "mira:pc-back",
                ).apply {
                    setReferenceCounted(false)
                    acquire(3000) // then keep-screen-on holds it
                }
            } catch (_: Exception) {
            }
        }
        if (!resumed) {
            // Under the lock screen (or stopped with the screen off): back in front.
            try {
                startActivity(
                    Intent(this, MainActivity::class.java).addFlags(
                        Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_REORDER_TO_FRONT or Intent.FLAG_ACTIVITY_SINGLE_TOP
                    )
                )
            } catch (_: Exception) {
            }
        }
    }

    /** Screensaver: dim the backlight (0..1); negative = the system's own. */
    fun setBacklight(level: Float) {
        val a = window.attributes
        if (a.screenBrightness == level) return
        a.screenBrightness = level
        window.attributes = a
    }

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        media = MediaPlugin(this, flutterEngine.dartExecutor.binaryMessenger, flutterEngine.renderer)
        updater = Updater(this, flutterEngine.dartExecutor.binaryMessenger)
        feedback = Feedback(this, flutterEngine.dartExecutor.binaryMessenger)
        speech = Speech(this, flutterEngine.dartExecutor.binaryMessenger)
        discovery = Discovery(this, flutterEngine.dartExecutor.binaryMessenger) // PCs on this network (pairing screen)
        netWatch?.stop()
        netWatch = NetWatch(applicationContext, flutterEngine.dartExecutor.binaryMessenger) // USB tethering / Wi-Fi / Ethernet for the link
        files = Files(this, flutterEngine.dartExecutor.binaryMessenger) // send to / receive from the PC
        Timers(applicationContext, flutterEngine.dartExecutor.binaryMessenger) // alarms for the phone's timers
        FindPhone.attach(applicationContext, flutterEngine.dartExecutor.binaryMessenger) // rings when the PC looks for the phone
        pcMedia?.release()
        pcMedia = PcMedia(applicationContext, flutterEngine.dartExecutor.binaryMessenger) // the PC's music on the lock screen
        continuity?.release()
        continuity = Continuity(this, flutterEngine.dartExecutor.binaryMessenger) // phone notifications and clipboard for the PC
        UsbLink.attached(this, accessoryOf(intent))
    }

    // Plugged in while open (singleTop): the PC's accessory arrives here.
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        UsbLink.attached(this, accessoryOf(intent))
    }

    override fun onResume() {
        super.onResume()
        resumed = true
        inFront = true
        pausedByScreenOff = false
        stayAwake()
        // Back in front while still dark: the short timeout again.
        if (pcAsleep && darkTimeoutMs > 0) ScreenTimeout.shorten(this, darkTimeoutMs)
        applyFrameRate()
        UsbLink.start(this)
        Locks.foreground(this, true)
        media?.onResume() // after a call: mic and camera come back
    }

    // Behind another app or screen off: Wi-Fi low-latency mode no longer
    // applies, and only streaming keeps the CPU awake (see Locks).
    override fun onPause() {
        rememberWayUp()
        resumed = false
        inFront = false
        pausedByScreenOff = !(getSystemService(POWER_SERVICE) as PowerManager).isInteractive
        // Left for another app (not the screen going off): Mira no longer
        // shows over the lock screen.
        if (!pausedByScreenOff && !pcAsleep) showOverLockScreen(false)
        // Left for another app: the PC coming back mustn't pull Mira over
        // it, and that app gets the user's own screen timeout.
        if (!pausedByScreenOff) {
            sleptOurs = false
            ScreenTimeout.restore(this)
        }
        Locks.foreground(this, false)
        super.onPause()
    }

    private fun accessoryOf(i: Intent?): UsbAccessory? {
        if (i?.action != UsbManager.ACTION_USB_ACCESSORY_ATTACHED) return null
        return if (Build.VERSION.SDK_INT >= 33) i.getParcelableExtra(UsbManager.EXTRA_ACCESSORY, UsbAccessory::class.java)
        else @Suppress("DEPRECATION") i.getParcelableExtra(UsbManager.EXTRA_ACCESSORY)
    }

    @Deprecated("FlutterActivity has no activity-result API; the picker answers here")
    @Suppress("DEPRECATION")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (files?.onActivityResult(requestCode, resultCode, data) == true) return
        super.onActivityResult(requestCode, resultCode, data)
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        media?.onPermissionResult(requestCode, grantResults)
        speech?.onPermissionResult(requestCode, grantResults)
    }

    override fun onDestroy() {
        ScreenTimeout.restore(this)
        Locks.foreground(this, false)
        media?.stopAll()
        feedback?.release()
        updater?.release()
        speech?.release()
        netWatch?.stop()
        files?.release()
        pcMedia?.release()
        continuity?.release()
        super.onDestroy()
    }
}
