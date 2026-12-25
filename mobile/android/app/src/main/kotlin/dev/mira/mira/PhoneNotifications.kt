package dev.mira.mira

import android.app.Activity
import android.app.ActivityOptions
import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.RemoteInput
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.ApplicationInfo
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel

/**
 * The phone's notifications on the PC (opt-in twice: Android's
 * "Notification access" for Mira, and Mira's own switch). Android binds
 * this service once the user allows access in its settings; it hands each
 * notification Mira may forward to the app (channel "mira/continuity"),
 * whose link sends it to the PC. Nothing is kept or sent while the app
 * isn't running (no engine attached: dropped).
 *
 * Never forwarded: Mira's own, group summaries, ongoing ones (music,
 * downloads, foreground services) except calls, silent ones (importance
 * below default) except calls, system/progress/media categories, ones with
 * no title and no text, and apps switched off (Settings → Continuity).
 * Calls (CATEGORY_CALL) and texts (messaging apps) arrive this way: no SMS
 * or phone permission is involved.
 *
 * Each goes with up to 3 of its buttons (index, plain title, whether it
 * takes typed text); the PC may press one ([act]): fired only if Mira
 * forwarded that notification, it's still showing and still forwarded, and
 * the button at that index still has the same title.
 */
class PhoneNotifications : NotificationListenerService() {
    companion object {
        /** The bound service, while Android has it connected. */
        @Volatile
        var instance: PhoneNotifications? = null

        /** Where forwarded events go (the app's channel); null: dropped. */
        @Volatile
        var sink: ((String, Any?) -> Unit)? = null

        private const val SKIP_CATEGORIES = "sys service progress transport status"

        /** Buttons forwarded per notification, and their titles' length. */
        private const val MAX_BUTTONS = 3
        private const val TITLE_MAX = 40

        /** Longest typed answer from the PC. */
        private const val TEXT_MAX = 1000

        /**
         * A call's system buttons: CallStyle (Android 12+) draws them from
         * these extras, not from Notification.actions. Indices 100+ never
         * clash with a place in actions (those are kept below 100).
         */
        private val CALL_BUTTONS = listOf(
            Triple(100, Notification.EXTRA_ANSWER_INTENT, "Answer"),
            Triple(101, Notification.EXTRA_DECLINE_INTENT, "Decline"),
            Triple(102, Notification.EXTRA_HANG_UP_INTENT, "Hang up"),
        )

        /** Plain text: no styling, no control or bidi characters, capped. */
        fun plain(cs: CharSequence?): String =
            (cs?.toString() ?: "").filter { !it.isISOControl() && it !in '\u202A'..'\u202E' && it !in '\u2066'..'\u2069' }.trim().take(TITLE_MAX).trim()

        fun prefs(c: Context): SharedPreferences = c.getSharedPreferences("mira-continuity", Context.MODE_PRIVATE)

        /** Mira's switch is on (Android's access is checked separately). */
        fun enabled(c: Context) = prefs(c).getBoolean("enabled", false)

        /** Whether [pkg]'s notifications go to the PC: its own switch, else the default for new apps. */
        fun allowed(c: Context, pkg: String): Boolean {
            val p = prefs(c)
            return if (p.contains("app:$pkg")) p.getBoolean("app:$pkg", true) else p.getBoolean("new_apps", true)
        }

        /** Android lets Mira read notifications ("Notification access"). */
        fun hasAccess(c: Context): Boolean {
            val flat = Settings.Secure.getString(c.contentResolver, "enabled_notification_listeners") ?: return false
            val me = ComponentName(c, PhoneNotifications::class.java)
            return flat.split(':').any { ComponentName.unflattenFromString(it) == me }
        }
    }

    /** One of a notification's buttons the PC may press. */
    private class Button(
        val index: Int,
        val title: String,
        val intent: PendingIntent,
        /** Free-form RemoteInputs (empty: it takes no text). */
        val inputs: Array<RemoteInput>,
    ) {
        val input get() = inputs.isNotEmpty()
    }

    /** Keys forwarded (so only those are reported removed). */
    private val sent = LinkedHashSet<String>()

    /** Token bucket: a burst of 20, then 2 a second (the PC limits too). */
    private var tokens = 20.0
    private var tokensAt = System.nanoTime()

    private fun take(): Boolean {
        val now = System.nanoTime()
        tokens = minOf(20.0, tokens + (now - tokensAt) / 1e9 * 2.0)
        tokensAt = now
        if (tokens < 1.0) return false
        tokens -= 1.0
        return true
    }

    override fun onListenerConnected() {
        instance = this
    }

    override fun onListenerDisconnected() {
        if (instance === this) instance = null
    }

    override fun onDestroy() {
        if (instance === this) instance = null
        super.onDestroy()
    }

    override fun onNotificationPosted(sbn: StatusBarNotification?) {
        sbn ?: return
        val s = sink ?: return
        if (!enabled(this)) return
        val m = describe(sbn) ?: return
        remember(sbn.packageName, m["app"] as String)
        if (!allowed(this, sbn.packageName)) return
        if (!take()) return
        sent.add(sbn.key)
        while (sent.size > 300) sent.remove(sent.first())
        s("posted", m)
    }

    override fun onNotificationRemoved(sbn: StatusBarNotification?) {
        sbn ?: return
        val s = sink ?: return
        if (!sent.remove(sbn.key)) return
        s("removed", sbn.key)
    }

    /** Everything showing now that Mira may forward. */
    fun active(): List<Map<String, Any?>> {
        if (!enabled(this)) return emptyList()
        val all = try {
            activeNotifications ?: emptyArray()
        } catch (_: Exception) {
            emptyArray()
        }
        val out = ArrayList<Map<String, Any?>>()
        for (sbn in all) {
            val m = describe(sbn) ?: continue
            remember(sbn.packageName, m["app"] as String)
            if (!allowed(this, sbn.packageName)) continue
            sent.add(sbn.key)
            out.add(m)
        }
        return out.takeLast(100)
    }

    /** The PC dismissed it: cancel it here (only clearable ones can be). */
    fun dismiss(key: String) {
        try {
            cancelNotification(key)
        } catch (_: Exception) {
        }
    }

    /**
     * The PC pressed button [index] (titled [title]) of notification [key],
     * with [text] typed for one that takes it. Re-checked here: Mira's
     * switch, a key Mira forwarded that's still showing and still
     * forwarded (app allowed), the same button at that index.
     */
    fun act(key: String, index: Int, title: String, text: String?): Boolean {
        if (!enabled(this) || key !in sent) return false
        val sbn = try {
            activeNotifications?.firstOrNull { it.key == key }
        } catch (_: Exception) {
            null
        } ?: return false
        if (!allowed(this, sbn.packageName) || describe(sbn) == null) return false
        val b = buttons(sbn).firstOrNull { it.index == index && it.title == title } ?: return false
        if (text != null && (!b.input || text.isBlank())) return false
        return try {
            val fill = Intent()
            if (text != null) {
                val results = Bundle()
                for (ri in b.inputs) results.putCharSequence(ri.resultKey, text.take(TEXT_MAX))
                RemoteInput.addResultsToIntent(b.inputs, fill, results)
                if (Build.VERSION.SDK_INT >= 28) RemoteInput.setResultsSource(fill, RemoteInput.SOURCE_FREE_FORM_INPUT)
            }
            val opts = if (Build.VERSION.SDK_INT >= 34) {
                ActivityOptions.makeBasic()
                    .setPendingIntentBackgroundActivityStartMode(ActivityOptions.MODE_BACKGROUND_ACTIVITY_START_ALLOWED)
                    .toBundle()
            } else {
                null
            }
            b.intent.send(this, 0, fill, null, null, null, opts)
            true
        } catch (_: Exception) {
            false
        }
    }

    /** The buttons the PC gets (calls: Answer / Decline or Hang up first). */
    private fun buttons(sbn: StatusBarNotification): List<Button> {
        val n = sbn.notification ?: return emptyList()
        val out = ArrayList<Button>()
        if (n.category == Notification.CATEGORY_CALL) {
            for ((i, extra, title) in CALL_BUTTONS) {
                val pi = try {
                    if (Build.VERSION.SDK_INT >= 33) n.extras.getParcelable(extra, PendingIntent::class.java)
                    else @Suppress("DEPRECATION") n.extras.getParcelable<PendingIntent>(extra)
                } catch (_: Exception) {
                    null
                } ?: continue
                out.add(Button(i, title, pi, emptyArray()))
            }
        }
        n.actions?.forEachIndexed { i, a ->
            if (a == null || i >= 100) return@forEachIndexed
            val pi = a.actionIntent ?: return@forEachIndexed
            val title = plain(a.title)
            // A CallStyle's own buttons may be in actions too (localized):
            // the same intent is the same button.
            if (title.isEmpty() || out.any { it.intent == pi || it.title.equals(title, ignoreCase = true) }) return@forEachIndexed
            val inputs = a.remoteInputs?.filter { it.allowFreeFormInput }?.toTypedArray() ?: emptyArray()
            out.add(Button(i, title, pi, inputs))
        }
        return out.take(MAX_BUTTONS)
    }

    /** What the PC gets, or null when it isn't for the PC. */
    private fun describe(sbn: StatusBarNotification): Map<String, Any?>? {
        val n = sbn.notification ?: return null
        if (sbn.packageName == packageName) return null
        if (n.flags and Notification.FLAG_GROUP_SUMMARY != 0) return null
        val category = n.category ?: ""
        val call = category == Notification.CATEGORY_CALL
        if (!call && category in SKIP_CATEGORIES.split(' ')) return null
        if (!call && (sbn.isOngoing || n.flags and Notification.FLAG_FOREGROUND_SERVICE != 0)) return null
        if (!call && silent(sbn)) return null
        val x = n.extras
        val title = (x.getCharSequence(Notification.EXTRA_TITLE_BIG) ?: x.getCharSequence(Notification.EXTRA_TITLE))?.toString() ?: ""
        val text = (x.getCharSequence(Notification.EXTRA_BIG_TEXT) ?: x.getCharSequence(Notification.EXTRA_TEXT))?.toString() ?: ""
        if (title.isBlank() && text.isBlank()) return null
        return mapOf(
            "key" to sbn.key,
            "package" to sbn.packageName,
            "app" to appName(sbn),
            "title" to title.take(200),
            "text" to text.take(1000),
            "time" to sbn.postTime,
            "category" to category,
            "clearable" to sbn.isClearable,
            "actions" to buttons(sbn).map { mapOf("index" to it.index, "title" to it.title, "input" to it.input) },
        )
    }

    /** Silent (importance below default: no sound, no peek). */
    private fun silent(sbn: StatusBarNotification): Boolean {
        return try {
            val r = Ranking()
            currentRanking?.getRanking(sbn.key, r) == true && r.importance < NotificationManager.IMPORTANCE_DEFAULT
        } catch (_: Exception) {
            false
        }
    }

    /**
     * The app's name. Its notification carries its ApplicationInfo (the
     * Builder adds it), so no package query (QUERY_ALL_PACKAGES) is needed.
     */
    private fun appName(sbn: StatusBarNotification): String {
        try {
            val x = sbn.notification.extras
            val ai = if (Build.VERSION.SDK_INT >= 33) x.getParcelable("android.appInfo", ApplicationInfo::class.java)
            else @Suppress("DEPRECATION") x.getParcelable<ApplicationInfo>("android.appInfo")
            val name = ai?.loadLabel(packageManager)?.toString()
            if (!name.isNullOrBlank()) return name
        } catch (_: Exception) {
        }
        return try {
            packageManager.getApplicationLabel(packageManager.getApplicationInfo(sbn.packageName, 0)).toString()
        } catch (_: Exception) {
            sbn.packageName
        }
    }

    /** Apps seen posting (for the per-app switches in Settings). */
    private fun remember(pkg: String, name: String) {
        val p = prefs(this)
        if (p.getString("seen:$pkg", null) != name) p.edit().putString("seen:$pkg", name).apply()
    }
}

/**
 * The app's side (channel "mira/continuity"):
 *
 * - status: {enabled, access, newApps, dismiss, clipboard, apps: [{package, name, on}]}
 * - set {enabled?, newApps?, dismiss?, clipboard?, app?, on?}: Mira's switches
 * - openAccess: Android's "Notification access" page for Mira
 * - active: the notifications showing now (only with both switches on)
 * - dismiss {key}: the PC dismissed it (only if "dismiss" is on)
 * - action {key, index, title, text?}: the PC pressed one of its buttons
 *   (fired only after PhoneNotifications.act checks it again); true if fired
 * - setClipboard {text}: the PC's clipboard (only if "clipboard" is on).
 *   Android 10+ stops apps reading the clipboard in the background; writing
 *   it is allowed (Android 13+ shows its own "copied" notice).
 *
 * And calls into Dart: posted {…}, removed key.
 */
class Continuity(private val activity: Activity, messenger: BinaryMessenger) {
    private val channel = MethodChannel(messenger, "mira/continuity")
    private val main = Handler(Looper.getMainLooper())
    private val app: Context = activity.applicationContext

    init {
        channel.setMethodCallHandler { call, result ->
            try {
                when (call.method) {
                    "status" -> result.success(status())
                    "set" -> {
                        val e = PhoneNotifications.prefs(app).edit()
                        call.argument<Boolean>("enabled")?.let { e.putBoolean("enabled", it) }
                        call.argument<Boolean>("newApps")?.let { e.putBoolean("new_apps", it) }
                        call.argument<Boolean>("dismiss")?.let { e.putBoolean("dismiss", it) }
                        call.argument<Boolean>("clipboard")?.let { e.putBoolean("clipboard", it) }
                        val pkg = call.argument<String>("app")
                        val on = call.argument<Boolean>("on")
                        if (pkg != null && on != null) e.putBoolean("app:$pkg", on)
                        e.apply()
                        result.success(status())
                    }
                    "openAccess" -> {
                        openAccess()
                        result.success(null)
                    }
                    "active" -> result.success(PhoneNotifications.instance?.active() ?: emptyList<Any>())
                    "dismiss" -> {
                        val key = call.argument<String>("key") ?: ""
                        if (PhoneNotifications.prefs(app).getBoolean("dismiss", false) && key.isNotEmpty()) {
                            PhoneNotifications.instance?.dismiss(key)
                        }
                        result.success(null)
                    }
                    "action" -> {
                        val key = call.argument<String>("key") ?: ""
                        val index = call.argument<Int>("index") ?: -1
                        val title = call.argument<String>("title") ?: ""
                        val text = call.argument<String>("text")
                        result.success(key.isNotEmpty() && index >= 0 && (PhoneNotifications.instance?.act(key, index, title, text) ?: false))
                    }
                    "setClipboard" -> result.success(setClipboard(call.argument<String>("text") ?: ""))
                    else -> result.notImplemented()
                }
            } catch (e: Exception) {
                result.error("continuity", e.message ?: e.toString(), null)
            }
        }
        PhoneNotifications.sink = { method, arg -> main.post { channel.invokeMethod(method, arg) } }
    }

    fun release() {
        PhoneNotifications.sink = null
    }

    private fun status(): Map<String, Any?> {
        val p = PhoneNotifications.prefs(app)
        val apps = p.all.keys.filter { it.startsWith("seen:") }.map { k ->
            val pkg = k.removePrefix("seen:")
            mapOf("package" to pkg, "name" to (p.getString(k, pkg) ?: pkg), "on" to PhoneNotifications.allowed(app, pkg))
        }.sortedBy { (it["name"] as String).lowercase() }
        return mapOf(
            "enabled" to p.getBoolean("enabled", false),
            "access" to PhoneNotifications.hasAccess(app),
            "newApps" to p.getBoolean("new_apps", true),
            "dismiss" to p.getBoolean("dismiss", false),
            "clipboard" to p.getBoolean("clipboard", true),
            "apps" to apps,
        )
    }

    private fun openAccess() {
        val me = ComponentName(app, PhoneNotifications::class.java)
        val tries = buildList {
            if (Build.VERSION.SDK_INT >= 30) {
                add(Intent(Settings.ACTION_NOTIFICATION_LISTENER_DETAIL_SETTINGS).putExtra(Settings.EXTRA_NOTIFICATION_LISTENER_COMPONENT_NAME, me.flattenToString()))
            }
            add(Intent("android.settings.ACTION_NOTIFICATION_LISTENER_SETTINGS"))
        }
        for (i in tries) {
            try {
                activity.startActivity(i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                return
            } catch (_: Exception) {
            }
        }
    }

    private fun setClipboard(text: String): Boolean {
        if (text.isEmpty() || !PhoneNotifications.prefs(app).getBoolean("clipboard", true)) return false
        val cm = app.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return false
        return try {
            cm.setPrimaryClip(ClipData.newPlainText("From the PC", text))
            true
        } catch (_: Exception) {
            false
        }
    }
}
