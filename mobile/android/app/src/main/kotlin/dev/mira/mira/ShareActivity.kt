package dev.mira.mira

import android.app.Activity
import android.app.AlertDialog
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import android.widget.Toast
import org.json.JSONArray
import java.io.File
import java.io.FileInputStream

/**
 * "Mira" in Android's share sheet: photos, videos, any files, texts and
 * links to the PC (ACTION_SEND / SEND_MULTIPLE). No permissions: it reads
 * only what the sharing app granted (content URIs), opens each right away
 * (the descriptor outlives the grant) and hands it to the app, which sends
 * it over whatever link is up, or queues it ("waiting for PC").
 *
 * Any app can share to Mira, so nothing goes until the user says Send
 * ("Send 2 items to desk?"); Cancel drops it all.
 *
 * Mira running: the user stays where they were (a toast says it's on its
 * way). Not running: Mira opens and takes the queue.
 *
 * Guarded against being used as a confused deputy: only content:// URIs,
 * never one of Mira's own (a file:// or self-provider URI could otherwise
 * make Mira send its own private files, like the link key).
 */
class ShareActivity : Activity() {
    /** Opened but not yet sent or dropped (closed if the user never answers). */
    private var held: List<Map<String, Any?>> = emptyList()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val i = intent
        // Reading names and copying pipes can take a moment: off the main thread.
        Thread {
            val items = try { Shared.fromIntent(this, i) } catch (_: Exception) { emptyList() }
            runOnUiThread {
                if (isFinishing || isDestroyed) {
                    Shared.release(items)
                } else if (items.isEmpty()) {
                    Toast.makeText(this, "Nothing Mira can send", Toast.LENGTH_SHORT).show()
                    finish()
                } else {
                    confirm(items)
                }
            }
        }.start()
    }

    /** Any app can share to Mira: the user says yes before anything goes to the PC. */
    private fun confirm(items: List<Map<String, Any?>>) {
        held = items
        val n = items.size
        AlertDialog.Builder(this, android.R.style.Theme_DeviceDefault_Dialog_Alert)
            .setMessage("Send $n item${if (n == 1) "" else "s"} to ${pcName()}?")
            .setPositiveButton("Send") { _, _ -> send() }
            .setNegativeButton("Cancel") { _, _ -> }
            .setOnDismissListener { finish() }
            .show()
    }

    private fun send() {
        val items = held
        held = emptyList()
        if (ShareInbox.add(items)) {
            Toast.makeText(this, "Sending to your PC…", Toast.LENGTH_SHORT).show()
        } else {
            startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        }
    }

    override fun onDestroy() {
        Shared.release(held) // cancelled, or the dialog went away unanswered
        held = emptyList()
        super.onDestroy()
    }

    /** The PC the app is paired with, as the app saved it ("your PC" if none). */
    private fun pcName(): String = try {
        val p = getSharedPreferences("FlutterSharedPreferences", MODE_PRIVATE)
        val active = p.getString("flutter.active_pc", null)
        val pcs = JSONArray(p.getString("flutter.pcs", "[]"))
        (0 until pcs.length()).map { pcs.getJSONObject(it) }
            .firstOrNull { it.optString("key") == active }
            ?.optString("name")?.takeIf { it.isNotBlank() } ?: "your PC"
    } catch (_: Exception) {
        "your PC"
    }
}

/** Shared items waiting for the app (Dart takes them), or handed straight to it. */
object ShareInbox {
    private val pending = mutableListOf<Map<String, Any?>>()

    /** Set while the app's engine runs (Files plugin). */
    var listener: ((List<Map<String, Any?>>) -> Unit)? = null
        @Synchronized set

    /** True: the running app took them; false: queued until it starts. */
    @Synchronized
    fun add(items: List<Map<String, Any?>>): Boolean {
        val l = listener
        if (l != null) {
            l(items)
            return true
        }
        pending.addAll(items)
        return false
    }

    @Synchronized
    fun take(): List<Map<String, Any?>> {
        val r = pending.toList()
        pending.clear()
        return r
    }
}

/** Opening shared or picked content: {fd, name, size, mime, path, cleanup} or {text}. */
object Shared {
    fun fromIntent(ctx: Context, i: Intent?): List<Map<String, Any?>> {
        if (i == null) return emptyList()
        val type = i.type
        return when (i.action) {
            Intent.ACTION_SEND -> {
                val uri = streamOf(i)
                if (uri != null) listOfNotNull(open(ctx, uri, type))
                else {
                    val text = i.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()?.trim()
                    if (text.isNullOrEmpty()) emptyList() else listOf(mapOf("text" to text.take(1 shl 20)))
                }
            }
            Intent.ACTION_SEND_MULTIPLE -> streamsOf(i).take(500).mapNotNull { open(ctx, it, type) }
            else -> emptyList()
        }
    }

    @Suppress("DEPRECATION")
    private fun streamOf(i: Intent): Uri? =
        if (Build.VERSION.SDK_INT >= 33) i.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
        else i.getParcelableExtra(Intent.EXTRA_STREAM) as? Uri

    @Suppress("DEPRECATION")
    private fun streamsOf(i: Intent): List<Uri> =
        (if (Build.VERSION.SDK_INT >= 33) i.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
        else i.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM)) ?: emptyList()

    /** Drops opened items that won't be sent: their descriptors and cache copies. */
    fun release(items: List<Map<String, Any?>>) {
        for (m in items) {
            (m["fd"] as? Int)?.let { fd -> try { ParcelFileDescriptor.adoptFd(fd).close() } catch (_: Exception) {} }
            (m["cleanup"] as? String)?.let { File(it).parentFile?.deleteRecursively() }
        }
    }

    /** Never Mira's own data: content:// only, and no provider of this app. */
    fun allowed(ctx: Context, uri: Uri): Boolean {
        if (uri.scheme != "content") return false
        val auth = uri.authority ?: return false
        val pkg = ctx.packageName
        if (auth == pkg || auth.startsWith("$pkg.")) return false
        return try {
            ctx.packageManager.resolveContentProvider(auth, 0)?.packageName != pkg
        } catch (_: Exception) {
            true
        }
    }

    /** Opens one item; null if it can't be read (or isn't allowed). */
    fun open(ctx: Context, uri: Uri, typeHint: String?): Map<String, Any?>? {
        if (!allowed(ctx, uri)) return null
        val cr = ctx.contentResolver
        var name = uri.lastPathSegment?.substringAfterLast('/') ?: "file"
        var size = -1L
        try {
            cr.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
                if (c.moveToFirst()) {
                    val n = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    val s = c.getColumnIndex(OpenableColumns.SIZE)
                    if (n >= 0 && !c.isNull(n)) name = c.getString(n)
                    if (s >= 0 && !c.isNull(s)) size = c.getLong(s)
                }
            }
        } catch (_: Exception) {
        }
        val mime = cr.getType(uri) ?: typeHint?.takeIf { !it.contains('*') } ?: "application/octet-stream"
        val pfd = try { cr.openFileDescriptor(uri, "r") } catch (_: Exception) { null } ?: return null
        if (pfd.statSize >= 0) size = pfd.statSize
        if (size >= 0) {
            return mapOf("fd" to pfd.detachFd(), "name" to name, "size" to size, "mime" to mime, "path" to uri.toString(), "cleanup" to null)
        }
        // A stream of unknown length: a copy in the cache, deleted once sent.
        return try {
            val dir = File(ctx.cacheDir, "share/${System.nanoTime()}").apply { mkdirs() }
            val f = File(dir, name.replace(Regex("[/\\\\\u0000]"), "_").ifEmpty { "file" })
            FileInputStream(pfd.fileDescriptor).use { inp -> f.outputStream().use { inp.copyTo(it) } }
            pfd.close()
            val copy = ParcelFileDescriptor.open(f, ParcelFileDescriptor.MODE_READ_ONLY)
            mapOf("fd" to copy.detachFd(), "name" to name, "size" to f.length(), "mime" to mime, "path" to uri.toString(), "cleanup" to f.path)
        } catch (_: Exception) {
            pfd.close()
            null
        }
    }
}
