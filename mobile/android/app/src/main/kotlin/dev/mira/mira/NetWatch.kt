package dev.mira.mira

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Build
import android.os.Handler
import android.os.Looper
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import java.net.Inet4Address
import java.net.NetworkInterface

/**
 * The phone's network interfaces, for the Rust link: which ones are USB
 * tethering, Wi-Fi, Ethernet (a USB-C adapter), mobile data or a VPN, with
 * their IPv4 addresses. The link dials the PC only over the first three
 * (never mobile data or a VPN) and probes the tether link for its PC.
 *
 * Channel "mira/net": "start" (returns the list and watches), "list",
 * "stop". Pushes "changed" (the list) when a network comes or goes, its
 * addresses change, or tethering / the USB connection changes state.
 * Nothing here opens a socket; reading interfaces needs only
 * ACCESS_NETWORK_STATE (normal, granted at install).
 *
 * USB tethering's interface (rndis0, ncm0, usb0) is not a [Network] the
 * app can see through ConnectivityManager, so the list comes from
 * [NetworkInterface] and each name is matched to a network's transport
 * when it is one ("" otherwise: the link knows tethering by its name).
 */
class NetWatch(private val context: Context, messenger: BinaryMessenger) {
    private val cm = context.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
    private val channel = MethodChannel(messenger, "mira/net")
    private val main = Handler(Looper.getMainLooper())
    private var callback: ConnectivityManager.NetworkCallback? = null
    private var receiver: BroadcastReceiver? = null
    private val push = Runnable { channel.invokeMethod("changed", list()) }

    init {
        channel.setMethodCallHandler { call, result ->
            when (call.method) {
                "start" -> { start(); result.success(list()) }
                "list" -> result.success(list())
                "stop" -> { stop(); result.success(null) }
                else -> result.notImplemented()
            }
        }
    }

    /** Several callbacks fire for one change: tell Dart once, shortly after. */
    private fun changed() {
        main.removeCallbacks(push)
        main.postDelayed(push, 300)
    }

    fun start() {
        val cm = cm ?: return
        if (callback != null) return
        val cb = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) = changed()
            override fun onLost(network: Network) = changed()
            override fun onLinkPropertiesChanged(network: Network, lp: LinkProperties) = changed()
            override fun onCapabilitiesChanged(network: Network, nc: NetworkCapabilities) = changed()
        }
        // Every network, those without internet included (an Ethernet
        // adapter or Wi-Fi with only the PC on it).
        val req = NetworkRequest.Builder()
            .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            .build()
        try {
            cm.registerNetworkCallback(req, cb)
            callback = cb
        } catch (_: Exception) {
        }
        // Tethering on/off and the USB connection's state: not networks
        // of their own, so no callback above covers them.
        val r = object : BroadcastReceiver() {
            override fun onReceive(c: Context, i: Intent) = changed()
        }
        val f = IntentFilter().apply {
            addAction("android.net.conn.TETHER_STATE_CHANGED")
            addAction("android.hardware.usb.action.USB_STATE")
        }
        try {
            if (Build.VERSION.SDK_INT >= 33) context.registerReceiver(r, f, Context.RECEIVER_NOT_EXPORTED)
            else @Suppress("UnspecifiedRegisterReceiverFlag") context.registerReceiver(r, f)
            receiver = r
        } catch (_: Exception) {
        }
    }

    fun stop() {
        callback?.let { runCatching { cm?.unregisterNetworkCallback(it) } }
        callback = null
        receiver?.let { runCatching { context.unregisterReceiver(it) } }
        receiver = null
        main.removeCallbacks(push)
    }

    /** {name, address, prefix, transport} per IPv4 address of each interface that is up. */
    fun list(): List<Map<String, Any>> {
        val transports = HashMap<String, String>()
        cm?.let { cm ->
            @Suppress("DEPRECATION") // allNetworks: the one way to list them all at once
            val networks = try { cm.allNetworks } catch (_: Exception) { emptyArray() }
            for (n in networks) {
                val lp = try { cm.getLinkProperties(n) } catch (_: Exception) { null } ?: continue
                val nc = try { cm.getNetworkCapabilities(n) } catch (_: Exception) { null } ?: continue
                val name = lp.interfaceName ?: continue
                transports[name] = transportOf(nc)
            }
        }
        val out = ArrayList<Map<String, Any>>()
        val all = try { NetworkInterface.getNetworkInterfaces()?.toList() } catch (_: Exception) { null } ?: return out
        for (ni in all) {
            val up = try { ni.isUp && !ni.isLoopback } catch (_: Exception) { false }
            if (!up) continue
            for (ia in ni.interfaceAddresses) {
                val a = ia.address as? Inet4Address ?: continue
                out.add(
                    mapOf(
                        "name" to ni.name,
                        "address" to (a.hostAddress ?: continue),
                        "prefix" to ia.networkPrefixLength.toInt(),
                        "transport" to (transports[ni.name] ?: ""),
                    ),
                )
            }
        }
        return out
    }

    private fun transportOf(nc: NetworkCapabilities): String = when {
        nc.hasTransport(NetworkCapabilities.TRANSPORT_VPN) -> "vpn"
        nc.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> "cellular"
        nc.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> "wifi"
        nc.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) -> "ethernet"
        Build.VERSION.SDK_INT >= 31 && nc.hasTransport(NetworkCapabilities.TRANSPORT_USB) -> "usb"
        nc.hasTransport(NetworkCapabilities.TRANSPORT_BLUETOOTH) -> "bluetooth"
        else -> "other"
    }
}
