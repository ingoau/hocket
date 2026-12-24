package app.hocket.core

import android.os.Process
import android.os.SystemClock
import android.util.Log

/**
 * Startup milestones, logged once each under the `HocketPerf` tag as milliseconds since the process
 * started (`adb logcat -s HocketPerf`). Cheap enough to leave on: one log line per milestone per
 * process. `scripts/android-perf.sh` reads them to time cold starts.
 */
object PerfMarks {
    private val seen = java.util.concurrent.ConcurrentHashMap.newKeySet<String>()

    fun mark(name: String) {
        if (!seen.add(name)) return
        Log.i("HocketPerf", "$name ${SystemClock.uptimeMillis() - Process.getStartUptimeMillis()}")
    }
}
