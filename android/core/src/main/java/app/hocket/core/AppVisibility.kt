package app.hocket.core

/**
 * Process-wide visibility flag updated by the main UI activity alongside `Command.SetVisibility`.
 * Backends (`ExoBackend`, `CastRenderer`) read this to back off background position heartbeats
 * when no UI screen is visible.
 */
object AppVisibility {
    @Volatile
    var visible: Boolean = true
}
