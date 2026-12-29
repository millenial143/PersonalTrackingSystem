package dev.pts.mobile

import android.Manifest
import android.app.*
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.IBinder
import android.os.PowerManager
import java.io.FileOutputStream
import java.io.RandomAccessFile
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

class RecordingService : Service() {
    private val executor = Executors.newSingleThreadExecutor()
    private enum class CaptureCommand { RECORD, PAUSE, FINISH }
    private val command = AtomicReference(CaptureCommand.PAUSE)
    private val main = Handler(Looper.getMainLooper())
    @Volatile private var recorder: AudioRecord? = null
    private val repo get() = applicationContext.repository()

    override fun onBind(intent: Intent?): IBinder? = null
    override fun onCreate() {
        super.onCreate()
        getSystemService(NotificationManager::class.java).createNotificationChannel(NotificationChannel(CHANNEL, "Запись голоса", NotificationManager.IMPORTANCE_LOW))
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == PAUSE || intent?.action == FINISH) {
            val id = intent.getStringExtra("id")
            if (id == activeId && id != null) command.compareAndSet(CaptureCommand.RECORD,
                if (intent.action == FINISH) CaptureCommand.FINISH else CaptureCommand.PAUSE)
            if (activeId == null) stopSelf(startId)
            return START_NOT_STICKY
        }
        val id = intent?.getStringExtra("id") ?: run { stopSelf(); return START_NOT_STICKY }
        if (activeId != null) return START_NOT_STICKY
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) { stopSelf(); return START_NOT_STICKY }
        currentRecording.value = id
        command.set(CaptureCommand.RECORD)
        try {
            val notification = Notification.Builder(this, CHANNEL).setSmallIcon(R.drawable.ic_record).setContentTitle("Идёт запись голоса")
                .setContentText("Нажмите «Пауза», чтобы продолжить позже").setOngoing(true)
                .setContentIntent(PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT))
                .addAction(Notification.Action.Builder(null, "Пауза", PendingIntent.getService(this, 1, Intent(this, RecordingService::class.java).setAction(PAUSE).putExtra("id", id), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)).build()).build()
            if (Build.VERSION.SDK_INT >= 30) startForeground(1, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE) else startForeground(1, notification)
            executor.execute { capture(id) }
        } catch (error: Exception) {
            command.set(CaptureCommand.PAUSE)
            executor.execute {
                try { repo.dao.recording(id)?.let { repo.dao.update(it.copy(status = "paused", error = Repository.safeMessage(error))) } }
                finally { main.post { stopSession() } }
            }
        }
        return START_NOT_STICKY
    }

    private fun capture(id: String) {
        var problem: String? = null
        var bytes = 0L
        var wakeLock: PowerManager.WakeLock? = null
        try {
            wakeLock = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "pts:voice-recording").apply { acquire(2 * 60 * 60 * 1000L + 60000) }
            val row = repo.dao.recording(id) ?: throw IllegalStateException("Черновик не найден")
            require(row.status == "paused") { "Черновик уже завершён" }
            val file = repo.pcm(id)
            RandomAccessFile(file, "rw").use { it.setLength(RecordingPolicy.alignedBytes(it.length())); it.fd.sync() }
            bytes = file.length()
            require(bytes < RecordingPolicy.MAX_PCM_BYTES) { "Достигнут предел записи — 2 часа. Завершите черновик." }
            repo.checkSpace(16L * 1024 * 1024)
            repo.dao.update(row.copy(status = "recording", pcmBytes = bytes, error = null, errorCode = null))
            val size = AudioRecord.getMinBufferSize(16000, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT).coerceAtLeast(8192)
            val device = AudioRecord.Builder().setAudioSource(MediaRecorder.AudioSource.VOICE_RECOGNITION)
                .setAudioFormat(AudioFormat.Builder().setEncoding(AudioFormat.ENCODING_PCM_16BIT).setSampleRate(16000).setChannelMask(AudioFormat.CHANNEL_IN_MONO).build())
                .setBufferSizeInBytes(size).build()
            recorder = device
            check(device.state == AudioRecord.STATE_INITIALIZED) { "Микрофон недоступен. Черновик сохранён." }
            device.startRecording()
            check(device.recordingState == AudioRecord.RECORDSTATE_RECORDING) { "Не удалось начать запись" }
            FileOutputStream(file, true).use { output ->
                val buffer = ByteArray(4096)
                var synced = bytes
                while (command.get() == CaptureCommand.RECORD) {
                    val count = device.read(buffer, 0, buffer.size, AudioRecord.READ_BLOCKING)
                    check(count >= 0) { "Микрофон прервал запись. Черновик сохранён." }
                    if (count == 0) continue
                    val remaining = RecordingPolicy.MAX_PCM_BYTES - bytes
                    val written = minOf(count.toLong(), remaining).toInt() / 2 * 2
                    output.write(buffer, 0, written); bytes += written
                    if (bytes - synced >= RecordingPolicy.BYTES_PER_SECOND) {
                        output.fd.sync(); synced = bytes
                        repo.dao.recording(id)?.let { repo.dao.update(it.copy(pcmBytes = bytes)) }
                        repo.checkSpace(16L * 1024 * 1024)
                    }
                    if (bytes >= RecordingPolicy.MAX_PCM_BYTES) { problem = "Достигнут предел записи — 2 часа. Завершите черновик."; break }
                }
                output.fd.sync()
            }
        } catch (error: Exception) { problem = Repository.safeMessage(error) }
        finally {
            finishCapture(stopAudio = {
                val device = recorder; recorder = null
                try { device?.stop() } finally { device?.release() }
            }, persist = {
                val finish = command.getAndSet(CaptureCommand.PAUSE) == CaptureCommand.FINISH
                repo.dao.recording(id)?.let { row ->
                    repo.dao.update(row.copy(status = "paused", pcmBytes = repo.pcm(id).length(), error = problem))
                    if (finish && problem == null) {
                        try { repo.finish(id) }
                        catch (error: Exception) {
                            val paused = repo.dao.recording(id)
                            if (paused?.status == "paused") repo.dao.update(paused.copy(error = Repository.safeMessage(error)))
                        }
                    }
                }
            }, releaseCpu = { if (wakeLock?.isHeld == true) wakeLock?.release() }, finishService = {
                main.post { stopSession() }
            }, report = { repo.message.value = "Запись остановлена. Черновик сохранён; состояние будет восстановлено при следующем запуске." })
        }
    }

    private fun stopSession() {
        try { stopForeground(STOP_FOREGROUND_REMOVE) } finally {
            stopSelf()
            currentRecording.value = null
        }
    }

    override fun onDestroy() { command.compareAndSet(CaptureCommand.RECORD, CaptureCommand.PAUSE); executor.shutdown(); super.onDestroy() }
    companion object {
        const val START = "dev.pts.mobile.START"
        const val PAUSE = "dev.pts.mobile.PAUSE"
        const val FINISH = "dev.pts.mobile.FINISH"
        private const val CHANNEL = "voice-recording"
        private val currentRecording = MutableStateFlow<String?>(null)
        val activeRecording = currentRecording.asStateFlow()
        val activeId: String? get() = currentRecording.value
    }
}
