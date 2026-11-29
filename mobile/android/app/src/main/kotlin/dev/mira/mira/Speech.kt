package dev.mira.mira

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Bundle
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel

/**
 * Dictation into a text field with Android's own speech recognizer (no
 * extra library; whatever recognizer the phone has, on-device when it can).
 *
 * Channel "mira/speech": available() → bool, start(), stop().
 * Calls back "words" {text, final} as it hears them, and "end" when it stops.
 */
class Speech(private val activity: Activity, messenger: BinaryMessenger) {
    private val ch = MethodChannel(messenger, "mira/speech")
    private var rec: SpeechRecognizer? = null
    private var waitingForMic = false

    init {
        ch.setMethodCallHandler { call, result ->
            when (call.method) {
                "available" -> result.success(SpeechRecognizer.isRecognitionAvailable(activity))
                "start" -> { start(); result.success(null) }
                "stop" -> { rec?.stopListening(); result.success(null) }
                else -> result.notImplemented()
            }
        }
    }

    private fun start() {
        if (activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            waitingForMic = true
            activity.requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), PERM_REQUEST)
            return
        }
        rec?.destroy()
        val r = SpeechRecognizer.createSpeechRecognizer(activity)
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
            .putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, true)
        r.startListening(i)
    }

    private fun send(b: Bundle?, final: Boolean) {
        val text = b?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull() ?: return
        ch.invokeMethod("words", mapOf("text" to text, "final" to final))
    }

    fun onPermissionResult(code: Int, grants: IntArray) {
        if (code != PERM_REQUEST || !waitingForMic) return
        waitingForMic = false
        if (grants.isNotEmpty() && grants.all { it == PackageManager.PERMISSION_GRANTED }) start()
        else ch.invokeMethod("end", null)
    }

    fun release() {
        rec?.destroy()
        rec = null
    }

    companion object {
        private const val PERM_REQUEST = 7311
    }
}
