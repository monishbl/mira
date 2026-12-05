package dev.mira.mira

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import android.os.Handler
import android.os.Looper
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import java.net.Inet4Address

/**
 * PCs running Mira on this network: DNS-SD `_mira._tcp` through Android's
 * NsdManager (the system's own mDNS responder: multicast on the LAN only,
 * never the internet; no multicast lock and no extra permission needed,
 * NEARBY_WIFI_DEVICES included, since the system service does the
 * multicast).
 *
 * Channel "mira/discovery": start / stop. Pushes "found" {name, address,
 * port, host, os, fp, proto} and "lost" {name}. What a PC advertises is a
 * hint only: the app still pairs (code typed on the PC) or connects with
 * the key it paired with, and the Rust link refuses non-LAN addresses.
 */
class Discovery(context: Context, messenger: BinaryMessenger) {
    private val nsd = context.getSystemService(Context.NSD_SERVICE) as? NsdManager
    private val channel = MethodChannel(messenger, "mira/discovery")
    private val main = Handler(Looper.getMainLooper())
    private var listener: NsdManager.DiscoveryListener? = null
    /** NsdManager resolves one service at a time before Android 14. */
    private val queue = ArrayDeque<NsdServiceInfo>()
    private var resolving = false

    init {
        channel.setMethodCallHandler { call, result ->
            when (call.method) {
                "start" -> { start(); result.success(nsd != null) }
                "stop" -> { stop(); result.success(null) }
                else -> result.notImplemented()
            }
        }
    }

    private fun push(method: String, args: Map<String, Any?>) = main.post {
        channel.invokeMethod(method, args)
    }

    fun start() {
        val nsd = nsd ?: return
        if (listener != null) return
        val l = object : NsdManager.DiscoveryListener {
            override fun onDiscoveryStarted(serviceType: String) {}
            override fun onDiscoveryStopped(serviceType: String) {}
            override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) {
                main.post { listener = null }
            }
            override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) {}
            override fun onServiceFound(info: NsdServiceInfo) {
                main.post { enqueue(info) }
            }
            override fun onServiceLost(info: NsdServiceInfo) {
                push("lost", mapOf("name" to info.serviceName))
            }
        }
        listener = l
        try {
            nsd.discoverServices("_mira._tcp", NsdManager.PROTOCOL_DNS_SD, l)
        } catch (_: Exception) {
            listener = null
        }
    }

    fun stop() {
        val l = listener ?: return
        listener = null
        queue.clear()
        try {
            nsd?.stopServiceDiscovery(l)
        } catch (_: Exception) {
        }
    }

    private fun enqueue(info: NsdServiceInfo) {
        if (queue.size > 16) return
        queue.addLast(info)
        next()
    }

    @Suppress("DEPRECATION") // resolveService: fine on every version we run on
    private fun next() {
        val nsd = nsd ?: return
        if (resolving || listener == null) return
        val info = queue.removeFirstOrNull() ?: return
        resolving = true
        nsd.resolveService(info, object : NsdManager.ResolveListener {
            override fun onResolveFailed(info: NsdServiceInfo, errorCode: Int) {
                main.post {
                    resolving = false
                    next()
                }
            }

            override fun onServiceResolved(info: NsdServiceInfo) {
                found(info)
                main.post {
                    resolving = false
                    next()
                }
            }
        })
    }

    private fun found(info: NsdServiceInfo) {
        val addr = address(info) ?: return
        fun txt(k: String) = info.attributes[k]?.let { String(it, Charsets.UTF_8) }?.take(64)
        push(
            "found",
            mapOf(
                "name" to info.serviceName.take(64),
                "address" to addr,
                "port" to info.port,
                "host" to (txt("host") ?: info.serviceName.take(64)),
                "os" to (txt("os") ?: ""),
                "fp" to (txt("fp") ?: ""),
                "proto" to (txt("proto") ?: ""),
            ),
        )
    }

    /** The PC's IPv4 address (the device port listens on IPv4). */
    private fun address(info: NsdServiceInfo): String? {
        val all = if (Build.VERSION.SDK_INT >= 34) info.hostAddresses
        else @Suppress("DEPRECATION") listOfNotNull(info.host)
        return all.firstOrNull { it is Inet4Address }?.hostAddress
    }
}
