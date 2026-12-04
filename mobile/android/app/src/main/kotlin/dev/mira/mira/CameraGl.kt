package dev.mira.mira

import android.graphics.SurfaceTexture
import android.opengl.EGL14
import android.opengl.EGLConfig
import android.opengl.EGLContext
import android.opengl.EGLDisplay
import android.opengl.EGLExt
import android.opengl.EGLSurface
import android.opengl.GLES11Ext
import android.opengl.GLES20
import android.os.Handler
import android.os.HandlerThread
import android.view.Surface
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.FloatBuffer
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * The camera → encoder GL pass, on its own thread. The camera writes into
 * [input] (a SurfaceTexture); every frame is drawn as a turned, cropped (or
 * fitted) quad into an EGL window surface on the encoder's input surface,
 * so the PC always gets an upright, fixed-size landscape picture. While the
 * phone shows its preview, the same frame is also drawn (small, and
 * mirrored for the front camera) into the Flutter preview surface.
 *
 * The encoder and its EGL surface live as long as this object; a lens
 * switch only swaps the camera session that feeds [input].
 */
class CameraGl(encoder: Surface, private val outW: Int, private val outH: Int) {
    private val thread = HandlerThread("mira-gl").apply { start() }
    private val handler = Handler(thread.looper)

    private var display: EGLDisplay = EGL14.EGL_NO_DISPLAY
    private var context: EGLContext = EGL14.EGL_NO_CONTEXT
    private var config: EGLConfig? = null
    private var encSurface: EGLSurface = EGL14.EGL_NO_SURFACE
    @Volatile private var prevSurface: EGLSurface = EGL14.EGL_NO_SURFACE
    private var prevW = 0
    private var prevH = 0
    private var program = 0
    private var texId = 0
    private var aPos = 0
    private var aTex = 0
    private var st: SurfaceTexture? = null
    private val verts: FloatBuffer = ByteBuffer.allocateDirect(16 * 4).order(ByteOrder.nativeOrder()).asFloatBuffer()
    private val mtx = FloatArray(16)
    private var released = false
    private var lastPts = 0L
    private var ptsShift = 0L

    /** What the camera writes into (valid until [release]). */
    lateinit var input: Surface
        private set

    // What to draw; written from other threads, read every frame.
    @Volatile private var bufW = outW
    @Volatile private var bufH = outH
    @Volatile private var sensor = 90
    @Volatile private var front = false
    @Volatile var device = 0 // the phone's physical orientation (snapped)
    @Volatile var fit = false // portrait: show the whole picture, black bars
    @Volatile var previewing = false

    init {
        var err: Throwable? = null
        sync {
            try {
                setUp(encoder)
            } catch (e: Throwable) {
                err = e
            }
        }
        err?.let { release(); throw it }
    }

    /** The camera stream behind [input]: its buffer size, sensor orientation and facing. */
    fun setSource(w: Int, h: Int, sensorDeg: Int, isFront: Boolean) {
        st?.setDefaultBufferSize(w, h)
        bufW = w
        bufH = h
        sensor = sensorDeg
        front = isFront
    }

    /** Draw the preview into [surface] too (null: stop; Flutter is taking it back). Waits. */
    fun setPreviewSurface(surface: Surface?, w: Int, h: Int) {
        sync {
            if (released) return@sync
            dropPreview()
            if (surface != null && surface.isValid) {
                prevSurface = try {
                    EGL14.eglCreateWindowSurface(display, config, surface, intArrayOf(EGL14.EGL_NONE), 0)
                } catch (_: Exception) {
                    EGL14.EGL_NO_SURFACE
                } ?: EGL14.EGL_NO_SURFACE
                prevW = w
                prevH = h
            }
        }
    }

    /** Has a live preview surface (false again if Flutter took it away mid-draw). */
    val hasPreview: Boolean get() = prevSurface != EGL14.EGL_NO_SURFACE

    /** Tear everything down (waits for the GL thread). */
    fun release() {
        sync {
            if (released) return@sync
            released = true
            st?.setOnFrameAvailableListener(null)
            dropPreview()
            // The camera's side first, while the context that owns the texture still exists.
            if (::input.isInitialized) input.release()
            st?.release()
            st = null
            if (display != EGL14.EGL_NO_DISPLAY) {
                EGL14.eglMakeCurrent(display, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT)
                if (encSurface != EGL14.EGL_NO_SURFACE) EGL14.eglDestroySurface(display, encSurface)
                encSurface = EGL14.EGL_NO_SURFACE
                // Deleting the context frees the program and texture with it.
                if (context != EGL14.EGL_NO_CONTEXT) EGL14.eglDestroyContext(display, context)
                context = EGL14.EGL_NO_CONTEXT
                EGL14.eglReleaseThread()
                // No eglTerminate: the default display is shared with Flutter.
                display = EGL14.EGL_NO_DISPLAY
            }
        }
        thread.quitSafely()
    }

    // ---- GL thread ------------------------------------------------------------------

    private fun sync(block: () -> Unit) {
        if (Thread.currentThread() == thread) { block(); return }
        val done = CountDownLatch(1)
        if (!handler.post { try { block() } finally { done.countDown() } }) return
        done.await(2, TimeUnit.SECONDS)
    }

    private fun setUp(encoder: Surface) {
        display = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY)
        check(display != EGL14.EGL_NO_DISPLAY) { "no EGL display" }
        val ver = IntArray(2)
        check(EGL14.eglInitialize(display, ver, 0, ver, 1)) { "EGL init failed" }
        val attribs = intArrayOf(
            EGL14.EGL_RED_SIZE, 8, EGL14.EGL_GREEN_SIZE, 8, EGL14.EGL_BLUE_SIZE, 8, EGL14.EGL_ALPHA_SIZE, 8,
            EGL14.EGL_RENDERABLE_TYPE, EGL14.EGL_OPENGL_ES2_BIT,
            EGL_RECORDABLE_ANDROID, 1,
            EGL14.EGL_NONE,
        )
        val configs = arrayOfNulls<EGLConfig>(1)
        val n = IntArray(1)
        check(EGL14.eglChooseConfig(display, attribs, 0, configs, 0, 1, n, 0) && n[0] > 0) { "no recordable EGL config" }
        config = configs[0]
        context = EGL14.eglCreateContext(
            display, config, EGL14.EGL_NO_CONTEXT,
            intArrayOf(EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, EGL14.EGL_NONE), 0,
        )
        check(context != EGL14.EGL_NO_CONTEXT) { "no EGL context" }
        encSurface = EGL14.eglCreateWindowSurface(display, config, encoder, intArrayOf(EGL14.EGL_NONE), 0)
        check(encSurface != EGL14.EGL_NO_SURFACE) { "no EGL surface for the encoder" }
        check(EGL14.eglMakeCurrent(display, encSurface, encSurface, context)) { "eglMakeCurrent failed" }

        program = link(VERTEX, FRAGMENT)
        aPos = GLES20.glGetAttribLocation(program, "aPos")
        aTex = GLES20.glGetAttribLocation(program, "aTex")
        val ids = IntArray(1)
        GLES20.glGenTextures(1, ids, 0)
        texId = ids[0]
        GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, texId)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_MIN_FILTER, GLES20.GL_LINEAR)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_MAG_FILTER, GLES20.GL_LINEAR)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_WRAP_S, GLES20.GL_CLAMP_TO_EDGE)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_WRAP_T, GLES20.GL_CLAMP_TO_EDGE)

        val t = SurfaceTexture(texId)
        t.setDefaultBufferSize(bufW, bufH)
        t.setOnFrameAvailableListener({ onFrame() }, handler)
        st = t
        input = Surface(t)
    }

    private fun onFrame() {
        val t = st ?: return
        if (released) return
        try {
            EGL14.eglMakeCurrent(display, encSurface, encSurface, context)
            t.updateTexImage() // always: frees the camera's buffer
            t.getTransformMatrix(mtx)
            // Camera timestamps, kept rising across lens switches (two lenses
            // can count from different clocks).
            var ts = t.timestamp + ptsShift
            if (lastPts != 0L && (ts <= lastPts || ts - lastPts > 1_000_000_000L)) {
                ptsShift += lastPts + 33_000_000L - ts
                ts = lastPts + 33_000_000L
            }
            lastPts = ts
            val rot = CameraFrame.rotation(sensor, device, front)
            draw(CameraFrame.quad(bufW, bufH, outW, outH, rot, fit, mirror = false), outW, outH)
            EGLExt.eglPresentationTimeANDROID(display, encSurface, ts)
            EGL14.eglSwapBuffers(display, encSurface)
            if (previewing && prevSurface != EGL14.EGL_NO_SURFACE) {
                if (EGL14.eglMakeCurrent(display, prevSurface, prevSurface, context)) {
                    // Exactly the PC's picture, mirrored for the front camera (a mirror is what people expect).
                    draw(CameraFrame.quad(bufW, bufH, prevW, prevH, rot, fit, mirror = front), prevW, prevH)
                    if (!EGL14.eglSwapBuffers(display, prevSurface)) dropPreview() // Flutter let it go
                }
            }
        } catch (_: Exception) {
            // A frame lost while a surface goes away; the next one recovers.
        }
    }

    /**
     * One quad. The SurfaceTexture's transform matrix is used for its crop
     * (the valid part of the buffer); its rotation/flip is not, because what
     * Android folds in there (sensor turn, front mirror, rotate-and-crop)
     * varies by version: the turn comes from [CameraFrame] instead, from the
     * raw buffer (texture t = 0 is the buffer's top row).
     */
    private fun draw(q: CameraFrame.Quad, w: Int, h: Int) {
        // The matrix's footprint of the unit square = the cropped region of the texture.
        var s0 = Float.MAX_VALUE; var s1 = -Float.MAX_VALUE; var t0 = Float.MAX_VALUE; var t1 = -Float.MAX_VALUE
        for (c in 0 until 4) {
            val u = (c and 1).toFloat()
            val v = (c shr 1).toFloat()
            val s = mtx[0] * u + mtx[4] * v + mtx[12]
            val t = mtx[1] * u + mtx[5] * v + mtx[13]
            if (s < s0) s0 = s; if (s > s1) s1 = s
            if (t < t0) t0 = t; if (t > t1) t1 = t
        }
        if (s1 <= s0 || t1 <= t0) { s0 = 0f; s1 = 1f; t0 = 0f; t1 = 1f }
        // Triangle strip BL, BR, TL, TR; output y is down, GL's NDC y is up.
        verts.clear()
        for (c in intArrayOf(2, 3, 0, 1)) {
            verts.put(q.pos[c * 2] * 2f - 1f)
            verts.put(1f - q.pos[c * 2 + 1] * 2f)
            verts.put(s0 + q.tex[c * 2] * (s1 - s0))
            verts.put(t0 + q.tex[c * 2 + 1] * (t1 - t0))
        }
        GLES20.glViewport(0, 0, w, h)
        GLES20.glClearColor(0f, 0f, 0f, 1f)
        GLES20.glClear(GLES20.GL_COLOR_BUFFER_BIT)
        GLES20.glUseProgram(program)
        GLES20.glActiveTexture(GLES20.GL_TEXTURE0)
        GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, texId)
        verts.position(0)
        GLES20.glVertexAttribPointer(aPos, 2, GLES20.GL_FLOAT, false, 16, verts)
        GLES20.glEnableVertexAttribArray(aPos)
        verts.position(2)
        GLES20.glVertexAttribPointer(aTex, 2, GLES20.GL_FLOAT, false, 16, verts)
        GLES20.glEnableVertexAttribArray(aTex)
        GLES20.glDrawArrays(GLES20.GL_TRIANGLE_STRIP, 0, 4)
    }

    private fun dropPreview() {
        if (prevSurface == EGL14.EGL_NO_SURFACE) return
        EGL14.eglMakeCurrent(display, encSurface, encSurface, context)
        EGL14.eglDestroySurface(display, prevSurface)
        prevSurface = EGL14.EGL_NO_SURFACE
    }

    private fun compile(type: Int, src: String): Int {
        val s = GLES20.glCreateShader(type)
        GLES20.glShaderSource(s, src)
        GLES20.glCompileShader(s)
        val ok = IntArray(1)
        GLES20.glGetShaderiv(s, GLES20.GL_COMPILE_STATUS, ok, 0)
        check(ok[0] != 0) { "shader: ${GLES20.glGetShaderInfoLog(s)}" }
        return s
    }

    private fun link(vs: String, fs: String): Int {
        val p = GLES20.glCreateProgram()
        GLES20.glAttachShader(p, compile(GLES20.GL_VERTEX_SHADER, vs))
        GLES20.glAttachShader(p, compile(GLES20.GL_FRAGMENT_SHADER, fs))
        GLES20.glLinkProgram(p)
        val ok = IntArray(1)
        GLES20.glGetProgramiv(p, GLES20.GL_LINK_STATUS, ok, 0)
        check(ok[0] != 0) { "program: ${GLES20.glGetProgramInfoLog(p)}" }
        return p
    }

    private companion object {
        const val EGL_RECORDABLE_ANDROID = 0x3142

        const val VERTEX = """
attribute vec2 aPos;
attribute vec2 aTex;
varying vec2 vTex;
void main() {
  gl_Position = vec4(aPos, 0.0, 1.0);
  vTex = aTex;
}
"""

        const val FRAGMENT = """
#extension GL_OES_EGL_image_external : require
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
varying vec2 vTex;
uniform samplerExternalOES uTex;
void main() {
  gl_FragColor = texture2D(uTex, vTex);
}
"""
    }
}
