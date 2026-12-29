package app.hocket.core

import android.os.Process
import android.os.SystemClock
import android.util.Log

/**
 * Startup milestones, logged once each under the `HocketPerf` tag as milliseconds since the process
 * started (`adb logcat -s HocketPerf`). Cheap enough to leave on: one log line per milestone per
 * process. `scripts/android-perf.sh` reads them to time cold starts. Keep the same values for
 * diagnostics even when the device's logcat buffer has already rolled over.
 */
object PerfMarks {
    private val marks = linkedMapOf<String, Long>()

    fun mark(name: String, uptimeMs: Long = SystemClock.uptimeMillis()) {
        val elapsed = uptimeMs - Process.getStartUptimeMillis()
        synchronized(marks) {
            if (name in marks) return
            marks[name] = elapsed
        }
        Log.i("HocketPerf", "$name $elapsed")
    }

    /** Callers on different threads may reach the lock out of order. */
    fun snapshot(): List<Pair<String, Long>> = synchronized(marks) { marks.toList() }.sortedBy { it.second }
}
