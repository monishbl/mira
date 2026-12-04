package dev.mira.mira

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraAccessException
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.SensorManager
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CameraMetadata
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.util.Range
import android.util.Size
import android.view.OrientationEventListener
import android.view.Surface
import io.flutter.view.TextureRegistry
import java.util.concurrent.Executor
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.roundToInt

/**
 * One lens the user can pick. [cameraId] is what gets opened; [physicalId]
 * is a lens behind a logical multi-camera (streamed with
 * OutputConfiguration.setPhysicalCameraId), [zoom] the logical camera's zoom
 * ratio that lands on the same lens (the fallback when the phone won't
 * stream that physical lens directly).
 */
data class Lens(
    val id: String,
    val cameraId: String,
    val physicalId: String?,
    val facing: Int,
    val eqv: Float, // 35 mm-equivalent focal length (0 = unknown)
    val zoom: Float?,
    var label: String = "",
) {
    fun toMap(): Map<String, Any> = mapOf(
        "id" to id,
        "label" to label,
        "facing" to when (facing) {
            CameraCharacteristics.LENS_FACING_FRONT -> "front"
            CameraCharacteristics.LENS_FACING_BACK -> "back"
            else -> "external"
        },
    )
}

object Lenses {
    private fun usable(ch: CameraCharacteristics): Boolean =
        ch.get(CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES)
            ?.contains(CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES_BACKWARD_COMPATIBLE) == true

    private fun eqv(ch: CameraCharacteristics): Float {
        val f = ch.get(CameraCharacteristics.LENS_INFO_AVAILABLE_FOCAL_LENGTHS)?.minOrNull() ?: return 0f
        val s = ch.get(CameraCharacteristics.SENSOR_INFO_PHYSICAL_SIZE) ?: return 0f
        val diag = hypot(s.width, s.height)
        return if (diag > 0f) f * 43.27f / diag else 0f
    }

    private fun macro(ch: CameraCharacteristics): Boolean =
        (ch.get(CameraCharacteristics.LENS_INFO_MINIMUM_FOCUS_DISTANCE) ?: 0f) >= 20f // ≤ 5 cm

    private fun times(r: Float): String {
        val v = (r * 10).roundToInt() / 10f
        return if (v == v.toInt().toFloat()) "${v.toInt()}×" else "$v×"
    }

    /** Every lens worth offering: back lenses wide→tele, then front, then USB. */
    fun list(mgr: CameraManager): List<Lens> {
        data class Cand(val lens: Lens, val macro: Boolean)
        val ids = try { mgr.cameraIdList.toList() } catch (_: Exception) { emptyList() }
        val all = mutableListOf<Cand>()
        for (id in ids) {
            val ch = try { mgr.getCameraCharacteristics(id) } catch (_: Exception) { continue }
            if (!usable(ch)) continue
            val facing = ch.get(CameraCharacteristics.LENS_FACING) ?: CameraCharacteristics.LENS_FACING_EXTERNAL
            val e = eqv(ch)
            all += Cand(Lens(id, id, null, facing, e, null), macro(ch))
            val caps = ch.get(CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES) ?: IntArray(0)
            if (Build.VERSION.SDK_INT >= 28 &&
                caps.contains(CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES_LOGICAL_MULTI_CAMERA)
            ) {
                for (p in ch.physicalCameraIds) {
                    if (p in ids) continue // opened on its own already
                    val pch = try { mgr.getCameraCharacteristics(p) } catch (_: Exception) { continue }
                    if (!usable(pch)) continue
                    val pe = eqv(pch)
                    val zoom = if (e > 0f && pe > 0f) pe / e else null
                    all += Cand(Lens("$id:$p", id, p, pch.get(CameraCharacteristics.LENS_FACING) ?: facing, pe, zoom), macro(pch))
                }
            }
        }
        // The same glass listed twice (a logical camera and its main lens):
        // keep the first, which prefers a camera that opens on its own.
        val kept = mutableListOf<Cand>()
        for (c in all) {
            val dup = kept.any {
                it.lens.facing == c.lens.facing && it.lens.eqv > 0f && c.lens.eqv > 0f &&
                    abs(it.lens.eqv - c.lens.eqv) / it.lens.eqv < 0.12f
            }
            if (!dup) kept += c
        }
        // 1× is the first back camera the phone lists (its default).
        val main = kept.firstOrNull { it.lens.facing == CameraCharacteristics.LENS_FACING_BACK }?.lens?.eqv ?: 0f
        val fronts = kept.count { it.lens.facing == CameraCharacteristics.LENS_FACING_FRONT }
        for (c in kept) {
            val l = c.lens
            val r = if (main > 0f && l.eqv > 0f) l.eqv / main else 1f
            l.label = when (l.facing) {
                CameraCharacteristics.LENS_FACING_FRONT -> if (fronts > 1 && r < 0.9f) "Front wide" else "Front"
                CameraCharacteristics.LENS_FACING_BACK -> when {
                    r < 0.8f -> "Ultra-wide ${times(r)}"
                    r <= 1.3f -> "Main 1×"
                    c.macro -> "Macro"
                    else -> "Telephoto ${times(r)}"
                }
                else -> "USB camera"
            }
        }
        val order = { l: Lens ->
            when (l.facing) {
                CameraCharacteristics.LENS_FACING_BACK -> 0
                CameraCharacteristics.LENS_FACING_FRONT -> 1
                else -> 2
            }
        }
        val out = kept.map { it.lens }.sortedWith(compareBy<Lens>({ order(it) }, { it.eqv }))
        // Two lenses with one name: number them.
        val seen = mutableMapOf<String, Int>()
        for (l in out) {
            val n = (seen[l.label] ?: 0) + 1
            seen[l.label] = n
            if (n > 1) l.label = "${l.label} ($n)"
        }
        return out
    }
}

/**
 * Camera2 → GL pass (upright, fixed-size landscape) → hardware H.264
 * (Annex-B), plus an optional live preview drawn by the same GL pass.
 *
 * The picture follows how the phone is physically held (the app itself may
 * be locked to landscape): portrait is centre-cropped to 16:9, or shown
 * whole with black bars when [fit] is on. The PC never sees a size change
 * and the encoder never restarts, not for a turn and not for a lens switch.
 */
class CameraCapture(
    ctx: Context,
    private val width: Int,
    private val height: Int,
    private val fps: Int,
    private val front: Boolean,
    lensId: String?,
    private val preview: TextureRegistry.SurfaceProducer?,
    private val rotation: () -> Int, // the display's rotation in degrees
    private var fit: Boolean,
    private val onStatus: (String) -> Unit,
    private val onPreview: (Map<String, Any>) -> Unit,
    private val onData: (ByteArray) -> Unit,
) {
    companion object {
        // The phone's preview: the PC's picture, small.
        private const val PREVIEW_W = 640
        private const val PREVIEW_H = 360
    }

    @Volatile private var stopped = false
    @Volatile private var lost = false
    private val mgr = ctx.getSystemService(Context.CAMERA_SERVICE) as CameraManager
    private val lenses = Lenses.list(mgr)
    private var lens: Lens = pick(lensId)
    private var cameraId: String? = null

    /** Streams the physical lens directly; false = zoom the logical camera to it. */
    private var physicalOk = true

    /** The GL pass (null only if this phone's GL failed: then raw frames go straight to the encoder). */
    @Volatile private var gl: CameraGl? = null

    // Preview (main thread): drawn by the GL pass only while shown.
    private var previewing = false

    private fun pick(id: String?): Lens =
        lenses.firstOrNull { it.id == id }
            ?: lenses.firstOrNull {
                it.facing == if (front) CameraCharacteristics.LENS_FACING_FRONT else CameraCharacteristics.LENS_FACING_BACK
            }
            ?: lenses.firstOrNull()
            ?: Lens(mgr.cameraIdList.first(), mgr.cameraIdList.first(), null, CameraCharacteristics.LENS_FACING_BACK, 0f, null)

    // Another app (a video call) took the camera: reopen once it's free.
    private val availability = object : CameraManager.AvailabilityCallback() {
        override fun onCameraAvailable(id: String) {
            if (id == cameraId && lost && !stopped) handler.postDelayed({ retry() }, 300)
        }
    }

    // How the phone is physically held (works with the app locked to landscape).
    private val orientation = object : OrientationEventListener(ctx, SensorManager.SENSOR_DELAY_NORMAL) {
        override fun onOrientationChanged(deg: Int) {
            val g = gl ?: return
            val next = CameraFrame.snap(deg, g.device)
            if (next != g.device) g.device = next
        }
    }

    /** Lost the camera: let it go cleanly and wait for it. */
    private fun lose(cam: CameraDevice) {
        if (device != null && cam != device) { try { cam.close() } catch (_: Exception) {}; return } // an old lens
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
    private val executor = Executor { handler.post(it) }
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
        val enc = c.createInputSurface()
        surface = enc
        c.start()
        codec = c
        gl = try {
            CameraGl(enc, width, height).also {
                it.fit = fit
                it.device = CameraFrame.deviceFromDisplay(rotation())
            }
        } catch (_: Throwable) {
            null // the old way: raw sensor frames straight to the encoder, no preview
        }
        if (gl != null && orientation.canDetectOrientation()) orientation.enable()
        try { preview?.setSize(PREVIEW_W, PREVIEW_H) } catch (_: Exception) {}
        mgr.registerAvailabilityCallback(availability, handler)
        handler.post {
            try {
                openCamera()
            } catch (e: Exception) {
                onStatus("Couldn't open the camera: ${e.message ?: e}")
            }
        }
    }

    /** What the preview needs (sent to Dart). The GL pass already draws it upright. */
    fun previewInfo(): Map<String, Any>? {
        val p = preview ?: return null
        if (gl == null) return null
        return mapOf(
            "texture" to p.id(),
            "width" to PREVIEW_W,
            "height" to PREVIEW_H,
            "turns" to 0,
            "mirror" to false,
            "lens" to lens.id,
        )
    }

    /** Portrait: the whole picture with black bars (true) or cropped to fill (false). Live. */
    fun setFit(on: Boolean) {
        fit = on
        gl?.fit = on
    }

    private fun chars(): CameraCharacteristics? = try {
        mgr.getCameraCharacteristics(if (physicalOk) lens.physicalId ?: lens.cameraId else lens.cameraId)
    } catch (_: Exception) {
        null
    }

    /**
     * The camera's stream into the GL pass: 16:9 like the output, with some
     * headroom (1080p for 720p) so the portrait crop isn't blown up as much.
     * No 16:9 at all: the closest aspect (the GL pass centre-crops it).
     */
    private fun chooseSourceSize(): Size {
        val map = chars()?.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
        val sizes = map?.getOutputSizes(SurfaceTexture::class.java)?.toList().orEmpty()
        if (sizes.isEmpty()) return Size(width, height)
        val aspect = width.toFloat() / height
        val want = minOf(width * 3 / 2, maxOf(width, 1920))
        val wide = sizes.filter { abs(it.width.toFloat() / it.height - aspect) < 0.02f }
        if (wide.isNotEmpty()) {
            return wide.filter { it.width >= want }.minByOrNull { it.width }
                ?: wide.maxBy { it.width }
        }
        val best = sizes.minOf { abs(it.width.toFloat() / it.height - aspect) }
        val near = sizes.filter { abs(it.width.toFloat() / it.height - aspect) - best < 0.01f }
        return near.filter { it.width >= width }.minByOrNull { it.width } ?: near.maxBy { it.width }
    }

    /** Picks another lens while streaming: same encoder and GL pass, so the PC's stream never stops. */
    fun switchLens(id: String) {
        handler.post {
            if (stopped) return@post
            val next = pick(id)
            if (next.id == lens.id && device != null) return@post
            lens = next
            physicalOk = true
            reopen()
        }
    }

    /** Draw (or stop drawing) the preview. Main thread. */
    fun setPreview(on: Boolean) {
        if (stopped) return
        previewing = on
        val g = gl ?: return
        if (on && !g.hasPreview) attachPreview(g)
        g.previewing = on
    }

    /** Flutter dropped or recreated the preview's surface. Main thread. */
    fun previewSurfaceChanged(available: Boolean) {
        val g = gl ?: return
        if (stopped) return
        if (!available) {
            g.setPreviewSurface(null, 0, 0) // waits: Flutter frees the surface right after this
        } else if (previewing) {
            attachPreview(g)
        }
    }

    private fun attachPreview(g: CameraGl) {
        val p = preview ?: return
        val s = try { p.surface } catch (_: Exception) { null } ?: return
        g.setPreviewSurface(s, PREVIEW_W, PREVIEW_H)
    }

    private fun reopen() {
        try { session?.close() } catch (_: Exception) {}
        session = null
        val old = device
        device = null
        try { old?.close() } catch (_: Exception) {}
        try {
            openCamera()
        } catch (e: Exception) {
            onStatus("Couldn't open that camera")
        }
    }

    @SuppressLint("MissingPermission") // checked by MediaPlugin
    private fun openCamera() {
        val want = lens
        cameraId = want.cameraId
        mgr.openCamera(want.cameraId, object : CameraDevice.StateCallback() {
            override fun onOpened(cam: CameraDevice) {
                if (stopped || want != lens) { cam.close(); return }
                device = cam
                if (lost) {
                    lost = false
                    onStatus("Camera back on")
                }
                configure()
            }
            override fun onDisconnected(cam: CameraDevice) { lose(cam) }
            override fun onError(cam: CameraDevice, error: Int) { lose(cam) }
        }, handler)
    }

    /** (Re)build the capture session: one stream, into the GL pass (or the encoder). */
    private fun configure() {
        try {
            configureNow()
        } catch (e: Exception) {
            onStatus("Couldn't start that camera")
        }
    }

    /** Where the camera writes: the GL pass's SurfaceTexture, or the encoder itself. */
    private fun target(): Surface? = gl?.input ?: surface

    private fun configureNow() {
        val cam = device ?: return
        val target = target() ?: return
        try { session?.close() } catch (_: Exception) {}
        session = null
        gl?.let { g ->
            val size = chooseSourceSize()
            val sensor = chars()?.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 90
            g.setSource(size.width, size.height, sensor, lens.facing == CameraCharacteristics.LENS_FACING_FRONT)
        }
        val cb = object : CameraCaptureSession.StateCallback() {
            override fun onConfigured(s: CameraCaptureSession) {
                if (cam != device || stopped) { s.close(); return }
                session = s
                repeat()
                requestKeyFrame() // the PC's picture recovers at once
                previewInfo()?.let(onPreview)
            }
            override fun onConfigureFailed(s: CameraCaptureSession) {
                if (cam != device || stopped) return
                if (lens.physicalId != null && physicalOk) {
                    physicalOk = false // zoom the logical camera instead
                    configure()
                } else {
                    onStatus("Couldn't start that camera")
                }
            }
        }
        val phys = lens.physicalId
        if (Build.VERSION.SDK_INT >= 28) {
            val out = OutputConfiguration(target).apply { if (phys != null && physicalOk) setPhysicalCameraId(phys) }
            val config = SessionConfiguration(SessionConfiguration.SESSION_REGULAR, listOf(out), executor, cb)
            if (phys != null && physicalOk && Build.VERSION.SDK_INT >= 29) {
                val ok = try { cam.isSessionConfigurationSupported(config) } catch (_: Exception) { true }
                if (!ok) {
                    physicalOk = false
                    return configure()
                }
            }
            try {
                cam.createCaptureSession(config)
            } catch (e: Exception) {
                if (phys != null && physicalOk) { physicalOk = false; configure() } else onStatus("Couldn't start that camera")
            }
        } else {
            @Suppress("DEPRECATION")
            cam.createCaptureSession(listOf(target), cb, handler)
        }
    }

    /** The repeating request: every frame into the GL pass (or the encoder). */
    private fun repeat() {
        val cam = device ?: return
        val s = session ?: return
        val target = target() ?: return
        try {
            val req = cam.createCaptureRequest(CameraDevice.TEMPLATE_RECORD).apply {
                addTarget(target)
                set(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, Range(fps, fps))
                val z = lens.zoom
                if (lens.physicalId != null && !physicalOk && z != null && Build.VERSION.SDK_INT >= 30) {
                    val range = mgr.getCameraCharacteristics(lens.cameraId).get(CameraCharacteristics.CONTROL_ZOOM_RATIO_RANGE)
                    set(CaptureRequest.CONTROL_ZOOM_RATIO, if (range != null) range.clamp(z) else z)
                }
                // We turn the frames ourselves: no compat-mode rotate-and-crop by the camera.
                if (gl != null && Build.VERSION.SDK_INT >= 31) {
                    val modes = mgr.getCameraCharacteristics(lens.cameraId).get(CameraCharacteristics.SCALER_AVAILABLE_ROTATE_AND_CROP_MODES)
                    if (modes?.contains(CameraMetadata.SCALER_ROTATE_AND_CROP_NONE) == true) {
                        set(CaptureRequest.SCALER_ROTATE_AND_CROP, CameraMetadata.SCALER_ROTATE_AND_CROP_NONE)
                    }
                }
            }
            s.setRepeatingRequest(req.build(), null, handler)
        } catch (_: Exception) {
        }
    }

    /** After a USB/Wi-Fi switch, so the PC can resync immediately. */
    fun requestKeyFrame() {
        if (stopped) return
        try {
            codec?.setParameters(Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0) })
        } catch (_: Exception) {
        }
    }

    /** Stops; [after] runs on the main thread once the camera let go of every surface. */
    fun stop(after: (() -> Unit)? = null) {
        stopped = true
        mgr.unregisterAvailabilityCallback(availability)
        try { orientation.disable() } catch (_: Exception) {}
        // On the camera thread, after anything already queued (a lens switch).
        handler.post {
            try { session?.close() } catch (_: Exception) {}
            try { device?.close() } catch (_: Exception) {}
            session = null
            device = null
            // GL first: its EGL surface sits on the encoder's input surface.
            try { gl?.release() } catch (_: Exception) {}
            gl = null
            try { codec?.stop() } catch (_: Exception) {}
            try { codec?.release() } catch (_: Exception) {}
            codec = null
            surface?.release()
            surface = null
            thread.quitSafely()
            after?.let { android.os.Handler(android.os.Looper.getMainLooper()).post(it) }
        }
    }
}
