package dev.pts.mobile

import android.app.Application
import android.content.Context
import android.os.StatFs
import androidx.room.Room
import androidx.work.*
import java.io.File
import java.io.FileOutputStream
import java.io.RandomAccessFile
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.security.MessageDigest
import java.time.Instant
import java.util.UUID
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONObject

// WorkManager stores worker class names in its database; keep queued pre-PTS jobs runnable.
class CompatibleWorkerFactory : WorkerFactory() {
    override fun createWorker(appContext: Context, workerClassName: String, workerParameters: WorkerParameters): ListenableWorker? =
        when (workerClassName) {
            "dev.ltt.mobile.EncodeWorker" -> EncodeWorker(appContext, workerParameters)
            "dev.ltt.mobile.UploadWorker" -> UploadWorker(appContext, workerParameters)
            else -> null
        }
}

class TrackerApplication : Application(), Configuration.Provider {
    override val workManagerConfiguration: Configuration
        get() = Configuration.Builder().setWorkerFactory(CompatibleWorkerFactory()).build()
    val repository by lazy { Repository(this) }
    override fun onCreate() { super.onCreate(); repository.scope.launch { repository.initialize() } }
}
fun Context.repository(): Repository = (applicationContext as TrackerApplication).repository

class Repository(private val context: Context, databaseName: String = "tracker.sqlite", settingsNamespace: String = "connection") {
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    val database = Room.databaseBuilder(context, TrackerDatabase::class.java, databaseName)
        .addMigrations(TrackerDatabase.MIGRATION_1_2, TrackerDatabase.MIGRATION_2_3, TrackerDatabase.MIGRATION_3_4).build()
    val dao = database.dao()
    val settings = SecureSettings(context, settingsNamespace)
    val ready = MutableStateFlow(false)
    val message = MutableStateFlow<String?>(null)
    val connected = MutableStateFlow<ConnectionSettings?>(null)
    val diaryTypes = MutableStateFlow(listOf(DiaryType("diary", "Дневник")))
    private val typeCache = context.getSharedPreferences("pts.diary-types.$settingsNamespace", Context.MODE_PRIVATE)

    private fun loadDiaryTypes(cfg: ConnectionSettings, info: JSONObject): List<DiaryType> {
        if (info.optJSONObject("capabilities")?.optBoolean("diary_types") != true) return listOf(DiaryType("diary", "Дневник"))
        return DiaryType.parse(ApiClient(cfg).get("/v1/diary/types").getJSONArray("types"))
    }
    private fun saveDiaryTypes(cfg: ConnectionSettings, types: List<DiaryType>) {
        val array = org.json.JSONArray()
        types.forEach { array.put(JSONObject().put("id", it.id).put("name", it.name)) }
        check(typeCache.edit().putString(cfg.serverId, array.toString()).commit()) { "Не удалось сохранить типы дневника" }
        diaryTypes.value = types
    }
    val audioDirectory = File(context.filesDir, "recordings").apply { mkdirs() }

    fun pcm(id: String): File = File(audioDirectory, "${UUID.fromString(id)}.pcm")
    fun mp3(id: String): File = File(audioDirectory, "${UUID.fromString(id)}.mp3")
    fun partialMp3(id: String): File = File(audioDirectory, "${UUID.fromString(id)}.mp3.part")

    fun initialize(schedule: Boolean = true) {
        try {
            connected.value = settings.load()
            connected.value?.let { cfg -> typeCache.getString(cfg.serverId, null)?.let { diaryTypes.value = DiaryType.parse(org.json.JSONArray(it)) } }
            for (row in dao.recordings()) {
                if (row.status == "recording" && RecordingService.activeId != row.id) {
                    val file = pcm(row.id)
                    if (file.exists()) RandomAccessFile(file, "rw").use { it.setLength(RecordingPolicy.alignedBytes(it.length())); it.fd.sync() }
                    dao.update(row.copy(status = "paused", pcmBytes = file.length(), error = "Запись восстановлена после остановки приложения. Можно продолжить."))
                }
                if (schedule && row.status in setOf("encoding", "queued", "uploading", "processing")) enqueue(row.id)
            }
        } catch (error: Exception) { message.value = safeMessage(error) }
        finally { ready.value = true }
    }

    fun connect(address: String, port: String, newToken: String, caPem: String) {
        val endpoint = try { EndpointPolicy.normalize(address, port, BuildConfig.DEBUG) }
        catch (error: IllegalArgumentException) {
            throw ConnectionInputException(error.message ?: "Проверьте адрес и порт сервера.")
        }
        val old = try { settings.load() } catch (_: Exception) { null }
        val token = newToken.trim().ifEmpty { if (old?.endpoint == endpoint) old.token else "" }
        if (token.isBlank() || token.length > 4096 || token.any(Char::isWhitespace)) throw ConnectionInputException("Введите ключ устройства")
        val pending = dao.recordings().filter { !it.serverAck }
        if (pending.any { it.endpoint != endpoint }) throw ConnectionInputException("Есть неотправленные записи. Сначала отправьте их на прежний сервер; смена адреса не переносит очередь.")
        val proposed = ConnectionSettings(endpoint, token, caPem.trim())
        val info = ApiClient(proposed).get("/v1/info")
        if (info.optInt("api_version") != 1) throw ConnectionInputException("Сервер использует неподдерживаемую версию API")
        val serverId = validId(info.getString("server_id"))
        val databaseId = info.optNullable("database_id")?.let(::validId).orEmpty()
        if (pending.any { it.serverId.isNotEmpty() && it.serverId != serverId }) throw ConnectionInputException("Это другой сервер. Неотправленные записи сохранены для прежнего сервера.")
        if (pending.any { it.databaseId.isNotEmpty() && it.databaseId != databaseId }) throw ConnectionInputException("На сервере другая база. Очередь сохранена и не отправлена.")
        val verified = proposed.copy(serverId = serverId, databaseId = databaseId)
        val projects = loadProjects(verified)
        val types = loadDiaryTypes(verified, info)
        saveDiaryTypes(verified, types)
        settings.save(verified)
        connected.value = verified
        database.runInTransaction { dao.clearProjects(); dao.putProjects(projects) }
        dao.recordings().filter { it.status in setOf("queued", "uploading", "processing") }.forEach { enqueue(it.id) }
    }

    fun refreshProjects() {
        val cfg = settings.load() ?: throw IllegalStateException("Сначала настройте подключение")
        val info = ApiClient(cfg).get("/v1/info")
        checkIdentity(cfg.serverId, cfg.databaseId, info)
        val updated = cfg.copy(databaseId = info.optNullable("database_id").orEmpty())
        val projects = loadProjects(updated)
        saveDiaryTypes(updated, loadDiaryTypes(updated, info))
        settings.save(updated); connected.value = updated
        database.runInTransaction { dao.clearProjects(); dao.putProjects(projects) }
        message.value = "Проекты обновлены"
    }

    private fun loadProjects(cfg: ConnectionSettings): List<ProjectRow> {
        val body = ApiClient(cfg).get("/v1/projects")
        require(body.optNullable("database_id").orEmpty() == cfg.databaseId) { "База сервера изменилась во время подключения" }
        val array = body.getJSONArray("projects")
        require(array.length() <= 50000) { "Слишком много проектов" }
        return (0 until array.length()).map { index -> array.getJSONObject(index).let {
            ProjectRow(validId(it.getString("id")), it.getString("name"), it.optString("description"), it.optNullable("parent_project_id"))
        } }
    }

    fun createDraft(kind: String, projectId: String?, category: String = TaskCategory.ACTIVE, diaryType: String = "diary"): RecordingRow {
        require(kind in setOf("task", "diary"))
        val draftCategory = if (kind == "task") TaskCategory.requireValid(category) else TaskCategory.ACTIVE
        val cfg = settings.load() ?: throw IllegalStateException("Сначала подключитесь к серверу в настройках")
        require(cfg.serverId.isNotBlank()) { "Сначала проверьте подключение" }
        require(RecordingService.activeId == null) { "Сначала поставьте текущую запись на паузу" }
        val project = if (kind == "task") dao.projects().find { it.id == projectId } ?: throw IllegalArgumentException("Выберите проект") else null
        if (kind == "diary") require(diaryTypes.value.any { it.id == diaryType }) { "Выберите доступный тип дневника" }
        checkSpace(16L * 1024 * 1024)
        val startedAt = Instant.now()
        val row = RecordingRow(UUID.randomUUID().toString(), kind, project?.id, project?.name.orEmpty(), startedAt.toString(), cfg.endpoint, cfg.serverId, cfg.databaseId, category = draftCategory, diaryType = if (kind == "diary") diaryType else "diary", diaryDate = if (kind == "diary") startedAt.atZone(java.time.ZoneId.systemDefault()).toLocalDate().toString() else null)
        FileOutputStream(pcm(row.id)).use { it.fd.sync() }
        syncDirectory(audioDirectory)
        dao.insert(row)
        return row
    }

    internal fun finish(id: String, schedule: (String) -> Unit = { enqueue(it).result.get() }) {
        val row = dao.recording(id) ?: return
        require(row.status == "paused") { "Сначала поставьте запись на паузу" }
        val bytes = pcm(id).length()
        require(bytes >= RecordingPolicy.BYTES_PER_SECOND / 4) { "Запишите хотя бы четверть секунды" }
        dao.update(row.copy(status = "encoding", pcmBytes = bytes, error = null, errorCode = null))
        try {
            schedule(id)
        } catch (error: InterruptedException) {
            Thread.currentThread().interrupt()
            throw error
        } catch (_: Exception) {
            database.runInTransaction {
                val current = dao.recording(id)
                if (current?.status == "encoding") {
                    dao.update(current.copy(status = "paused", error = "Не удалось поставить запись в очередь. Черновик сохранён; нажмите «Завершить» ещё раз."))
                }
            }
        }
    }

    fun enqueue(id: String): Operation {
        val data = workDataOf("id" to id)
        val encode = OneTimeWorkRequestBuilder<EncodeWorker>().setInputData(data).setBackoffCriteria(BackoffPolicy.EXPONENTIAL, 30, TimeUnit.SECONDS).build()
        val upload = OneTimeWorkRequestBuilder<UploadWorker>().setInputData(data).setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build()).setBackoffCriteria(BackoffPolicy.EXPONENTIAL, 30, TimeUnit.SECONDS).build()
        return WorkManager.getInstance(context).beginUniqueWork("recording-$id", ExistingWorkPolicy.KEEP, encode).then(upload).enqueue()
    }

    fun encode(id: String) {
        val row = dao.recording(id) ?: return
        if (row.serverAck || row.status !in setOf("encoding", "queued", "uploading", "processing")) return
        if (row.audioSha != null && mp3(id).exists()) return
        val input = pcm(id)
        require(input.length() in 2..RecordingPolicy.MAX_PCM_BYTES) { "Черновик отсутствует или слишком большой" }
        checkSpace(input.length() / 4 + 8L * 1024 * 1024)
        val temporary = partialMp3(id)
        NativeAudio.encodeFile(input.absolutePath, temporary.absolutePath)
        require(temporary.length() in 1..RecordingPolicy.MAX_UPLOAD_BYTES) { "Размер MP3 вне допустимого диапазона" }
        Files.move(temporary.toPath(), mp3(id).toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
        syncDirectory(audioDirectory)
        val output = mp3(id)
        val audioSha = sha256(output)
        database.runInTransaction {
            val current = dao.recording(id)
            if (current != null && current.status == row.status && !current.serverAck) {
                dao.update(current.copy(status = "queued", audioSha = audioSha, audioBytes = output.length(), pcmBytes = input.length(), error = null, errorCode = null))
            }
        }
        input.delete()
    }

    fun uploadOrPoll(id: String): Boolean {
        var row = dao.recording(id) ?: return true
        if (row.status in setOf("paused", "recording", "ready")) return true
        val cfg = settings.load() ?: throw ApiException("SETTINGS", "Подключение не настроено", false)
        if (cfg.endpoint != row.endpoint) throw ApiException("IDENTITY_MISMATCH", "Запись относится к прежнему адресу сервера", false)
        val api = ApiClient(cfg)
        val info = api.get("/v1/info")
        checkIdentity(row.serverId, row.databaseId, info)
        if (row.databaseId.isEmpty() && info.optNullable("database_id") != null) {
            row = row.copy(databaseId = info.getString("database_id")); dao.update(row)
        }
        val response = if (!row.serverAck) {
            if (row.kind == "task") {
                TaskCategory.requireValid(row.category)
                if (row.category != TaskCategory.ACTIVE) {
                    val categories = info.optJSONObject("capabilities")?.optJSONArray("recording_task_categories")
                    val supported = categories != null && (0 until categories.length()).any { categories.optString(it) == row.category }
                    if (!supported) throw ApiException("CATEGORY_UNSUPPORTED", "Сервер не поддерживает выбранную категорию. Обновите сервер и повторите отправку. Запись сохранена.", false)
                }
            }
            val audio = mp3(id)
            require(audio.exists() && audio.length() == row.audioBytes && sha256(audio) == row.audioSha) { "Локальная MP3 повреждена. Исходная запись не будет подменена." }
            dao.update(row.copy(status = "uploading", error = null, errorCode = null))
            val supportsDiary = info.optJSONObject("capabilities")?.optBoolean("diary_types") == true
            // An upgraded installation may have lost the ACK before this field existed.
            // Recover that UUID before choosing a new wire representation.
            val recovered = if (row.kind == "diary" && row.diaryMetadataSent == null) {
                try { api.get("/v1/recordings/$id") }
                catch (error: ApiException) { if (error.httpStatus == 404) null else throw error }
            } else null
            if (row.kind == "diary" && row.diaryType != "diary" && !supportsDiary && recovered == null)
                throw ApiException("DIARY_TYPE_UNSUPPORTED", "Сервер не поддерживает выбранный тип дневника. Обновите сервер; запись сохранена.", false)
            if (row.kind == "diary" && row.diaryMetadataSent == null) {
                val metadata = recovered?.getJSONObject("recording")?.let {
                    !(row.diaryType == "diary" && it.optNullable("diary_date") == null &&
                        it.optNullable("diary_type") in listOf(null, "diary"))
                } ?: supportsDiary
                row = row.copy(diaryMetadataSent = metadata)
                dao.update(row) // Durable before PUT, including a lost response/restart.
            }
            recovered ?: api.upload(row, audio, row.diaryMetadataSent == true)
        } else if (row.retryRequestId != null) {
            api.post("/v1/recordings/$id/retry", JSONObject().put("request_id", row.retryRequestId))
        } else api.get("/v1/recordings/$id")
        val record = response.getJSONObject("recording")
        require(record.getString("id") == id && record.getString("audio_sha256") == row.audioSha && record.getLong("audio_bytes") == row.audioBytes) { "Подтверждение сервера не соответствует записи. Локальный файл сохранён." }
        require(record.getString("kind") == row.kind && record.optNullable("project_id") == row.projectId && Instant.parse(record.getString("created_at")) == Instant.parse(row.createdAt)) { "Метаданные подтверждения не совпадают" }
        val acknowledgedCategory = record.optNullable("category")
        val categoryMatches = if (row.kind == "task") acknowledgedCategory == row.category || (row.category == TaskCategory.ACTIVE && acknowledgedCategory == null) else acknowledgedCategory == null
        if (!categoryMatches) throw ApiException("CATEGORY_MISMATCH", "Категория в подтверждении сервера не совпадает. Локальный файл сохранён.", false)
        if (row.kind == "diary") {
            if (row.diaryMetadataSent == null) {
                row = row.copy(diaryMetadataSent = !(row.diaryType == "diary" &&
                    record.optNullable("diary_date") == null && record.optNullable("diary_type") in listOf(null, "diary")))
                dao.update(row)
            }
            val metadataSent = row.diaryMetadataSent == true
            val typeMatches = record.optNullable("diary_type") == row.diaryType || (!metadataSent && row.diaryType == "diary" && record.optNullable("diary_type") == null)
            val dateMatches = if (metadataSent) record.optNullable("diary_date") == row.diaryDate else record.optNullable("diary_date") == null
            if (!typeMatches || !dateMatches) throw ApiException("DIARY_METADATA_MISMATCH", "Тип или дата в подтверждении не совпадают. Локальный файл сохранён.", false)
        }
        val state = record.getString("state")
        require(state in setOf("accepted", "transcribing", "transcribed", "processing", "ready", "failed")) { "Неизвестное состояние записи" }
        val error = record.optJSONObject("error")
        database.runInTransaction {
            val current = dao.recording(id) ?: return@runInTransaction
            dao.update(current.copy(serverAck = true, status = when (state) { "ready" -> "ready"; "failed" -> "failed"; else -> "processing" }, serverState = state,
                taskId = record.optNullable("task_id"), transcript = record.optNullable("transcript"), resultText = record.optNullable("result_text"),
                error = error?.let { friendlyServerError(it.optString("code"), it.optString("message")) }, errorCode = error?.optString("code"), retryRequestId = null))
        }
        return state in setOf("ready", "failed")
    }

    fun retry(id: String) {
        val row = dao.recording(id) ?: return
        require(row.status == "failed") { "Запись уже находится в очереди" }
        val next = if (row.serverAck) row.copy(status = "processing", retryRequestId = row.retryRequestId ?: UUID.randomUUID().toString(), error = null, errorCode = null)
            else row.copy(status = if (row.audioSha == null) "encoding" else "queued", error = null, errorCode = null)
        dao.update(next); enqueue(id)
    }

    fun reselectProject(id: String, projectId: String) {
        val row = dao.recording(id) ?: return
        require(row.kind == "task" && !row.serverAck && row.status == "failed" && row.errorCode == "PROJECT_UNAVAILABLE") { "Проект можно менять только после явного отказа сервера до приёма записи" }
        val project = dao.projects().find { it.id == projectId } ?: throw IllegalArgumentException("Проект недоступен")
        dao.update(row.copy(projectId = project.id, projectName = project.name, error = null, errorCode = null, status = "queued")); enqueue(id)
    }

    fun clearSent(): Int {
        var count = 0
        dao.recordings().filter { RecordingPolicy.mayClear(it.serverAck, it.audioSha, it.audioBytes) }.forEach { row ->
            val file = mp3(row.id)
            if (file.exists() && !file.delete()) throw IllegalStateException("Не удалось удалить отправленный файл")
            partialMp3(row.id).delete(); pcm(row.id).delete()
            if (!row.localAudioDeleted) count++
            database.runInTransaction { dao.recording(row.id)?.let { dao.update(it.copy(localAudioDeleted = true)) } }
        }
        message.value = "Удалено локальных аудиофайлов: $count. Копии на сервере сохранены."
        return count
    }

    fun discardDraft(id: String) {
        val row = dao.recording(id) ?: return
        require(row.status == "paused" && RecordingService.activeId != id) { "Можно удалить только черновик на паузе" }
        if (pcm(id).exists()) check(pcm(id).delete()) { "Не удалось удалить черновик" }
        dao.delete(id)
    }

    fun checkSpace(minimum: Long) { require(StatFs(audioDirectory.absolutePath).availableBytes > minimum) { "Недостаточно места. Черновик сохранён." } }
    fun recordError(id: String, error: Exception, retryable: Boolean = false) {
        val row = dao.recording(id) ?: return
        dao.update(row.copy(status = if (retryable) (if (row.serverAck) "processing" else "queued") else "failed", error = safeMessage(error), errorCode = (error as? ApiException)?.code ?: "LOCAL_ERROR"))
    }
    private fun checkIdentity(serverId: String, databaseId: String, info: JSONObject) {
        if (info.optInt("api_version") != 1 || info.optString("server_id") != serverId || (databaseId.isNotBlank() && info.optNullable("database_id") != databaseId))
            throw ApiException("IDENTITY_MISMATCH", "Адрес ведёт к другому серверу или базе. Запись сохранена и не отправлена.", false)
    }
    companion object {
        fun validId(value: String): String = UUID.fromString(value).toString()
        fun sha256(file: File): String { val hash = MessageDigest.getInstance("SHA-256"); file.inputStream().use { input -> val buffer = ByteArray(65536); while (true) { val n = input.read(buffer); if (n < 0) break; hash.update(buffer, 0, n) } }; return hash.digest().joinToString("") { "%02x".format(it) } }
        fun safeMessage(error: Exception): String = when (error) {
            is javax.net.ssl.SSLException -> "Не удалось проверить сертификат HTTPS. Проверьте адрес и доверенный CA."
            is java.io.IOException -> if (error.message?.startsWith("Не удалось подготовить MP3") == true) error.message!! else "Не удалось прочитать файл или связаться с сервером. Запись сохранена."
            is org.json.JSONException -> "Сервер вернул неполный или некорректный ответ. Запись сохранена."
            else -> error.message?.take(250)?.takeIf { it.any { char -> char in 'А'..'я' || char == 'ё' || char == 'Ё' } } ?: "Не удалось выполнить действие. Данные сохранены; попробуйте ещё раз."
        }
        fun syncDirectory(directory: File) {
            val fd = android.system.Os.open(directory.absolutePath, android.system.OsConstants.O_RDONLY, 0)
            try {
                require(android.system.OsConstants.S_ISDIR(android.system.Os.fstat(fd).st_mode)) { "Ожидалась папка записей" }
                android.system.Os.fsync(fd)
            } finally { android.system.Os.close(fd) }
        }
    }
}
fun JSONObject.optNullable(key: String): String? = if (!has(key) || isNull(key)) null else getString(key)

class EncodeWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    override fun doWork(): Result {
        val id = inputData.getString("id") ?: return Result.failure()
        val repo = applicationContext.repository()
        return try { repo.encode(id); Result.success() } catch (error: Exception) { repo.recordError(id, error); Result.failure() }
    }
}
class UploadWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    override fun doWork(): Result {
        val id = inputData.getString("id") ?: return Result.failure()
        val repo = applicationContext.repository()
        return try { if (repo.uploadOrPoll(id)) Result.success() else Result.retry() } catch (error: Exception) {
            val transient = (error is java.io.IOException && error !is javax.net.ssl.SSLException) || (error is ApiException && error.retryable)
            repo.recordError(id, error, transient)
            if (transient) Result.retry() else Result.failure()
        }
    }
}
