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
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.media.MediaRecorder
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
                    ) { emit(STREAM_CAMERA, it) }.also { it.start() }
                    result.success(true)
                }
                "stopCamera" -> { camera?.stop(); camera = null; result.success(true) }
                "keyFrame" -> { camera?.requestKeyFrame(); result.success(true) }
                "startPlayback" -> {
                    player?.stop()
                    player = PcmPlayer(call.argument<Int>("rate") ?: 48000, call.argument<Int>("channels") ?: 2).also { it.start() }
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
    }
}

/** 20 ms mono PCM16 packets from the mic (voice processing: echo/noise suppression). */
class MicCapture(private val rate: Int, private val onData: (ByteArray) -> Unit) {
    @Volatile private var running = false
    private var thread: Thread? = null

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
class PcmPlayer(private val rate: Int, private val channels: Int) {
    private val queue = LinkedBlockingQueue<ByteArray>(50) // ~1 s max
    @Volatile private var running = false
    private var thread: Thread? = null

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
        thread = Thread({
            track.play()
            while (running) {
                val b = queue.poll(200, TimeUnit.MILLISECONDS) ?: continue
                track.write(b, 0, b.size)
            }
            track.stop()
            track.release()
        }, "mira-playback").apply { start() }
    }

    fun write(data: ByteArray) {
        // Drop the oldest packet if we're behind: latency beats completeness.
        if (!queue.offer(data)) { queue.poll(); queue.offer(data) }
    }

    fun stop() {
        running = false
        thread?.join(500)
    }
}

/** Camera2 → hardware H.264 (Annex-B). */
class CameraCapture(
    private val ctx: Context,
    private val width: Int,
    private val height: Int,
    private val fps: Int,
    private val front: Boolean,
    private val onData: (ByteArray) -> Unit,
) {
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
        openCamera()
    }

    @SuppressLint("MissingPermission") // checked by MediaPlugin
    private fun openCamera() {
        val mgr = ctx.getSystemService(Context.CAMERA_SERVICE) as CameraManager
        val want = if (front) CameraCharacteristics.LENS_FACING_FRONT else CameraCharacteristics.LENS_FACING_BACK
        val id = mgr.cameraIdList.firstOrNull { mgr.getCameraCharacteristics(it).get(CameraCharacteristics.LENS_FACING) == want }
            ?: mgr.cameraIdList.first()
        mgr.openCamera(id, object : CameraDevice.StateCallback() {
            override fun onOpened(cam: CameraDevice) {
                device = cam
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
                    }
                    override fun onConfigureFailed(s: CameraCaptureSession) {}
                }, handler)
            }
            override fun onDisconnected(cam: CameraDevice) { cam.close() }
            override fun onError(cam: CameraDevice, error: Int) { cam.close() }
        }, handler)
    }

    /** After a USB/Wi-Fi switch, so the PC can resync immediately. */
    fun requestKeyFrame() {
        codec?.setParameters(Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0) })
    }

    fun stop() {
        try { session?.close() } catch (_: Exception) {}
        try { device?.close() } catch (_: Exception) {}
        try { codec?.stop(); codec?.release() } catch (_: Exception) {}
        surface?.release()
        thread.quitSafely()
    }
}
