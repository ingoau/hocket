package app.hocket.playback

import android.content.Context
import android.media.AudioRouting
import android.media.AudioTrack
import android.os.Build
import android.os.Handler
import android.os.Looper
import androidx.media3.exoplayer.audio.AudioOutput
import androidx.media3.exoplayer.audio.AudioOutputProvider
import androidx.media3.exoplayer.audio.AudioSink
import androidx.media3.exoplayer.audio.AudioTrackAudioOutput
import androidx.media3.exoplayer.audio.AudioTrackAudioOutputProvider
import androidx.media3.exoplayer.audio.DefaultAudioSink
import androidx.media3.exoplayer.audio.ForwardingAudioOutputProvider
import androidx.media3.exoplayer.audio.ForwardingAudioSink

/** Observe each AudioTrack Media3 creates, including replacements during format or route changes. */
internal fun DefaultAudioSink.Builder.buildWithRouteLog(context: Context, player: String): AudioSink {
    val provider = AudioTrackAudioOutputProvider.Builder(context).build()
    val logging = object : ForwardingAudioOutputProvider(provider) {
        override fun getAudioOutput(outputConfig: AudioOutputProvider.OutputConfig): AudioOutput {
            val output = super.getAudioOutput(outputConfig)
            if (output is AudioTrackAudioOutput) {
                output.addListener(AudioTrackRouteLog(player, output.audioTrack))
            }
            return output
        }
    }
    val sink = setAudioOutputProvider(logging).build()
    // DefaultAudioSink only exposes capabilities when it sees the unwrapped provider.
    return object : ForwardingAudioSink(sink) {
        override fun getAudioCapabilities() = provider.audioCapabilities
    }
}

/** The connected and preferred outputs can both differ from the device carrying this stream. */
internal class AudioTrackRouteLog(player: String, private val track: AudioTrack) :
    AudioRouting.OnRoutingChangedListener, AudioOutput.Listener {
    private val label = "audio track $player session=${track.audioSessionId}"
    @Volatile private var released = false

    init {
        runCatching { track.addOnRoutingChangedListener(this, Handler(Looper.getMainLooper())) }
            .onFailure { PlaybackLog.w("$label routing listener unavailable: ${it.javaClass.simpleName}") }
        PlaybackLog.i("$label created")
    }

    override fun onRoutingChanged(router: AudioRouting) = snapshot("route changed")

    // A track can already have a route when the listener is registered. Android can also
    // return no route until playback starts, so sample once the output actually advances.
    override fun onPositionAdvancing(playoutStartSystemTimeMs: Long) = snapshot("advancing")

    override fun onUnderrun() = snapshot("underrun")
    override fun onOffloadDataRequest() = Unit
    override fun onOffloadPresentationEnded() = Unit

    override fun onReleased() {
        released = true
        runCatching { track.removeOnRoutingChangedListener(this) }
        PlaybackLog.i("$label released")
    }

    private fun snapshot(event: String) {
        if (released) return
        // The platform can release a track while a callback is in flight.
        val details = runCatching {
            val devices = if (Build.VERSION.SDK_INT >= 36) track.routedDevices else listOfNotNull(track.routedDevice)
            val routed = devices.joinToString { PlaybackLog.route(it) }.ifEmpty { "none" }
            val preferred = track.preferredDevice?.let(PlaybackLog::route) ?: "system"
            "routed=$routed preferred=$preferred playing=${track.playState == AudioTrack.PLAYSTATE_PLAYING} frames=${track.playbackHeadPosition}"
        }.getOrElse { "route unavailable: ${it.javaClass.simpleName}" }
        PlaybackLog.i("$label $event: $details")
    }
}
