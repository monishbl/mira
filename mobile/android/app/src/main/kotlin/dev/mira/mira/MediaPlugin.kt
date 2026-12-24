package dev.mira.mira

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import android.hardware.camera2.CameraManager
import android.media.AudioAttributes
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.view.Surface
import android.view.WindowManager
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.EventChannel
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import io.flutter.view.TextureRegistry
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/**
 * Phone media for Mira: mic capture (PCM), camera capture (hardware H.264,
 * Annex-B with SPS/PPS before every key frame) and PCM playback of the PC's
 * audio. Captured data goes to Dart on the "mira/media/out" event channel as
 * {stream, data}; Dart forwards it into the Rust link as datagrams.
 */
class MediaPlugin(private val activity: Activity, messenger: BinaryMessenger, private val textures: TextureRegistry) {
    companion object {
        const val STREAM_MIC = 1
        const val STREAM_CAMERA = 2
        private const val PERM_REQUEST = 7701
    }

    private val main = Handler(Looper.getMainLooper())
    private var sink: EventChannel.EventSink? = null
    private var pendingPermission: (() -> Unit)? = null
    private var pendingDenied: (() -> Unit)? = null

    private var mic: MicCapture? = null
    private var camera: CameraCapture? = null
    private var player: PcmPlayer? = null
    private var previewTexture: TextureRegistry.SurfaceProducer? = null

    // ---- which phone input is the PC's mic ------------------------------------------------

    /** The user's pick ("builtin", "wired", "usb:<name>", "bt:<name>"). */
    private var wantedSource = "builtin"
    /** What the mic records from now (the pick, or the phone mic when it's gone). */
    private var activeSource = "builtin"
    private var commDevice = false // we routed call audio to a Bluetooth headset
    private var scoStarted = false

    private class MicInput(val id: String, val label: String, val kind: String, val dev: AudioDeviceInfo)

    private fun micInputs(): List<MicInput> {
        val out = LinkedHashMap<String, MicInput>()
        for (d in audio.getDevices(AudioManager.GET_DEVICES_INPUTS)) {
            val name = d.productName?.toString()?.trim().orEmpty()
            val bt = d.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO ||
                (Build.VERSION.SDK_INT >= 31 && d.type == AudioDeviceInfo.TYPE_BLE_HEADSET)
            val m = when {
                d.type == AudioDeviceInfo.TYPE_BUILTIN_MIC -> MicInput("builtin", "Phone mic", "builtin", d)
                d.type == AudioDeviceInfo.TYPE_WIRED_HEADSET -> MicInput("wired", "Wired headset", "wired", d)
                d.type == AudioDeviceInfo.TYPE_USB_HEADSET || d.type == AudioDeviceInfo.TYPE_USB_DEVICE ||
                    d.type == AudioDeviceInfo.TYPE_USB_ACCESSORY ->
                    MicInput("usb:$name", name.ifEmpty { "USB mic" }, "usb", d)
                bt -> MicInput("bt:$name", name.ifEmpty { "Bluetooth headset" }, "bt", d)
                else -> null
            } ?: continue
            if (m.id !in out) out[m.id] = m
        }
        // The phone mic first, then whatever is plugged in.
        return out.values.sortedBy { if (it.kind == "builtin") 0 else 1 }
    }

    private fun micInputsList(): List<Map<String, String>> =
        micInputs().map { mapOf("id" to it.id, "label" to it.label, "kind" to it.kind) }

    /** Point the mic at the user's pick (or the phone mic when that's not there). */
    private fun routeMic(restart: Boolean) {
        val inputs = micInputs()
        val pick = inputs.firstOrNull { it.id == wantedSource } ?: inputs.firstOrNull { it.kind == "builtin" }
        val id = pick?.id ?: "builtin"
        val changed = id != activeSource
        activeSource = id
        val m = mic ?: return
        if (!changed && !restart) return
        setBluetooth(if (pick?.kind == "bt") pick.dev else null)
        m.device = pick?.dev
        m.restart()
    }

    /** Bluetooth mics only record over SCO: bring the headset's call link up (or down). */
    private fun setBluetooth(dev: AudioDeviceInfo?) {
        try {
            if (dev == null) {
                if (commDevice && Build.VERSION.SDK_INT >= 31) audio.clearCommunicationDevice()
                if (scoStarted) {
                    @Suppress("DEPRECATION")
                    audio.stopBluetoothSco()
                    @Suppress("DEPRECATION")
                    audio.isBluetoothScoOn = false
                }
                commDevice = false
                scoStarted = false
                return
            }
            if (Build.VERSION.SDK_INT >= 31) {
                val out = audio.availableCommunicationDevices.firstOrNull {
                    (it.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO || it.type == AudioDeviceInfo.TYPE_BLE_HEADSET) &&
                        (it.address == dev.address || it.productName == dev.productName)
                }
                if (out != null) commDevice = audio.setCommunicationDevice(out)
            } else {
                @Suppress("DEPRECATION")
                audio.startBluetoothSco()
                @Suppress("DEPRECATION")
                audio.isBluetoothScoOn = true
                scoStarted = true
            }
        } catch (_: Exception) {
        }
    }

    private val deviceCallback = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>) = inputsChanged()
        override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) = inputsChanged()
    }

    /** A headset came or went: follow it, and tell the app. */
    private fun inputsChanged() {
        val before = activeSource
        routeMic(restart = false)
        if (mic != null && before != activeSource) {
            val label = micInputs().firstOrNull { it.id == activeSource }?.label ?: "Phone mic"
            status("mic", if (activeSource == "builtin" && wantedSource != "builtin") "Headset gone · using the phone mic" else "Mic: $label")
        }
        main.post { sink?.success(mapOf("event" to "micInputs", "inputs" to micInputsList(), "active" to activeSource)) }
    }

    /** The display's rotation in degrees (the camera's first guess at how the phone is held). */
    private fun displayDegrees(): Int {
        val r = if (Build.VERSION.SDK_INT >= 30) {
            activity.display?.rotation ?: Surface.ROTATION_0
        } else {
            @Suppress("DEPRECATION")
            (activity.getSystemService(Context.WINDOW_SERVICE) as WindowManager).defaultDisplay.rotation
        }
        return when (r) {
            Surface.ROTATION_90 -> 90
            Surface.ROTATION_180 -> 180
            Surface.ROTATION_270 -> 270
            else -> 0
        }
    }

    /** Stop the camera; its preview texture goes once the camera let go of it. */
    private fun stopCamera() {
        val t = previewTexture
        previewTexture = null
        val c = camera
        camera = null
        if (c != null) c.stop { t?.release() } else t?.release()
    }

    // ---- interruptions: calls take the mic (and often the camera) --------------------------

    private val audio = activity.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private var inCall = false
    // Android 12+ (only touched there; older versions poll while media runs).
    private val modeListener by lazy { AudioManager.OnModeChangedListener { checkCall() } }
    private var modeWatching = false // Android throws when removing a listener it doesn't have
    private val callPoll = object : Runnable {
        override fun run() {
            checkCall()
            if (mic != null || player != null) main.postDelayed(this, 1000)
        }
    }

    /** A phone or app call (WhatsApp, Meet…) has the audio: step aside, then come back. */
    private fun checkCall() {
        val call = audio.mode == AudioManager.MODE_IN_CALL || audio.mode == AudioManager.MODE_IN_COMMUNICATION ||
            audio.mode == AudioManager.MODE_RINGTONE
        if (call == inCall) return
        inCall = call
        if (call) {
            if (mic?.pause() == true) status("mic", "Mic paused for the call · resumes after")
            player?.pause()
        } else {
            if (mic?.resume() == true) status("mic", "Mic back on")
            player?.resume()
        }
    }

    private fun watchCalls() {
        if (Build.VERSION.SDK_INT >= 31) {
            if (!modeWatching) {
                audio.addOnModeChangedListener(activity.mainExecutor, modeListener)
                modeWatching = true
            }
        } else {
            main.removeCallbacks(callPoll)
            main.post(callPoll)
        }
        checkCall()
    }

    /** Tells the app (it shows a short note). */
    private fun status(kind: String, text: String) {
        main.post { sink?.success(mapOf("status" to kind, "text" to text)) }
    }

    /** Back in front (after a call, another app…): bring back what was paused. */
    fun onResume() {
        checkCall()
        if (!inCall && mic?.resume() == true) status("mic", "Mic back on")
        camera?.retry()
    }

    init {
        EventChannel(messenger, "mira/media/out").setStreamHandler(object : EventChannel.StreamHandler {
            override fun onListen(args: Any?, events: EventChannel.EventSink) { sink = events }
            override fun onCancel(args: Any?) { sink = null }
        })
        MethodChannel(messenger, "mira/media").setMethodCallHandler { call, result -> handle(call, result) }
        audio.registerAudioDeviceCallback(deviceCallback, main)
    }

    private fun emit(stream: Int, data: ByteArray) {
        main.post { sink?.success(mapOf("stream" to stream, "data" to data)) }
    }

    private fun handle(call: MethodCall, result: MethodChannel.Result) {
        try {
            when (call.method) {
                "startMic" -> withPermission(Manifest.permission.RECORD_AUDIO, result) {
                    mic?.stop()
                    call.argument<String>("source")?.let { wantedSource = it }
                    mic = MicCapture(call.argument<Int>("rate") ?: 48000) { emit(STREAM_MIC, it) }
                    routeMic(restart = true) // picks the input, then starts
                    watchCalls()
                    if (inCall) mic?.pause()
                    result.success(true)
                }
                "stopMic" -> { mic?.stop(); mic = null; setBluetooth(null); result.success(true) }
                "listMicInputs" -> {
                    if (mic == null) routeMic(restart = false)
                    result.success(mapOf("inputs" to micInputsList(), "active" to activeSource))
                }
                "setMicSource" -> {
                    wantedSource = call.argument<String>("source") ?: "builtin"
                    routeMic(restart = false)
                    result.success(activeSource)
                }
                "listCameras" -> {
                    val mgr = activity.getSystemService(Context.CAMERA_SERVICE) as CameraManager
                    result.success(Lenses.list(mgr).map { it.toMap() })
                }
                "startCamera" -> withPermission(Manifest.permission.CAMERA, result) {
                    stopCamera()
                    val producer = try { textures.createSurfaceProducer() } catch (_: Exception) { null }
                    previewTexture = producer
                    val cam = CameraCapture(
                        activity,
                        call.argument<Int>("width") ?: 1280,
                        call.argument<Int>("height") ?: 720,
                        call.argument<Int>("fps") ?: 30,
                        call.argument<Boolean>("front") ?: true,
                        call.argument<String>("lens"),
                        producer,
                        ::displayDegrees,
                        call.argument<Boolean>("fit") ?: false,
                        { status("camera", it) },
                        { info -> main.post { sink?.success(mapOf("event" to "preview", "info" to info)) } },
                    ) { emit(STREAM_CAMERA, it) }
                    producer?.setCallback(object : TextureRegistry.SurfaceProducer.Callback {
                        override fun onSurfaceAvailable() { cam.previewSurfaceChanged(true) }
                        override fun onSurfaceCleanup() { cam.previewSurfaceChanged(false) }
                    })
                    camera = cam.also { it.start() }
                    result.success(mapOf("texture" to (producer?.id() ?: -1L)))
                }
                "stopCamera" -> { stopCamera(); result.success(true) }
                "switchCamera" -> {
                    call.argument<String>("lens")?.let { camera?.switchLens(it) }
                    result.success(true)
                }
                "setPreview" -> {
                    val on = call.argument<Boolean>("on") ?: false
                    camera?.setPreview(on)
                    result.success(if (on) camera?.previewInfo() else null)
                }
                "setCameraFit" -> {
                    camera?.setFit(call.argument<Boolean>("fit") ?: false)
                    result.success(true)
                }
                "keyFrame" -> { camera?.requestKeyFrame(); result.success(true) }
                "startPlayback" -> {
                    player?.stop()
                    player = PcmPlayer(audio, call.argument<Int>("rate") ?: 48000, call.argument<Int>("channels") ?: 2).also { it.start() }
                    watchCalls()
                    result.success(true)
                }
                "play" -> { call.argument<ByteArray>("data")?.let { player?.write(it) }; result.success(null) }
                "stopPlayback" -> { player?.stop(); player = null; result.success(true) }
                else -> result.notImplemented()
            }
        } catch (e: Exception) {
            result.error("media", e.message ?: e.toString(), null)
        }
    }

    private fun withPermission(perm: String, result: MethodChannel.Result, then: () -> Unit) {
        if (activity.checkSelfPermission(perm) == PackageManager.PERMISSION_GRANTED) {
            then()
            return
        }
        pendingPermission = then
        pendingDenied = { result.error("permission", "$perm denied", null) }
        activity.requestPermissions(arrayOf(perm), PERM_REQUEST)
    }

    fun onPermissionResult(code: Int, grants: IntArray) {
        if (code != PERM_REQUEST) return
        val ok = grants.isNotEmpty() && grants.all { it == PackageManager.PERMISSION_GRANTED }
        if (ok) pendingPermission?.invoke() else pendingDenied?.invoke()
        pendingPermission = null
        pendingDenied = null
    }

    fun stopAll() {
        mic?.stop(); player?.stop()
        stopCamera()
        mic = null; player = null
        setBluetooth(null)
        try { audio.unregisterAudioDeviceCallback(deviceCallback) } catch (_: Exception) {}
        if (Build.VERSION.SDK_INT >= 31 && modeWatching) {
            audio.removeOnModeChangedListener(modeListener)
            modeWatching = false
        }
        main.removeCallbacks(callPoll)
    }
}

/** 20 ms mono PCM16 packets from the mic (voice processing: echo/noise suppression). */
class MicCapture(private val rate: Int, private val onData: (ByteArray) -> Unit) {
    /** The input to record from (null = Android's choice). */
    @Volatile var device: AudioDeviceInfo? = null
    @Volatile private var running = false
    private var thread: Thread? = null
    private var paused = false

    /** Let go of the mic (a call needs it). Says whether it was running. */
    @Synchronized
    fun pause(): Boolean {
        if (paused || !running) return false
        paused = true
        stop()
        return true
    }

    /** Take the mic again after [pause]. */
    @Synchronized
    fun resume(): Boolean {
        if (!paused) return false
        paused = false
        start()
        return true
    }

    /** Start, or move to [device] while running (a short gap; same stream to the PC). */
    @Synchronized
    fun restart() {
        if (paused) return // resume() starts it on the new input
        if (running) stop()
        start()
    }

    @SuppressLint("MissingPermission") // checked by MediaPlugin
    fun start() {
        val frame = rate / 50 * 2 // 20 ms of 16-bit mono
        val min = AudioRecord.getMinBufferSize(rate, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        val rec = AudioRecord(
            MediaRecorder.AudioSource.VOICE_COMMUNICATION, rate,
            AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, maxOf(min, frame * 4),
        )
        device?.let { rec.setPreferredDevice(it) }
        running = true
        thread = Thread({
            rec.startRecording()
            val buf = ByteArray(frame)
            while (running) {
                var n = 0
                while (n < frame && running) {
                    val r = rec.read(buf, n, frame - n)
                    if (r <= 0) break
                    n += r
                }
                if (n == frame) onData(buf.copyOf())
            }
            rec.stop()
            rec.release()
        }, "mira-mic").apply { priority = Thread.MAX_PRIORITY; start() }
    }

    fun stop() {
        running = false
        thread?.join(500)
    }
}

/** Plays the PC's audio (PCM16) with a small jitter buffer. */
class PcmPlayer(private val am: AudioManager, private val rate: Int, private val channels: Int) {
    private val queue = LinkedBlockingQueue<ByteArray>(50) // ~1 s max
    @Volatile private var running = false
    @Volatile private var held = false // a call or another app has the audio
    private var thread: Thread? = null
    private var focus: AudioFocusRequest? = null

    fun pause() { held = true; queue.clear() }
    fun resume() { held = false }

    /** Plays only while it has audio focus: another app or a call pauses it. */
    private fun takeFocus() {
        if (Build.VERSION.SDK_INT < 26) return
        val f = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
            .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build())
            .setOnAudioFocusChangeListener { change ->
                when (change) {
                    AudioManager.AUDIOFOCUS_GAIN -> resume()
                    AudioManager.AUDIOFOCUS_LOSS, AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> pause()
                }
            }
            .setWillPauseWhenDucked(false)
            .build()
        focus = f
        am.requestAudioFocus(f)
    }

    fun start() {
        val mask = if (channels == 1) AudioFormat.CHANNEL_OUT_MONO else AudioFormat.CHANNEL_OUT_STEREO
        val min = AudioTrack.getMinBufferSize(rate, mask, AudioFormat.ENCODING_PCM_16BIT)
        val track = AudioTrack.Builder()
            .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build())
            .setAudioFormat(AudioFormat.Builder().setSampleRate(rate).setChannelMask(mask).setEncoding(AudioFormat.ENCODING_PCM_16BIT).build())
            .setBufferSizeInBytes(maxOf(min, rate * channels * 2 / 10)) // ~100 ms
            .setTransferMode(AudioTrack.MODE_STREAM)
            .setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY)
            .build()
        running = true
        takeFocus()
        thread = Thread({
            track.play()
            while (running) {
                val b = queue.poll(200, TimeUnit.MILLISECONDS) ?: continue
                if (!held) track.write(b, 0, b.size)
            }
            track.stop()
            track.release()
        }, "mira-playback").apply { start() }
    }

    fun write(data: ByteArray) {
        if (held) return
        if (!queue.offer(data)) { queue.poll(); queue.offer(data) }
        // A stall ended and its audio came all at once: played in full, the
        // sound would stay that late for good. Back to TARGET_MS, the oldest
        // goes. Only past HIGH_MS: ordinary Wi-Fi jitter loses nothing.
        if (queuedMs() > HIGH_MS) while (queuedMs() > TARGET_MS) queue.poll() ?: break
    }

    /** What waits to be played (packets are 20 ms: a dozen at most). */
    private fun queuedMs(): Int = queue.sumOf { it.size } * 1000 / (rate * channels * 2)

    private companion object {
        const val TARGET_MS = 100
        const val HIGH_MS = 200
    }

    fun stop() {
        running = false
        thread?.join(500)
        if (Build.VERSION.SDK_INT >= 26) focus?.let { am.abandonAudioFocusRequest(it) }
    }
}

