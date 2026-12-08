package dev.mira.mira

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.hardware.usb.UsbAccessory
import android.hardware.usb.UsbManager
import android.net.LocalServerSocket
import android.net.LocalSocket
import android.os.Build
import android.os.ParcelFileDescriptor
import android.os.Process
import android.util.Log
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.nio.ByteBuffer
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import kotlin.random.Random

/**
 * USB to the PC without USB debugging: Android Open Accessory.
 *
 * The PC (mirad) switches the plugged-in phone into accessory mode; Android
 * then hands this app the accessory (after a one-time "Open Mira?" prompt).
 * The link (Rust) dials the abstract socket `@mira-usb`; each connection
 * becomes a channel multiplexed over the accessory's bulk pipe, and the PC
 * side connects it to the daemon on its own loopback (the same trust as
 * `adb reverse`: the cable). Only this app's own process may connect.
 *
 * Wire format, both ways: type u8, channel u32 BE, length u32 BE, payload.
 * Writes never end on a multiple of 64 bytes (a NOP frame is appended), so
 * no USB transfer is left waiting for a zero-length packet.
 */
object UsbLink {
    private const val TAG = "MiraUsb"
    private const val SOCKET = "mira-usb"
    private const val ACTION_PERMISSION = "dev.mira.mira.USB_PERMISSION"

    // Frame types (mirad's aoa.rs has the same).
    private const val NOP = 0
    private const val OPEN = 1
    private const val DATA = 2
    private const val CLOSE = 3
    private const val HELLO = 4 // phone → PC: a fresh start, drop old channels
    private const val HEADER = 9
    private const val CHUNK = 16 * 1024 - HEADER - HEADER

    private var started = false
    private lateinit var app: Context
    @Volatile private var pfd: ParcelFileDescriptor? = null
    @Volatile private var out: FileOutputStream? = null
    private val writeLock = Any()
    private val channels = ConcurrentHashMap<Int, LocalSocket>()
    private val nextChannel = AtomicInteger(Random.nextInt(1, 1 shl 30))

    /** Call once (idempotent): listen on the socket, pick up an attached accessory. */
    fun start(context: Context) {
        app = context.applicationContext
        if (started) {
            checkAttached()
            return
        }
        started = true
        Thread({ serveSocket() }, "mira-usb-accept").apply { isDaemon = true }.start()
        val filter = IntentFilter().apply {
            addAction(ACTION_PERMISSION)
            addAction(UsbManager.ACTION_USB_ACCESSORY_DETACHED)
        }
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(c: Context, i: Intent) {
                when (i.action) {
                    ACTION_PERMISSION -> checkAttached()
                    // Before Android 13 any app can send this: only close
                    // once the PC's accessory is really gone.
                    UsbManager.ACTION_USB_ACCESSORY_DETACHED ->
                        if (usb().accessoryList?.any(::ours) != true) close("detached")
                }
            }
        }
        if (Build.VERSION.SDK_INT >= 33) app.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
        else @Suppress("UnspecifiedRegisterReceiverFlag") app.registerReceiver(receiver, filter)
        checkAttached()
    }

    /** From the "accessory attached" intent (permission is implied). */
    fun attached(context: Context, accessory: UsbAccessory?) {
        start(context)
        if (accessory != null) open(accessory)
    }

    /** Whether the PC's accessory is open right now. */
    val connected: Boolean get() = out != null

    private fun usb() = app.getSystemService(Context.USB_SERVICE) as UsbManager

    private fun ours(a: UsbAccessory) = a.manufacturer == "Mira" && a.model == "Mira Link"

    private fun checkAttached() {
        if (out != null) return
        val a = usb().accessoryList?.firstOrNull(::ours) ?: return
        if (usb().hasPermission(a)) {
            open(a)
        } else {
            val flags = PendingIntent.FLAG_UPDATE_CURRENT or (if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0)
            val pi = PendingIntent.getBroadcast(app, 0, Intent(ACTION_PERMISSION).setPackage(app.packageName), flags)
            usb().requestPermission(a, pi)
        }
    }

    @Synchronized
    private fun open(a: UsbAccessory) {
        if (out != null || !ours(a)) return
        val fd = try {
            usb().openAccessory(a)
        } catch (e: Exception) {
            Log.w(TAG, "open failed: $e"); null
        } ?: return
        pfd = fd
        val input = FileInputStream(fd.fileDescriptor)
        out = FileOutputStream(fd.fileDescriptor)
        Log.i(TAG, "accessory open")
        send(HELLO, 0, ByteArray(0), 0)
        Thread({ readUsb(input) }, "mira-usb-read").apply { isDaemon = true }.start()
    }

    @Synchronized
    private fun close(why: String) {
        if (out == null) return
        Log.i(TAG, "accessory closed: $why")
        out = null
        try { pfd?.close() } catch (_: IOException) {}
        pfd = null
        for (s in channels.values) try { s.close() } catch (_: IOException) {}
        channels.clear()
    }

    // ---- the PC → phone direction ----------------------------------------------------------

    private fun readUsb(input: InputStream) {
        val buf = ByteArray(16 * 1024)
        var pending = ByteArray(64 * 1024)
        var len = 0
        try {
            while (true) {
                val n = input.read(buf)
                if (n < 0) break
                if (n == 0) continue
                if (len + n > pending.size) pending = pending.copyOf(maxOf(pending.size * 2, len + n))
                System.arraycopy(buf, 0, pending, len, n)
                len += n
                var at = 0
                while (len - at >= HEADER) {
                    val h = ByteBuffer.wrap(pending, at, HEADER)
                    val type = h.get().toInt() and 0xff
                    val ch = h.getInt()
                    val size = h.getInt()
                    if (size < 0 || size > 1 shl 20) throw IOException("bad frame")
                    if (len - at < HEADER + size) break
                    deliver(type, ch, pending, at + HEADER, size)
                    at += HEADER + size
                }
                if (at > 0) {
                    System.arraycopy(pending, at, pending, 0, len - at)
                    len -= at
                }
            }
        } catch (e: IOException) {
            Log.i(TAG, "read ended: $e")
        }
        close("read ended")
    }

    private fun deliver(type: Int, ch: Int, b: ByteArray, off: Int, n: Int) {
        val s = channels[ch] ?: return
        when (type) {
            DATA -> try {
                s.outputStream.write(b, off, n)
            } catch (_: IOException) {
                drop(ch, tell = true)
            }
            CLOSE -> drop(ch, tell = false)
        }
    }

    // ---- the phone → PC direction ----------------------------------------------------------

    private fun serveSocket() {
        val server = try {
            LocalServerSocket(SOCKET)
        } catch (e: IOException) {
            Log.w(TAG, "can't listen on @$SOCKET: $e"); return
        }
        while (true) {
            val s = try { server.accept() } catch (_: IOException) { continue }
            // Only this app (the link runs in this process) may use the cable.
            val uid = try { s.peerCredentials.uid } catch (_: IOException) { -1 }
            if (uid != Process.myUid() || out == null) {
                try { s.close() } catch (_: IOException) {}
                continue
            }
            val ch = nextChannel.getAndIncrement() and 0x7fffffff
            channels[ch] = s
            send(OPEN, ch, ByteArray(0), 0)
            Thread({ pumpSocket(ch, s) }, "mira-usb-ch$ch").apply { isDaemon = true }.start()
        }
    }

    private fun pumpSocket(ch: Int, s: LocalSocket) {
        val buf = ByteArray(CHUNK)
        try {
            val input = s.inputStream
            while (true) {
                val n = input.read(buf)
                if (n < 0) break
                if (n > 0 && !send(DATA, ch, buf, n)) break
            }
        } catch (_: IOException) {}
        drop(ch, tell = true)
    }

    private fun drop(ch: Int, tell: Boolean) {
        val s = channels.remove(ch) ?: return
        try { s.close() } catch (_: IOException) {}
        if (tell) send(CLOSE, ch, ByteArray(0), 0)
    }

    /** One frame (plus a NOP if it would end on a 64-byte boundary), in one write. */
    private fun send(type: Int, ch: Int, payload: ByteArray, n: Int): Boolean {
        val o = out ?: return false
        var total = HEADER + n
        val pad = total % 64 == 0
        if (pad) total += HEADER
        val b = ByteBuffer.allocate(total)
        b.put(type.toByte()).putInt(ch).putInt(n).put(payload, 0, n)
        if (pad) b.put(NOP.toByte()).putInt(0).putInt(0)
        return try {
            synchronized(writeLock) { o.write(b.array()) }
            true
        } catch (e: IOException) {
            close("write: $e")
            false
        }
    }
}
