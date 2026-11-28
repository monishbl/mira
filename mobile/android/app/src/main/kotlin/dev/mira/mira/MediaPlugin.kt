package dev.mira.mira

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.CameraAccessException
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.media.MediaRecorder
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.util.Range
import android.view.Surface
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.EventChannel
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/**
 * Phone media for Mira: mic capture (PCM), camera capture (hardware H.264,
 * Annex-B with SPS/PPS before every key frame) and PCM playback of the PC's
 * audio. Captured data goes to Dart on the "mira/media/out" event channel as
 * {stream, data}; Dart forwards it into the Rust link as datagrams.
 */
class MediaPlugin(private val activity: Activity, messenger: BinaryMessenger) {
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
    }

    private fun emit(stream: Int, data: ByteArray) {
        main.post { sink?.success(mapOf("stream" to stream, "data" to data)) }
    }

    private fun handle(call: MethodCall, result: MethodChannel.Result) {
        try {
            when (call.method) {
                "startMic" -> withPermission(Manifest.permission.RECORD_AUDIO, result) {
                    mic?.stop()
                    mic = MicCapture(call.argument<Int>("rate") ?: 48000) { emit(STREAM_MIC, it) }.also { it.start() }
                    watchCalls()
                    if (inCall) mic?.pause()
                    result.success(true)
                }
                "stopMic" -> { mic?.stop(); mic = null; result.success(true) }
                "startCamera" -> withPermission(Manifest.permission.CAMERA, result) {
                    camera?.stop()
                    camera = CameraCapture(
                        activity,
                        call.argument<Int>("width") ?: 1280,
                        call.argument<Int>("height") ?: 720,
                        call.argument<Int>("fps") ?: 30,
                        call.argument<Boolean>("front") ?: true,
                        { status("camera", it) },
                    ) { emit(STREAM_CAMERA, it) }.also { it.start() }
                    result.success(true)
                }
                "stopCamera" -> { camera?.stop(); camera = null; result.success(true) }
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
        mic?.stop(); camera?.stop(); player?.stop()
        mic = null; camera = null; player = null
        if (Build.VERSION.SDK_INT >= 31 && modeWatching) {
            audio.removeOnModeChangedListener(modeListener)
            modeWatching = false
        }
        main.removeCallbacks(callPoll)
    }
}

/** 20 ms mono PCM16 packets from the mic (voice processing: echo/noise suppression). */
class MicCapture(private val rate: Int, private val onData: (ByteArray) -> Unit) {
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

    @SuppressLint("MissingPermission") // checked by MediaPlugin
    fun start() {
        val frame = rate / 50 * 2 // 20 ms of 16-bit mono
        val min = AudioRecord.getMinBufferSize(rate, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        val rec = AudioRecord(
            MediaRecorder.AudioSource.VOICE_COMMUNICATION, rate,
            AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, maxOf(min, frame * 4),
        )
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
        // Drop the oldest packet if we're behind: latency beats completeness.
        if (!queue.offer(data)) { queue.poll(); queue.offer(data) }
    }

    fun stop() {
        running = false
        thread?.join(500)
        if (Build.VERSION.SDK_INT >= 26) focus?.let { am.abandonAudioFocusRequest(it) }
    }
}

/** Camera2 → hardware H.264 (Annex-B). */
class CameraCapture(
    private val ctx: Context,
    private val width: Int,
    private val height: Int,
    private val fps: Int,
    private val front: Boolean,
    private val onStatus: (String) -> Unit,
    private val onData: (ByteArray) -> Unit,
) {
    @Volatile private var stopped = false
    @Volatile private var lost = false
    private var cameraId: String? = null
    private val mgr = ctx.getSystemService(Context.CAMERA_SERVICE) as CameraManager

    // Another app (a video call) took the camera: reopen once it's free.
    private val availability = object : CameraManager.AvailabilityCallback() {
        override fun onCameraAvailable(id: String) {
            if (id == cameraId && lost && !stopped) handler.postDelayed({ retry() }, 300)
        }
    }

    /** Lost the camera: let it go cleanly and wait for it. */
    private fun lose(cam: CameraDevice) {
        try { session?.close() } catch (_: Exception) {}
        session = null
        try { cam.close() } catch (_: Exception) {}
        device = null
        if (!lost && !stopped) {
            lost = true
            onStatus("Camera paused: another app is using it · resumes after")
        }
    }

    /** Try to get the camera back (when it's free, or Mira is in front again). */
    fun retry() {
        handler.post {
            if (!lost || stopped || device != null) return@post
            try {
                openCamera()
            } catch (_: CameraAccessException) {
            } catch (_: SecurityException) {
            }
        }
    }

    private val thread = HandlerThread("mira-camera").apply { start() }
    private val handler = Handler(thread.looper)
    private var codec: MediaCodec? = null
    private var surface: Surface? = null
    private var device: CameraDevice? = null
    private var session: CameraCaptureSession? = null
    private var csd: ByteArray? = null // SPS+PPS

    fun start() {
        val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
            setInteger(MediaFormat.KEY_BIT_RATE, width * height * 4) // ~3.7 Mbps at 720p
            setInteger(MediaFormat.KEY_FRAME_RATE, fps)
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 2)
            setInteger(MediaFormat.KEY_BITRATE_MODE, MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_CBR)
        }
        val c = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
        c.setCallback(object : MediaCodec.Callback() {
            override fun onInputBufferAvailable(codec: MediaCodec, index: Int) {}
            override fun onOutputBufferAvailable(codec: MediaCodec, index: Int, info: MediaCodec.BufferInfo) {
                val buf = codec.getOutputBuffer(index)
                if (buf != null && info.size > 0) {
                    val data = ByteArray(info.size)
                    buf.position(info.offset)
                    buf.get(data)
                    when {
                        info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0 -> csd = data
                        info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0 -> onData((csd ?: ByteArray(0)) + data)
                        else -> onData(data)
                    }
                }
                codec.releaseOutputBuffer(index, false)
            }
            override fun onError(codec: MediaCodec, e: MediaCodec.CodecException) {}
            override fun onOutputFormatChanged(codec: MediaCodec, format: MediaFormat) {}
        }, handler)
        c.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
        surface = c.createInputSurface()
        c.start()
        codec = c
        mgr.registerAvailabilityCallback(availability, handler)
        openCamera()
    }

    @SuppressLint("MissingPermission") // checked by MediaPlugin
    private fun openCamera() {
        val want = if (front) CameraCharacteristics.LENS_FACING_FRONT else CameraCharacteristics.LENS_FACING_BACK
        val id = cameraId ?: (mgr.cameraIdList.firstOrNull { mgr.getCameraCharacteristics(it).get(CameraCharacteristics.LENS_FACING) == want }
            ?: mgr.cameraIdList.first())
        cameraId = id
        mgr.openCamera(id, object : CameraDevice.StateCallback() {
            override fun onOpened(cam: CameraDevice) {
                if (stopped) { cam.close(); return }
                device = cam
                if (lost) {
                    lost = false
                    onStatus("Camera back on")
                }
                val target = surface ?: return
                @Suppress("DEPRECATION")
                cam.createCaptureSession(listOf(target), object : CameraCaptureSession.StateCallback() {
                    override fun onConfigured(s: CameraCaptureSession) {
                        session = s
                        val req = cam.createCaptureRequest(CameraDevice.TEMPLATE_RECORD).apply {
                            addTarget(target)
                            set(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, Range(fps, fps))
                        }
                        s.setRepeatingRequest(req.build(), null, handler)
                        requestKeyFrame() // the PC's picture recovers at once
                    }
                    override fun onConfigureFailed(s: CameraCaptureSession) {}
                }, handler)
            }
            override fun onDisconnected(cam: CameraDevice) { lose(cam) }
            override fun onError(cam: CameraDevice, error: Int) { lose(cam) }
        }, handler)
    }

    /** After a USB/Wi-Fi switch, so the PC can resync immediately. */
    fun requestKeyFrame() {
        if (stopped) return
        codec?.setParameters(Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0) })
    }

    fun stop() {
        stopped = true
        mgr.unregisterAvailabilityCallback(availability)
        try { session?.close() } catch (_: Exception) {}
        try { device?.close() } catch (_: Exception) {}
        try { codec?.stop(); codec?.release() } catch (_: Exception) {}
        surface?.release()
        thread.quitSafely()
    }
}
