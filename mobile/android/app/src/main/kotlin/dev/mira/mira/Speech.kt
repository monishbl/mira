package dev.mira.mira

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel

/**
 * Dictation into a text field with Android's own speech recognizer (no
 * extra library), on-device only: the phone never goes online, and the
 * default recognizer may send audio to a server. So it's the on-device
 * recognizer (Android 12+, when the phone has one) or nothing: where only
 * a network recognizer exists, available() is false and the mic is hidden.
 *
 * Channel "mira/speech": available() → bool, start(), stop().
 * Calls back "words" {text, final} as it hears them, and "end" when it stops.
 *
 * Without one, the PC can write it down (its own whisper.cpp, over Mira's
 * encrypted link): record(), recordStop(); calls back "pcm" (16 kHz mono,
 * 16-bit), and "end" if the mic can't be had.
 */
class Speech(private val activity: Activity, messenger: BinaryMessenger) {
    private val ch = MethodChannel(messenger, "mira/speech")
    private var rec: SpeechRecognizer? = null
    private var waitingForMic: (() -> Unit)? = null
    private var mic: MicCapture? = null
    private val main = Handler(Looper.getMainLooper())

    init {
        ch.setMethodCallHandler { call, result ->
            when (call.method) {
                "available" -> result.success(onDevice())
                "start" -> { start(); result.success(null) }
                "record" -> { record(); result.success(null) }
                "recordStop" -> { waitingForMic = null; mic?.stop(); mic = null; result.success(null) }
                "stop" -> { rec?.stopListening(); result.success(null) }
                else -> result.notImplemented()
            }
        }
    }

    /** Asks for the mic if need be, then goes on with [then]. */
    private fun mayListen(then: () -> Unit): Boolean {
        if (activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) return true
        waitingForMic = then
        activity.requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), PERM_REQUEST)
        return false
    }

    private fun record() {
        if (!mayListen(::record)) return
        mic?.stop()
        mic = MicCapture(16000) { b -> main.post { ch.invokeMethod("pcm", b) } }.also { it.start() }
    }

    private fun start() {
        if (!mayListen(::start)) return
        rec?.destroy()
        // Never the network one, even if Dart asks anyway.
        if (!onDevice()) {
            ch.invokeMethod("end", null)
            return
        }
        val r = SpeechRecognizer.createOnDeviceSpeechRecognizer(activity)
        rec = r
        r.setRecognitionListener(object : RecognitionListener {
            override fun onPartialResults(b: Bundle?) = send(b, false)
            override fun onResults(b: Bundle?) {
                send(b, true)
                ch.invokeMethod("end", null)
            }
            override fun onError(error: Int) { ch.invokeMethod("end", null) }
            override fun onReadyForSpeech(p: Bundle?) {}
            override fun onBeginningOfSpeech() {}
            override fun onRmsChanged(rms: Float) {}
            override fun onBufferReceived(b: ByteArray?) {}
            override fun onEndOfSpeech() {}
            override fun onEvent(type: Int, p: Bundle?) {}
        })
        val i = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
            .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            .putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
            // Redundant with the on-device recognizer, but says it twice
            // in case a vendor's on-device service also has a cloud mode.
            .putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, true)
        r.startListening(i)
    }

    private fun send(b: Bundle?, final: Boolean) {
        val text = b?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull() ?: return
        ch.invokeMethod("words", mapOf("text" to text, "final" to final))
    }

    fun onPermissionResult(code: Int, grants: IntArray) {
        if (code != PERM_REQUEST) return
        val then = waitingForMic ?: return
        waitingForMic = null
        if (grants.isNotEmpty() && grants.all { it == PackageManager.PERMISSION_GRANTED }) then()
        else ch.invokeMethod("end", null)
    }

    /** An on-device recognizer exists (API 31+). Older Android has no way
     *  to ask for one, so no dictation there. */
    private fun onDevice(): Boolean =
        Build.VERSION.SDK_INT >= 31 && SpeechRecognizer.isOnDeviceRecognitionAvailable(activity)

    fun release() {
        rec?.destroy()
        rec = null
        mic?.stop()
        mic = null
    }

    companion object {
        private const val PERM_REQUEST = 7311
    }
}
