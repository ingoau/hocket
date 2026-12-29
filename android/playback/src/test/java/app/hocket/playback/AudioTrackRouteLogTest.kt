package app.hocket.playback

import android.app.Application
import android.media.AudioDeviceInfo
import android.media.AudioTrack
import android.os.Looper
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.exoplayer.audio.AudioSink
import androidx.media3.exoplayer.audio.DefaultAudioSink
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.DevLog
import java.nio.ByteBuffer
import java.nio.ByteOrder
import org.junit.Assert.assertTrue
import org.junit.Assert.assertFalse
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.AudioDeviceInfoBuilder
import org.robolectric.shadows.ShadowAudioTrack

@RunWith(AndroidJUnit4::class)
@Config(sdk = [34], application = Application::class)
class AudioTrackRouteLogTest {
    @Test
    fun queuedAndNewRouteNotificationsAreIgnoredAfterRelease() {
        val track = AudioTrack.Builder().setBufferSizeInBytes(4096).build()
        try {
            val log = AudioTrackRouteLog("retired", track)
            ShadowAudioTrack.setRoutedDevice(AudioDeviceInfoBuilder.newBuilder().setType(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP).build())
            log.onReleased()
            shadowOf(Looper.getMainLooper()).idle()
            routeTo(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER)
            assertFalse(DevLog.recent().lines().any { "audio track retired" in it && "route changed" in it })
        } finally {
            track.release()
        }
    }

    @Test
    fun recordsTheActualRouteEvenWhenTheAppHasNoPreference() {
        val context = ApplicationProvider.getApplicationContext<Application>()
        val sink = DefaultAudioSink.Builder(context).buildWithRouteLog(context, "test")
        sink.setListener(object : AudioSink.Listener {
            override fun onPositionDiscontinuity() = Unit
            override fun onUnderrun(bufferSize: Int, bufferSizeMs: Long, elapsedSinceLastFeedMs: Long) = Unit
            override fun onSkipSilenceEnabledChanged(skipSilenceEnabled: Boolean) = Unit
        })
        val format = Format.Builder().setSampleMimeType(MimeTypes.AUDIO_RAW)
            .setSampleRate(48_000).setChannelCount(2).setPcmEncoding(C.ENCODING_PCM_16BIT).build()
        try {
            sink.configure(format, 0, null)
            sink.play()
            sink.handleBuffer(ByteBuffer.allocateDirect(4096).order(ByteOrder.nativeOrder()), 0, 1)
            routeTo(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER)
            routeTo(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP)
            val lines = DevLog.recent().lines().filter { "audio track test" in it && "route changed" in it }
            assertTrue(lines.toString(), lines.any { "routed=speaker#" in it })
            assertTrue(lines.toString(), lines.last().contains("routed=Bluetooth A2DP#"))
            assertTrue(lines.toString(), lines.last().contains("preferred=system"))
        } finally {
            sink.reset()
            sink.release()
        }
    }

    private fun routeTo(type: Int) {
        ShadowAudioTrack.setRoutedDevice(AudioDeviceInfoBuilder.newBuilder().setType(type).build())
        shadowOf(Looper.getMainLooper()).idle()
    }
}
