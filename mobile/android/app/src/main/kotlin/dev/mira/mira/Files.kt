package dev.mira.mira

import android.app.Activity
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.ParcelFileDescriptor
import android.os.StatFs
import android.os.ext.SdkExtensions
import android.provider.MediaStore
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import java.io.File

/**
 * File sharing, the Android side (channel "mira/files"). The transfers
 * themselves run in Rust (mira_xfer); this opens what's sent and makes
 * room for what arrives. No storage permission anywhere:
 *
 * - pickMedia: Android's photo picker (photos and videos), pickFiles: the
 *   system file picker. Both answer with readable descriptors the Rust
 *   side takes over ({fd, name, size, mime, path, cleanup}).
 * - takeShared: what the share sheet (ShareActivity) queued before the app
 *   ran; later shares arrive as "shared" calls.
 * - create {name, mime, size}: a pending MediaStore item (Pictures/Mira,
 *   Movies/Mira, else Download/Mira) after a free-space check: {fd, uri}.
 *   Android 7–9: the app's own Download/Mira folder.
 * - publish {uri, name, mime, from}: verified, so visible now (gallery),
 *   and a notification with Open / Share. discard {uri}: drop it.
 * - open / share {uri}: from the app's transfer list, with the type the
 *   phone has for the file (MediaStore), never the PC's. App packages and
 *   files without a type have no Open.
 */
class Files(private val activity: Activity, messenger: BinaryMessenger) {
    private val channel = MethodChannel(messenger, "mira/files")
    private var picking: MethodChannel.Result? = null

    companion object {
        const val PICK = 0x4d46
        private const val MARGIN = 64L shl 20
    }

    init {
        channel.setMethodCallHandler { call, result ->
            try {
                when (call.method) {
                    "pickMedia" -> pick(true, result)
                    "pickFiles" -> pick(false, result)
                    "takeShared" -> result.success(ShareInbox.take())
                    "create" -> result.success(
                        create(call.argument<String>("name") ?: "file", call.argument<String>("mime") ?: "", (call.argument<Number>("size") ?: 0).toLong())
                    )
                    "publish" -> {
                        publish(call.argument<String>("uri") ?: "", call.argument<String>("name") ?: "", call.argument<String>("mime") ?: "", call.argument<String>("from") ?: "PC")
                        result.success(null)
                    }
                    "discard" -> {
                        discard(call.argument<String>("uri") ?: "")
                        result.success(null)
                    }
                    "open" -> result.success(open(call.argument<String>("uri") ?: "", share = false))
                    "share" -> result.success(open(call.argument<String>("uri") ?: "", share = true))
                    else -> result.notImplemented()
                }
            } catch (e: Exception) {
                result.error("files", e.message ?: e.toString(), null)
            }
        }
        ShareInbox.listener = { items -> activity.runOnUiThread { channel.invokeMethod("shared", items) } }
    }

    fun release() {
        ShareInbox.listener = null
    }

    // ---- sending -------------------------------------------------------------

    private fun photoPickerAvailable(): Boolean =
        Build.VERSION.SDK_INT >= 33 || (Build.VERSION.SDK_INT >= 30 && SdkExtensions.getExtensionVersion(Build.VERSION_CODES.R) >= 2)

    private fun pick(media: Boolean, result: MethodChannel.Result) {
        picking?.success(emptyList<Any>())
        picking = result
        val i = if (media && photoPickerAvailable()) {
            Intent(MediaStore.ACTION_PICK_IMAGES).putExtra(MediaStore.EXTRA_PICK_IMAGES_MAX, MediaStore.getPickImagesMaxLimit())
        } else if (media) {
            Intent(Intent.ACTION_GET_CONTENT).setType("*/*").addCategory(Intent.CATEGORY_OPENABLE)
                .putExtra(Intent.EXTRA_MIME_TYPES, arrayOf("image/*", "video/*"))
                .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        } else {
            Intent(Intent.ACTION_OPEN_DOCUMENT).setType("*/*").addCategory(Intent.CATEGORY_OPENABLE)
                .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        }
        try {
            activity.startActivityForResult(i, PICK)
        } catch (e: Exception) {
            picking = null
            result.error("files", "No picker on this phone", null)
        }
    }

    /** From MainActivity.onActivityResult. */
    fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?): Boolean {
        if (requestCode != PICK) return false
        val r = picking ?: return true
        picking = null
        if (resultCode != Activity.RESULT_OK || data == null) {
            r.success(emptyList<Any>())
            return true
        }
        val uris = mutableListOf<Uri>()
        data.clipData?.let { c -> for (k in 0 until c.itemCount) c.getItemAt(k).uri?.let(uris::add) }
        if (uris.isEmpty()) data.data?.let(uris::add)
        Thread {
            val items = uris.take(500).mapNotNull { Shared.open(activity, it, null) }
            activity.runOnUiThread { r.success(items) }
        }.start()
        return true
    }

    // ---- receiving -------------------------------------------------------------

    private fun freeBytes(): Long = try {
        StatFs(Environment.getExternalStorageDirectory().path).availableBytes
    } catch (_: Exception) {
        Long.MAX_VALUE
    }

    private fun create(name: String, mime: String, size: Long): Map<String, Any?> {
        val free = freeBytes()
        if (free < size + MARGIN) throw IllegalStateException("Not enough space on the phone (${free shr 20} MB free)")
        val cr = activity.contentResolver
        if (Build.VERSION.SDK_INT >= 29) {
            val (collection, dir) = when {
                mime.startsWith("image/") -> MediaStore.Images.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY) to "${Environment.DIRECTORY_PICTURES}/Mira"
                mime.startsWith("video/") -> MediaStore.Video.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY) to "${Environment.DIRECTORY_MOVIES}/Mira"
                else -> MediaStore.Downloads.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY) to "${Environment.DIRECTORY_DOWNLOADS}/Mira"
            }
            fun values(path: String) = ContentValues().apply {
                put(MediaStore.MediaColumns.DISPLAY_NAME, name)
                if (mime.isNotEmpty()) put(MediaStore.MediaColumns.MIME_TYPE, mime)
                put(MediaStore.MediaColumns.RELATIVE_PATH, path)
                put(MediaStore.MediaColumns.IS_PENDING, 1)
            }
            // A type the gallery won't take goes to Download/Mira instead.
            val uri = try {
                cr.insert(collection, values(dir))
            } catch (_: Exception) {
                null
            } ?: cr.insert(MediaStore.Downloads.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY), values("${Environment.DIRECTORY_DOWNLOADS}/Mira"))
            ?: throw IllegalStateException("The phone couldn't make the file")
            val pfd = try { cr.openFileDescriptor(uri, "w") } catch (_: Exception) { null }
            if (pfd == null) {
                cr.delete(uri, null, null)
                throw IllegalStateException("The phone couldn't open the file")
            }
            return mapOf("fd" to pfd.detachFd(), "uri" to uri.toString())
        }
        // Android 7–9: no storage permission means the app's own folder.
        val dir = File(activity.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS), "Mira").apply { mkdirs() }
        val dot = name.lastIndexOf('.').takeIf { it > 0 } ?: name.length
        var f = File(dir, name)
        var n = 1
        while (!f.createNewFile()) f = File(dir, "${name.substring(0, dot)} (${n++})${name.substring(dot)}")
        val pfd = ParcelFileDescriptor.open(f, ParcelFileDescriptor.MODE_WRITE_ONLY or ParcelFileDescriptor.MODE_TRUNCATE)
        return mapOf("fd" to pfd.detachFd(), "uri" to Uri.fromFile(f).toString())
    }

    private fun publish(uriText: String, name: String, mime: String, from: String) {
        val uri = Uri.parse(uriText)
        if (uri.scheme == "content") {
            activity.contentResolver.update(uri, ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }, null, null)
        }
        notifyReceived(uri, name, mime, from)
    }

    private fun discard(uriText: String) {
        val uri = Uri.parse(uriText)
        try {
            when (uri.scheme) {
                "content" -> activity.contentResolver.delete(uri, null, null)
                "file" -> uri.path?.let { File(it).delete() }
            }
        } catch (_: Exception) {
        }
    }

    /** The type the phone itself has for a received file (MediaStore), never the PC's say. */
    private fun typeOf(uri: Uri): String = try {
        activity.contentResolver.getType(uri)
    } catch (_: Exception) {
        null
    } ?: ""

    /** The file's name as MediaStore keeps it. */
    private fun nameOf(uri: Uri): String = try {
        activity.contentResolver.query(uri, arrayOf(MediaStore.MediaColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) c.getString(0) else null
        }
    } catch (_: Exception) {
        null
    } ?: ""

    private val packageNames = listOf(".apk", ".apks", ".xapk", ".apkm", ".aab")

    /**
     * The type to open a received file with, or null: no Open at all. An app
     * package would offer to install it, so never from here; a file without
     * a definite type isn't opened either (a wildcard could reach anything).
     */
    private fun openType(uri: Uri): String? {
        val type = typeOf(uri).lowercase()
        if (type.isEmpty() || '*' in type || type == "application/vnd.android.package-archive") return null
        val names = listOf(nameOf(uri), uri.lastPathSegment ?: "").map { it.lowercase() }
        if (names.any { n -> packageNames.any { n.endsWith(it) } }) return null
        return type
    }

    private fun viewIntent(uri: Uri, type: String) =
        Intent(Intent.ACTION_VIEW).setDataAndType(uri, type).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)

    private fun shareIntent(uri: Uri) = Intent.createChooser(
        Intent(Intent.ACTION_SEND).setType(typeOf(uri).ifEmpty { "application/octet-stream" }).putExtra(Intent.EXTRA_STREAM, uri).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION),
        null,
    )

    /** The phone's own type decides; what the app passes as the type isn't used. */
    private fun open(uriText: String, share: Boolean): Boolean {
        val uri = Uri.parse(uriText)
        if (uri.scheme != "content") return false // Android 7–9 files can't be handed to other apps
        val intent = if (share) shareIntent(uri) else viewIntent(uri, openType(uri) ?: return false)
        return try {
            activity.startActivity(intent)
            true
        } catch (_: Exception) {
            false
        }
    }

    private fun notifyReceived(uri: Uri, name: String, mime: String, from: String) {
        val nm = activity.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        if (Build.VERSION.SDK_INT >= 26) {
            nm.createNotificationChannel(NotificationChannel("files", "Files from the PC", NotificationManager.IMPORTANCE_DEFAULT))
        }
        val type = if (uri.scheme == "content") typeOf(uri) else mime
        val what = when {
            type.startsWith("image/") -> "Photo"
            type.startsWith("video/") -> "Video"
            else -> "File"
        }
        val id = (uri.toString().hashCode() and 0x7fffffff)
        val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        val b = (if (Build.VERSION.SDK_INT >= 26) android.app.Notification.Builder(activity, "files")
        else @Suppress("DEPRECATION") android.app.Notification.Builder(activity))
            .setSmallIcon(android.R.drawable.stat_sys_download_done)
            .setContentTitle("$what from $from")
            .setContentText(name)
            .setAutoCancel(true)
        if (uri.scheme == "content") {
            openType(uri)?.let { t ->
                val view = PendingIntent.getActivity(activity, id, viewIntent(uri, t), flags)
                b.setContentIntent(view)
                b.addAction(android.app.Notification.Action.Builder(null as android.graphics.drawable.Icon?, "Open", view).build())
            }
            val share = PendingIntent.getActivity(activity, id + 1, shareIntent(uri), flags)
            b.addAction(android.app.Notification.Action.Builder(null as android.graphics.drawable.Icon?, "Share", share).build())
        }
        try {
            nm.notify("file", id, b.build())
        } catch (_: SecurityException) {
            // Notifications not allowed: the app's list still has it.
        }
    }
}
