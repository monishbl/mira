package dev.mira.mira

import android.content.Context
import android.provider.Settings
import android.util.Log

/**
 * "Sleep with the PC → Turn the screen off after": while Mira is dark for
 * the PC, Android's screen timeout is shortened (with "Modify system
 * settings"), and put back the moment Mira lights again.
 *
 * Never leaves the user's timeout changed: the original is saved (with
 * commit, before the write) so a crash, a kill or an update can't lose it;
 * [restore] runs on every way out (lit again, the setting off, leaving for
 * another app, the activity going away, the next start, an update). It
 * only writes the original back if the timeout is still the one Mira set:
 * a value the user picked meanwhile in Android's settings is kept.
 *
 * Which timeout to use is decided in Dart (screen_timeout.dart); this only
 * applies it.
 */
object ScreenTimeout {
    private const val PREFS = "mira-native"
    private const val ORIG = "timeout_orig" // the user's own timeout (ms)
    private const val OURS = "timeout_ours" // what Mira set it to (ms)
    private const val TAG = "MiraTimeout"

    fun canWrite(c: Context): Boolean = try {
        Settings.System.canWrite(c)
    } catch (_: Exception) {
        false
    }

    private fun current(c: Context): Int? = try {
        Settings.System.getInt(c.contentResolver, Settings.System.SCREEN_OFF_TIMEOUT)
    } catch (_: Exception) {
        null
    }

    private fun write(c: Context, ms: Int): Boolean = try {
        Settings.System.putInt(c.contentResolver, Settings.System.SCREEN_OFF_TIMEOUT, ms)
    } catch (e: Exception) {
        Log.w(TAG, "can't set the screen timeout: $e")
        false
    }

    /** The user's own timeout: the saved original while Mira has it shortened. */
    fun user(c: Context): Int? {
        val p = c.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        return if (p.contains(ORIG)) p.getInt(ORIG, 0) else current(c)
    }

    /** Dark: the screen goes off after [ms] (only ever shorter than the user's). */
    fun shorten(c: Context, ms: Int) {
        if (ms <= 0) return restore(c)
        if (!canWrite(c)) return
        val p = c.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val cur = current(c) ?: return
        if (p.contains(ORIG) && cur != p.getInt(OURS, -1)) {
            // Changed in Android's settings while Mira had it: that's the
            // user's value now.
            p.edit().remove(ORIG).remove(OURS).commit()
        }
        if (!p.contains(ORIG)) {
            // Already as short: nothing to change ("never" may be stored as
            // a negative number: that's longer).
            if (cur in 1..ms) return
            if (!p.edit().putInt(ORIG, cur).putInt(OURS, ms).commit()) return
        } else {
            if (cur == ms) return
            p.edit().putInt(OURS, ms).commit()
        }
        if (!write(c, ms)) restore(c)
    }

    /** The user's own timeout back (if Mira changed it). Safe to call any time. */
    fun restore(c: Context) {
        val p = c.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        if (!p.contains(ORIG)) return
        val orig = p.getInt(ORIG, 0)
        val ours = p.getInt(OURS, -1)
        val cur = current(c)
        if (cur != null && cur != ours) {
            // The user set another value meanwhile: keep theirs.
            p.edit().remove(ORIG).remove(OURS).commit()
            return
        }
        // No permission any more (taken back while dark): keep the saved
        // value and try again next time.
        if (!canWrite(c)) return
        if (write(c, orig)) p.edit().remove(ORIG).remove(OURS).commit()
    }
}
