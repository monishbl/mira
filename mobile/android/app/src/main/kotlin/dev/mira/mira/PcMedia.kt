package dev.mira.mira

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.os.Build
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel

/**
 * The PC's music on the lock screen and in Quick Settings (a media session
 * and its notification), and its microphone's state for [MicTile].
 *
 * Channel "mira/pcmedia", from Dart:
 *   update {title, artist, album, playing, position, length, canSeek, art}
 *   clear → nothing plays, or the PC is away
 *   mic {muted} → true, false, or null (not known: the PC is away)
 * to Dart:
 *   cmd "PlayPause" | "Next" | "Previous" | "Seek:<ms>"
 *   toggleMic
 */
class PcMedia(private val context: Context, messenger: BinaryMessenger) {
    private val channel = MethodChannel(messenger, "mira/pcmedia")
    private val nm = context.getSystemService(NotificationManager::class.java)
    private var session: MediaSession? = null
    private var playing = false
    private var artBytes: ByteArray? = null
    private var art: Bitmap? = null

    init {
        channel.setMethodCallHandler { call, result ->
            when (call.method) {
                "update" -> {
                    @Suppress("UNCHECKED_CAST")
                    update(call.arguments as Map<String, Any?>)
                    result.success(null)
                }
                "clear" -> {
                    clear()
                    result.success(null)
                }
                "mic" -> {
                    setMic(call.argument<Boolean>("muted"))
                    result.success(null)
                }
                else -> result.notImplemented()
            }
        }
        toggleMic = { channel.invokeMethod("toggleMic", null) }
        onAction = ::cmd
    }

    private fun cmd(c: String) = channel.invokeMethod("cmd", c)

    /** Play and Pause both arrive as what they mean; the PC only knows a toggle. */
    private fun want(play: Boolean) {
        if (play != playing) cmd("PlayPause")
    }

    private fun open(): MediaSession = session ?: MediaSession(context, "mira-pc").apply {
        setCallback(object : MediaSession.Callback() {
            override fun onPlay() = want(true)
            override fun onPause() = want(false)
            override fun onSkipToNext() = cmd("Next")
            override fun onSkipToPrevious() = cmd("Previous")
            override fun onSeekTo(pos: Long) = cmd("Seek:$pos")
        })
        isActive = true
        session = this
    }

    private fun update(m: Map<String, Any?>) {
        val s = open()
        val title = m["title"] as? String ?: ""
        val artist = m["artist"] as? String ?: ""
        playing = m["playing"] == true
        val bytes = m["art"] as? ByteArray
        if (bytes == null) {
            art = null
        } else if (!bytes.contentEquals(artBytes)) {
            art = decode(bytes)
        }
        artBytes = bytes
        s.setMetadata(
            MediaMetadata.Builder()
                .putString(MediaMetadata.METADATA_KEY_TITLE, title)
                .putString(MediaMetadata.METADATA_KEY_ARTIST, artist)
                .putString(MediaMetadata.METADATA_KEY_ALBUM, m["album"] as? String)
                .apply {
                    (m["length"] as? Number)?.let { putLong(MediaMetadata.METADATA_KEY_DURATION, it.toLong()) }
                    art?.let { putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, it) }
                }
                .build()
        )
        var actions = PlaybackState.ACTION_PLAY or PlaybackState.ACTION_PAUSE or PlaybackState.ACTION_PLAY_PAUSE or
            PlaybackState.ACTION_SKIP_TO_NEXT or PlaybackState.ACTION_SKIP_TO_PREVIOUS
        if (m["canSeek"] == true) actions = actions or PlaybackState.ACTION_SEEK_TO
        s.setPlaybackState(
            PlaybackState.Builder()
                .setActions(actions)
                .setState(
                    if (playing) PlaybackState.STATE_PLAYING else PlaybackState.STATE_PAUSED,
                    (m["position"] as? Number)?.toLong() ?: 0L,
                    if (playing) 1f else 0f,
                )
                .build()
        )
        nm?.notify(ID, notification(s, title, artist))
    }

    /** Small enough for a notification. */
    private fun decode(b: ByteArray): Bitmap? {
        val o = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(b, 0, b.size, o)
        var n = 1
        while (maxOf(o.outWidth, o.outHeight) / (n * 2) >= 320) n *= 2
        return BitmapFactory.decodeByteArray(b, 0, b.size, BitmapFactory.Options().apply { inSampleSize = n })
    }

    private fun notification(s: MediaSession, title: String, artist: String): Notification {
        val b = if (Build.VERSION.SDK_INT >= 26) {
            nm?.createNotificationChannel(NotificationChannel(CHANNEL, "PC music", NotificationManager.IMPORTANCE_LOW))
            Notification.Builder(context, CHANNEL)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(context).setPriority(Notification.PRIORITY_LOW)
        }
        val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        // Android 13+ draws the buttons from the session; older ones use these.
        fun action(icon: Int, name: String, c: String) = @Suppress("DEPRECATION") Notification.Action.Builder(
            icon, name,
            PendingIntent.getBroadcast(context, 0, Intent(context, PcMediaAction::class.java).setAction(c), flags),
        ).build()
        return b.setSmallIcon(R.drawable.ic_pc_music)
            .setContentTitle(title)
            .setContentText(artist)
            .setLargeIcon(art)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setShowWhen(false)
            .setOnlyAlertOnce(true)
            .setOngoing(playing)
            .setContentIntent(
                PendingIntent.getActivity(context, 0, Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK), flags)
            )
            .addAction(action(android.R.drawable.ic_media_previous, "Previous", "Previous"))
            .addAction(
                if (playing) action(android.R.drawable.ic_media_pause, "Pause", "PlayPause")
                else action(android.R.drawable.ic_media_play, "Play", "PlayPause")
            )
            .addAction(action(android.R.drawable.ic_media_next, "Next", "Next"))
            .setStyle(Notification.MediaStyle().setMediaSession(s.sessionToken).setShowActionsInCompactView(0, 1, 2))
            .build()
    }

    private fun clear() {
        nm?.cancel(ID)
        session?.apply {
            isActive = false
            release()
        }
        session = null
        art = null
        artBytes = null
    }

    private fun setMic(muted: Boolean?) {
        micMuted = muted
        MicTile.showing?.refresh() // Quick Settings is open right now
    }

    fun release() {
        clear()
        toggleMic = null
        onAction = null
        setMic(null)
    }

    companion object {
        private const val ID = 9
        private const val CHANNEL = "pc_music"

        /** The PC's microphone: null while it can't be reached (or Mira isn't running). */
        @Volatile var micMuted: Boolean? = null
        var toggleMic: (() -> Unit)? = null
        var onAction: ((String) -> Unit)? = null
    }
}

/** The notification's buttons (before Android 13). */
class PcMediaAction : android.content.BroadcastReceiver() {
    override fun onReceive(c: Context, i: Intent) {
        PcMedia.onAction?.invoke(i.action ?: return)
    }
}

/** Quick Settings: mute the PC's microphone. Lit while the PC hears you. */
class MicTile : TileService() {
    override fun onStartListening() {
        showing = this
        refresh()
    }

    override fun onStopListening() {
        showing = null
    }

    fun refresh() {
        val t = qsTile ?: return
        val muted = PcMedia.micMuted
        t.state = when (muted) {
            null -> Tile.STATE_UNAVAILABLE
            true -> Tile.STATE_INACTIVE
            false -> Tile.STATE_ACTIVE
        }
        if (Build.VERSION.SDK_INT >= 29) {
            t.subtitle = when (muted) {
                null -> "Not connected"
                true -> "Muted"
                false -> "On"
            }
        }
        t.updateTile()
    }

    override fun onClick() {
        PcMedia.toggleMic?.invoke()
    }

    companion object {
        /** The tile while Quick Settings shows it (all on the main thread). */
        @android.annotation.SuppressLint("StaticFieldLeak") // cleared when it stops listening
        var showing: MicTile? = null
            private set
    }
}
