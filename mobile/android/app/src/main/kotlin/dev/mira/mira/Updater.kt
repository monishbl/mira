package dev.mira.mira

import android.app.Activity
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageInstaller
import android.net.Uri
import android.os.Build
import android.provider.Settings
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import java.io.File
import java.security.MessageDigest

/**
 * App updates from the PC without adb: Dart saves the APK the PC sent over
 * the link; this checks its SHA-256 and hands it to Android's installer
 * (the user confirms once per update). Same signing key only, as always.
 *
 * Channel "mira/native":
 *   install {path, sha256} → "started" | "allow" (opened the "install unknown
 *     apps" setting; try again after) | "bad-hash" | error
 *   usb → whether the USB accessory link is open
 *   canInstall → may it install updates (else opens that setting)
 *   version → this app's versionName;  apkPath → where to save the download
 *   frameRate {fps, save} → ask for the display mode nearest fps
 *   brightness {level} → this window's backlight (0..1, negative = system)
 *   lightSensor → whether there is one;  lux → one reading of it (or null)
 *   locks {cpu, wifi} → what the link needs held right now (see Locks)
 *   pcSleep {on, timeoutMs, wake} → sleep with the PC (see MainActivity.pcSleep)
 *   screenTimeout → {user: the user's own screen timeout in ms (or null),
 *     canWrite: may Mira shorten it} (see ScreenTimeout)
 *   perms → {notifications, battery, overlay, writeSettings} granted?
 *   askPerm {id} → that one's system prompt or settings page (see Perms)
 *   appDetails → Mira's page in Android's settings
 */
class Updater(private val activity: Activity, messenger: BinaryMessenger) {
    private val channel = MethodChannel(messenger, "mira/native")
    /** Battery changes, pushed to Dart as "battery" {level, charging}. */
    private val battery = BatteryWatch(activity, channel)

    fun release() = battery.release()

    init {
        // An install ended: tell Dart how (it says so on screen).
        onStatus = { status, message ->
            activity.runOnUiThread {
                channel.invokeMethod("updateStatus", mapOf("status" to status, "message" to message))
            }
        }
        channel.setMethodCallHandler { call, result ->
            when (call.method) {
                "usb" -> result.success(UsbLink.connected)
                "frameRate" -> {
                    (activity as? MainActivity)?.applyFrameRate(
                        (call.argument<Number>("fps") ?: 120).toFloat(),
                        call.argument<Boolean>("save") ?: true,
                    )
                    result.success(null)
                }
                "brightness" -> {
                    (activity as? MainActivity)?.setBacklight((call.argument<Number>("level") ?: -1).toFloat())
                    result.success(null)
                }
                "orientation" -> {
                    (activity as? MainActivity)?.applyOrientation(call.argument<Boolean>("portrait") ?: false)
                    result.success(null)
                }
                "lightSensor" -> result.success(Light.available(activity))
                "lux" -> Light.read(activity) { v -> result.success(v?.toDouble()) }
                "pcSleep" -> {
                    (activity as? MainActivity)?.pcSleep(
                        call.argument<Boolean>("on") ?: false,
                        call.argument<Number>("timeoutMs")?.toInt() ?: 0,
                        call.argument<Boolean>("wake") ?: false,
                    )
                    result.success(null)
                }
                "wakeForPairing" -> {
                    (activity as? MainActivity)?.wakeForPairing()
                    result.success(null)
                }
                "screenTimeout" -> result.success(
                    mapOf("user" to ScreenTimeout.user(activity), "canWrite" to ScreenTimeout.canWrite(activity))
                )
                "perms" -> result.success(Perms.status(activity))
                "askPerm" -> {
                    Perms.ask(activity, call.argument<String>("id") ?: "")
                    result.success(null)
                }
                "appDetails" -> {
                    Perms.openAppDetails(activity)
                    result.success(null)
                }
                "locks" -> {
                    Locks.want(activity, call.argument<Boolean>("cpu") ?: false, call.argument<Boolean>("wifi") ?: false)
                    result.success(null)
                }
                "canInstall" -> result.success(canInstall())
                "battery" -> {
                    // The sticky broadcast: read the same way as BatteryWatch,
                    // so the two never disagree about "charging".
                    @Suppress("UnspecifiedRegisterReceiverFlag")
                    val i = activity.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
                    result.success(i?.let { batteryOf(it) } ?: mapOf("level" to -1, "charging" to false))
                }
                "canReopen" -> result.success(Build.VERSION.SDK_INT < 29 || Settings.canDrawOverlays(activity))
                "allowReopen" -> {
                    activity.startActivity(
                        Intent(Settings.ACTION_MANAGE_OVERLAY_PERMISSION, Uri.parse("package:${activity.packageName}"))
                            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    )
                    result.success(null)
                }
                "version" -> result.success(activity.packageManager.getPackageInfo(activity.packageName, 0).versionName)
                "apkPath" -> result.success(File(activity.cacheDir, "update.apk").absolutePath)
                "install" -> {
                    val path = call.argument<String>("path")!!
                    val sha = call.argument<String>("sha256")!!
                    try {
                        result.success(install(File(path), sha))
                    } catch (e: Exception) {
                        result.error("install", e.message, null)
                    }
                }
                else -> result.notImplemented()
            }
        }
    }

    private fun install(apk: File, sha: String): String {
        if (!hash(apk).equals(sha, ignoreCase = true)) {
            apk.delete()
            return "bad-hash"
        }
        val pm = activity.packageManager
        // Only Mira itself, signed with this app's key: Android would refuse
        // anything else at install time too, but this says why up front.
        if (!sameApp(apk)) {
            apk.delete()
            throw IllegalStateException("this file isn't Mira signed with this app's key; not installed")
        }
        if (!canInstall()) return "allow"
        val installer = pm.packageInstaller
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
            setAppPackageName(activity.packageName)
            if (Build.VERSION.SDK_INT >= 31) setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
        }
        val id = installer.createSession(params)
        installer.openSession(id).use { s ->
            s.openWrite("mira.apk", 0, apk.length()).use { out -> apk.inputStream().use { it.copyTo(out) }; s.fsync(out) }
            val action = "dev.mira.mira.INSTALL_STATUS"
            activity.applicationContext.registerReceiverCompat(StatusReceiver(), IntentFilter(action))
            val flags = PendingIntent.FLAG_UPDATE_CURRENT or (if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0)
            val pi = PendingIntent.getBroadcast(activity, id, Intent(action).setPackage(activity.packageName), flags)
            pendingSession = id
            s.commit(pi.intentSender)
        }
        return "started"
    }

    /** Is [apk] this package, signed by exactly the keys this app is signed with? */
    @Suppress("DEPRECATION")
    private fun sameApp(apk: File): Boolean {
        val pm = activity.packageManager
        val flags = if (Build.VERSION.SDK_INT >= 28) android.content.pm.PackageManager.GET_SIGNING_CERTIFICATES
            else android.content.pm.PackageManager.GET_SIGNATURES
        val theirs = pm.getPackageArchiveInfo(apk.absolutePath, flags) ?: return false
        if (theirs.packageName != activity.packageName) return false
        val mine = pm.getPackageInfo(activity.packageName, flags)
        fun sigs(p: android.content.pm.PackageInfo): Set<String> {
            val list = if (Build.VERSION.SDK_INT >= 28) {
                val si = p.signingInfo ?: return emptySet()
                if (si.hasMultipleSigners()) si.apkContentsSigners else si.signingCertificateHistory
            } else p.signatures
            return list.orEmpty().map { s ->
                MessageDigest.getInstance("SHA-256").digest(s.toByteArray()).joinToString("") { "%02x".format(it) }
            }.toSet()
        }
        val a = sigs(mine)
        val b = sigs(theirs)
        // Signers that can't be read are not a match: no update from it.
        if (b.isEmpty()) return false
        // Key rotation: the new APK's lineage contains our current key.
        return a.isNotEmpty() && (a == b || b.containsAll(a) || a.containsAll(b))
    }

    /** May this app install updates? If not, opens the setting (one switch) and says no. */
    private fun canInstall(): Boolean {
        if (Build.VERSION.SDK_INT < 26 || activity.packageManager.canRequestPackageInstalls()) return true
        activity.startActivity(
            Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${activity.packageName}"))
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        )
        return false
    }

    /**
     * Android asks the user to confirm: show its prompt. Before Android 13 a
     * runtime receiver is reachable by any app, so this only starts the
     * installer's own screen for the session we opened (never an intent
     * pointing back into Mira or carrying URI grants: intent redirection).
     */
    private class StatusReceiver : BroadcastReceiver() {
        override fun onReceive(c: Context, i: Intent) {
            if (i.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, -1) != pendingSession) return
            val status = i.getIntExtra(PackageInstaller.EXTRA_STATUS, -99)
            if (status != PackageInstaller.STATUS_PENDING_USER_ACTION) {
                // The end: success (the app restarts) or why it failed.
                onStatus?.invoke(status, i.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE))
                runCatching { c.unregisterReceiver(this) }
                return
            }
            run {
                @Suppress("DEPRECATION")
                val confirm = i.getParcelableExtra<Intent>(Intent.EXTRA_INTENT) ?: return
                val grants = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION or
                    Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION or Intent.FLAG_GRANT_PREFIX_URI_PERMISSION
                val target = confirm.resolveActivity(c.packageManager)
                if (target == null || target.packageName == c.packageName || confirm.flags and grants != 0) {
                    // Never silent: say the prompt couldn't open.
                    onStatus?.invoke(PackageInstaller.STATUS_FAILURE, "Android's install prompt couldn't be opened")
                    runCatching { c.unregisterReceiver(this) }
                    return
                }
                c.startActivity(confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            }
            // Stays registered: the install's final status comes next.
        }
    }

    private companion object {
        /** The install session this app opened last (-1: none). */
        @Volatile var pendingSession = -1
        /** Reports an install's final status to Dart. */
        @Volatile var onStatus: ((Int, String?) -> Unit)? = null
    }

    private fun hash(f: File): String {
        val md = MessageDigest.getInstance("SHA-256")
        f.inputStream().use { input ->
            val buf = ByteArray(64 * 1024)
            while (true) {
                val n = input.read(buf)
                if (n < 0) break
                md.update(buf, 0, n)
            }
        }
        return md.digest().joinToString("") { "%02x".format(it) }
    }
}

private fun Context.registerReceiverCompat(r: BroadcastReceiver, f: IntentFilter) {
    if (Build.VERSION.SDK_INT >= 33) registerReceiver(r, f, Context.RECEIVER_NOT_EXPORTED)
    else @Suppress("UnspecifiedRegisterReceiverFlag") registerReceiver(r, f)
}

/** {level 0-100 or -1, charging} from a battery broadcast. */
internal fun batteryOf(i: Intent): Map<String, Any> {
    val level = i.getIntExtra(android.os.BatteryManager.EXTRA_LEVEL, -1)
    val scale = i.getIntExtra(android.os.BatteryManager.EXTRA_SCALE, 100)
    val pct = if (level < 0 || scale <= 0) -1 else level * 100 / scale
    val status = i.getIntExtra(android.os.BatteryManager.EXTRA_STATUS, -1)
    val charging = status == android.os.BatteryManager.BATTERY_STATUS_CHARGING ||
        status == android.os.BatteryManager.BATTERY_STATUS_FULL ||
        i.getIntExtra(android.os.BatteryManager.EXTRA_PLUGGED, 0) != 0
    return mapOf("level" to pct, "charging" to charging)
}

/**
 * Tells Dart ("battery" on mira/native) when the battery percentage or
 * charging changes, so the PC hears it right away. Android's battery
 * broadcast also fires for temperature and voltage: those stay here.
 */
class BatteryWatch(private val ctx: Context, private val channel: MethodChannel) {
    private var last: Map<String, Any>? = null
    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(c: Context, i: Intent) {
            val now = batteryOf(i)
            if (now == last) return
            last = now
            channel.invokeMethod("battery", now)
        }
    }

    init {
        // A system broadcast: delivered whatever the exported flag says.
        ctx.registerReceiverCompat(receiver, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
    }

    fun release() {
        runCatching { ctx.unregisterReceiver(receiver) }
    }
}
