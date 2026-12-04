package dev.mira.mira

/**
 * The pure geometry of the camera → PC picture: which way is up, and which
 * part of the camera's frame lands where in the fixed landscape output.
 * No Android types, so every case can be checked by hand (there is no JVM
 * test setup in this module; the cases below were run in jshell).
 *
 * Coordinates are normalized 0..1 with y going DOWN in every space:
 *  - output: the encoder frame (x right, y down; top-left = 0,0)
 *  - raw: the camera buffer as the sensor wrote it (row 0 = top)
 *
 * Rotation table, R = rotation(sensor, device, front), clockwise degrees
 * applied to the raw frame. device = OrientationEventListener snapped
 * (0 = held upright in portrait, 90 = left side up, 180 = upside down,
 * 270 = right side up):
 *
 *   lens   sensor | dev 0 | dev 90 | dev 180 | dev 270
 *   back     90   |  90   |  180   |  270    |   0
 *   back    270   |  270  |   0    |   90    |  180
 *   front   270   |  270  |  180   |   90    |   0
 *   front    90   |  90   |   0    |  270    |  180
 *
 * Test cases (checked):
 *  - rotation(90, 0, false) = 90; rotation(270, 0, true) = 270;
 *    rotation(90, 270, false) = 0; rotation(270, 90, true) = 180.
 *  - snap(-1, 90) = 90 (flat / unknown keeps the current one);
 *    snap(60, 0) = 0 (inside 45° + hysteresis); snap(70, 0) = 90;
 *    snap(30, 90) = 90 (coming back: still held); snap(20, 90) = 0;
 *    snap(350, 0) = 0; snap(290, 0) = 270; snap(200, 270) = 180.
 *  - quad(1280, 720, 1280, 720, 0, fit=false, mirror=false): full frame,
 *    tex TL(0,0) TR(1,0) BL(0,1) BR(1,1).
 *  - quad(1280, 720, 1280, 720, 90, fill): the upright picture is 720×1280;
 *    the centre 16:9 band is v 0.341..0.659 of it, so the output's TL
 *    samples raw (0.341, 1) and TR raw (0.341, 0) (raw is turned).
 *  - quad(1280, 720, 1280, 720, 90, fit=true): output rect x 0.342..0.658,
 *    full height; TL samples raw (0, 1), TR raw (0, 0), BL raw (1, 1).
 *  - quad(1440, 1080, 1280, 720, 0, fit=true): a 4:3 landscape buffer is
 *    still cropped (fit only applies to an upright portrait picture):
 *    v 0.125..0.875, full output.
 *  - mirror=true swaps left and right of the upright picture only.
 */
object CameraFrame {
    /** How far past the 45° midpoint the phone must turn before the picture follows. */
    const val HYSTERESIS = 20

    /** OrientationEventListener's "can't tell" (flat on a table). */
    const val UNKNOWN = -1

    /** The phone's physical orientation snapped to 0/90/180/270, sticky near the 45° lines. */
    fun snap(raw: Int, current: Int): Int {
        if (raw < 0) return current
        val r = raw % 360
        val d = abs180(r - current)
        if (d <= 45 + HYSTERESIS) return current
        return ((r + 45) / 90 * 90) % 360
    }

    /** The physical orientation implied by the display's rotation (before the sensor has spoken). */
    fun deviceFromDisplay(displayDeg: Int): Int = (360 - displayDeg % 360) % 360

    /**
     * Clockwise turn that makes the raw frame upright (and unmirrored: the
     * same as the JPEG orientation rule). The front camera faces the other
     * way, so the phone's turn counts the other way round.
     */
    fun rotation(sensor: Int, device: Int, front: Boolean): Int {
        val d = if (front) -device else device
        return ((sensor + d) % 360 + 720) % 360
    }

    /**
     * Where to draw and what to sample.
     * [pos]: the output rectangle's corners TL, TR, BL, BR as x,y pairs.
     * [tex]: the raw-frame point drawn at each of those corners (s,t pairs).
     */
    class Quad(val pos: FloatArray, val tex: FloatArray)

    /**
     * [bufW]×[bufH] raw frame, turned [rot] degrees clockwise, into an
     * [outW]×[outH] output. An upright picture that's portrait is either
     * centre-cropped to fill ([fit] false) or shown whole with black bars
     * ([fit] true); a landscape one is always centre-cropped to the output's
     * aspect. [mirror] flips the upright picture left↔right (the phone's own
     * front-camera preview).
     */
    fun quad(bufW: Int, bufH: Int, outW: Int, outH: Int, rot: Int, fit: Boolean, mirror: Boolean): Quad {
        val turned = rot % 180 != 0
        val uw = (if (turned) bufH else bufW).toFloat()
        val uh = (if (turned) bufW else bufH).toFloat()
        val aU = uw / uh
        val aO = outW.toFloat() / outH
        var x0 = 0f; var x1 = 1f; var y0 = 0f; var y1 = 1f // output rect
        var u0 = 0f; var u1 = 1f; var v0 = 0f; var v1 = 1f // visible part of the upright picture
        if (fit && aU < 1f) {
            if (aU < aO) {
                val w = aU / aO
                x0 = (1f - w) / 2f; x1 = 1f - x0
            } else {
                val h = aO / aU
                y0 = (1f - h) / 2f; y1 = 1f - y0
            }
        } else if (aU > aO) {
            val f = aO / aU
            u0 = (1f - f) / 2f; u1 = 1f - u0
        } else if (aU < aO) {
            val f = aU / aO
            v0 = (1f - f) / 2f; v1 = 1f - v0
        }
        if (mirror) { val t = u0; u0 = u1; u1 = t }
        val pos = floatArrayOf(x0, y0, x1, y0, x0, y1, x1, y1)
        val tex = FloatArray(8)
        raw(u0, v0, rot, tex, 0)
        raw(u1, v0, rot, tex, 2)
        raw(u0, v1, rot, tex, 4)
        raw(u1, v1, rot, tex, 6)
        return Quad(pos, tex)
    }

    /** The raw-frame point shown at (x, y) of the upright picture. */
    private fun raw(x: Float, y: Float, rot: Int, out: FloatArray, i: Int) {
        val s: Float
        val t: Float
        when ((rot % 360 + 360) % 360) {
            90 -> { s = y; t = 1f - x }
            180 -> { s = 1f - x; t = 1f - y }
            270 -> { s = 1f - y; t = x }
            else -> { s = x; t = y }
        }
        out[i] = s
        out[i + 1] = t
    }

    private fun abs180(d: Int): Int {
        val m = ((d % 360) + 360) % 360
        return if (m > 180) 360 - m else m
    }
}
