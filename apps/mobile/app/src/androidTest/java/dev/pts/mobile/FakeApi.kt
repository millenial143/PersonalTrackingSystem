package dev.pts.mobile

import java.io.Closeable
import java.net.ServerSocket
import java.security.MessageDigest
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import org.json.JSONArray
import org.json.JSONObject

class FakeApi : Closeable {
    val server = ServerSocket(0, 10, java.net.InetAddress.getByName("127.0.0.1"))
    val endpoint = "http://127.0.0.1:${server.localPort}"
    val serverId = "11111111-1111-4111-8111-111111111111"
    val databaseId = "22222222-2222-4222-8222-222222222222"
    val projectId = "33333333-3333-4333-8333-333333333333"
    val token = "mobile-instrumentation-only"
    val records = ConcurrentHashMap<String, JSONObject>()
    val uploadRoutes = java.util.concurrent.CopyOnWriteArrayList<String>()
    @Volatile var diarySupport = false
    @Volatile var uploads = 0
    @Volatile var rejectProject = false
    @Volatile var rejectToken = false
    @Volatile var loseFirstUploadResponse = false
    @Volatile var corruptAckField: String? = null
    @Volatile var identity = serverId
    @Volatile var reportedDatabaseId = databaseId
    @Volatile var categorySupport = true
    @Volatile var omitAckCategory = false
    @Volatile var ackCategory: String? = null
    @Volatile var infoRequests = 0
    private val executor = Executors.newSingleThreadExecutor()
    init { executor.execute { while (!server.isClosed) { try { server.accept().use { socket ->
        socket.soTimeout = 10000
        val input = socket.getInputStream().buffered()
        fun line(): String { val bytes = ArrayList<Byte>(); while (true) { val value = input.read(); if (value < 0 || value == 10) break; if (value != 13) bytes.add(value.toByte()) }; return bytes.toByteArray().toString(Charsets.UTF_8) }
        val request = line().split(" ")
        if (request.size < 2) return@use
        val headers = mutableMapOf<String, String>()
        while (true) { val value = line(); if (value.isEmpty()) break; val at = value.indexOf(':'); if (at >= 0) headers[value.substring(0, at).lowercase()] = value.substring(at + 1).trim() }
        var remaining = headers["content-length"]?.toIntOrNull() ?: 0
        val body = java.io.ByteArrayOutputStream(); val buffer = ByteArray(4096)
        while (remaining > 0) { val count = input.read(buffer, 0, minOf(buffer.size, remaining)); if (count < 0) break; body.write(buffer, 0, count); remaining -= count }
        var status = 200
        val path = request[1].substringBefore('?')
        val result: JSONObject = if (headers["authorization"] != "Bearer $token" || rejectToken) { status = 401; error("UNAUTHORIZED") }
        else when {
            path == "/v1/info" -> {
                infoRequests++
                JSONObject().put("api_version", 1).put("server_id", identity).put("database_id", reportedDatabaseId).apply {
                    put("capabilities", JSONObject().put("diary_types", diarySupport).apply { if (categorySupport) put("recording_task_categories", JSONArray(TaskCategory.values)) })
                }
            }
            path == "/v1/diary/types" -> JSONObject().put("types", JSONArray().put(JSONObject().put("id", "diary").put("name", "Дневник")).put(JSONObject().put("id", "custom").put("name", "Своя запись")))
            path == "/v1/projects" -> JSONObject().put("database_id", databaseId).put("projects", JSONArray().put(JSONObject().put("id", projectId).put("name", "Мой проект").put("description", "").put("parent_project_id", JSONObject.NULL)))
            request[0] == "PUT" && path.startsWith("/v1/recordings/") -> {
                uploadRoutes.add(request[1])
                val id = path.substringAfterLast('/')
                if (rejectProject) { status = 422; error("PROJECT_UNAVAILABLE") }
                else {
                    val hash = MessageDigest.getInstance("SHA-256").digest(body.toByteArray()).joinToString("") { "%02x".format(it) }
                    check(hash == headers["x-audio-sha256"])
                    val query = request[1].substringAfter('?', "").split('&').map { it.split('=', limit = 2) }.filter { it.size == 2 }.associate { it[0] to it[1] }
                    check(query["kind"] != "diary" || "category" !in query)
                    val record = records.getOrPut(id) { uploads++; JSONObject().put("id", id).put("kind", query["kind"]).put("project_id", query["project_id"] ?: JSONObject.NULL).put("category", if (query["kind"] == "task") query["category"] ?: TaskCategory.ACTIVE else JSONObject.NULL).put("diary_type", if (query["kind"] == "diary" && diarySupport) query["diary_type"] ?: "diary" else JSONObject.NULL).put("diary_date", query["diary_date"] ?: JSONObject.NULL).put("state", "accepted").put("audio_sha256", hash).put("audio_bytes", body.size()).put("created_at", headers["x-created-at"]).put("transcript", JSONObject.NULL).put("result_text", JSONObject.NULL).put("task_id", JSONObject.NULL).put("error", JSONObject.NULL) }
                    if (loseFirstUploadResponse) { loseFirstUploadResponse = false; return@use }
                    val acknowledged = JSONObject(record.toString())
                    if (omitAckCategory) acknowledged.remove("category")
                    ackCategory?.let { acknowledged.put("category", it) }
                    when (corruptAckField) {
                        "diary_type" -> acknowledged.put("diary_type", "wrong")
                        "diary_date" -> acknowledged.put("diary_date", "2000-01-01")
                        "id" -> acknowledged.put("id", serverId)
                        "audio_sha256" -> acknowledged.put("audio_sha256", "0".repeat(64))
                        "audio_bytes" -> acknowledged.put("audio_bytes", body.size() + 1)
                    }
                    JSONObject().put("recording", acknowledged)
                }
            }
            path.startsWith("/v1/recordings/") -> {
                val id = path.removeSuffix("/retry").substringAfterLast('/')
                val record = records[id]
                if (record == null) { status = 404; error("NOT_FOUND") }
                else JSONObject().put("recording", JSONObject(record.toString()).put("state", "ready").put("transcript", "Синтетическая запись").put("result_text", "[МОК] Тестовая задача"))
            }
            else -> { status = 404; error("NOT_FOUND") }
        }
        val bytes = result.toString().toByteArray()
        socket.getOutputStream().apply { write("HTTP/1.1 $status OK\r\nContent-Type: application/json\r\nContent-Length: ${bytes.size}\r\nConnection: close\r\n\r\n".toByteArray()); write(bytes); flush() }
    } } catch (_: Exception) { if (server.isClosed) break } } } }
    private fun error(code: String) = JSONObject().put("error", JSONObject().put("code", code).put("message", "Тестовая ошибка").put("retryable", false))
    override fun close() { server.close(); executor.shutdownNow() }
}
