package dev.pts.toolchainsmoke

import androidx.room.Room
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.WorkManager
import android.media.MediaCodec
import android.media.MediaExtractor
import android.media.MediaFormat
import java.io.File
import kotlin.math.PI
import kotlin.math.sin
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class DeviceSmokeTest {
    @Test fun nativeLibraryAndRoomRunOnAndroid() {
        assertEquals(42, NativeProbe.value())
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val pcm = ShortArray(16000) { (sin(2 * PI * 440 * it / 16000) * 12000).toInt().toShort() }
        val mp3 = NativeProbe.encodeMp3(pcm, 16000)
        assertTrue("LAME produced an MP3 payload", mp3.size > 100)
        val audio = File(context.cacheDir, "synthetic-toolchain-smoke.mp3")
        try {
            audio.writeBytes(mp3)
            verifyAndroidDecodesMp3(audio)
        } finally {
            audio.delete()
        }
        val db = Room.inMemoryDatabaseBuilder(context, ProbeDatabase::class.java).build()
        try {
            db.rows().insert(ProbeRow(7, "persisted"))
            assertEquals("persisted", db.rows().text(7))
        } finally {
            db.close()
        }
        val work = OneTimeWorkRequestBuilder<ProbeWorker>().build()
        WorkManager.getInstance(context).enqueue(work).result.get()
        val deadline = System.currentTimeMillis() + 30_000
        var state = requireNotNull(WorkManager.getInstance(context).getWorkInfoById(work.id).get()).state
        while (!state.isFinished && System.currentTimeMillis() < deadline) {
            Thread.sleep(100)
            state = requireNotNull(WorkManager.getInstance(context).getWorkInfoById(work.id).get()).state
        }
        assertEquals(androidx.work.WorkInfo.State.SUCCEEDED, state)
    }

    private fun verifyAndroidDecodesMp3(file: File) {
        val extractor = MediaExtractor()
        var decoder: MediaCodec? = null
        try {
            extractor.setDataSource(file.absolutePath)
            val format = extractor.getTrackFormat(0)
            assertEquals("audio/mpeg", format.getString(MediaFormat.KEY_MIME))
            assertEquals(16000, format.getInteger(MediaFormat.KEY_SAMPLE_RATE))
            assertEquals(1, format.getInteger(MediaFormat.KEY_CHANNEL_COUNT))
            extractor.selectTrack(0)
            val codec = MediaCodec.createDecoderByType("audio/mpeg")
            decoder = codec
            codec.configure(format, null, null, 0)
            codec.start()
            var inputEnded = false
            var outputBytes = 0
            val info = MediaCodec.BufferInfo()
            val deadline = System.currentTimeMillis() + 30_000
            while (outputBytes == 0 && System.currentTimeMillis() < deadline) {
                if (!inputEnded) {
                    val slot = codec.dequeueInputBuffer(10_000)
                    if (slot >= 0) {
                        val count = extractor.readSampleData(requireNotNull(codec.getInputBuffer(slot)), 0)
                        if (count < 0) {
                            codec.queueInputBuffer(slot, 0, 0, 0, MediaCodec.BUFFER_FLAG_END_OF_STREAM)
                            inputEnded = true
                        } else {
                            codec.queueInputBuffer(slot, 0, count, extractor.sampleTime, 0)
                            extractor.advance()
                        }
                    }
                }
                val slot = codec.dequeueOutputBuffer(info, 10_000)
                if (slot >= 0) {
                    outputBytes += info.size
                    codec.releaseOutputBuffer(slot, false)
                }
            }
            assertTrue("Android decoder produced PCM from LAME MP3", outputBytes > 0)
        } finally {
            decoder?.release()
            extractor.release()
        }
    }
}
