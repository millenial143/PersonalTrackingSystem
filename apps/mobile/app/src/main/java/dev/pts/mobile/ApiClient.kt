package dev.pts.mobile

import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.net.HttpURLConnection
import java.net.Proxy
import java.net.URL
import java.net.URLEncoder
import java.security.KeyStore
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import javax.net.ssl.*
import org.json.JSONObject

class ApiException(val code: String, message: String, val retryable: Boolean, val httpStatus: Int = 0) : Exception(message)

fun friendlyServerError(code: String, fallback: String? = null): String = when (code) {
    "EMPTY_TRANSCRIPT" -> "В записи не удалось распознать речь. Аудио сохранено на сервере."
    "PROJECT_UNAVAILABLE" -> "Проект недоступен или архивирован. До отправки можно выбрать другой проект."
    "MODEL_ERROR", "ASR_UNAVAILABLE" -> "Распознавание временно недоступно. Запись сохранена; обработку можно повторить."
    "LLM_UNAVAILABLE" -> "Обработка текста временно недоступна. Запись и расшифровка сохранены."
    "IDENTITY_MISMATCH", "DATABASE_MISMATCH" -> "Адрес ведёт к другому серверу или базе. Проверьте подключение."
    "TOO_LARGE", "LIMIT_EXCEEDED" -> "Запись или ответ сервера превышает допустимый размер."
    "INVALID_AUDIO" -> "Сервер не смог прочитать аудиозапись. Локальная копия сохранена."
    "RECORDING_MISMATCH", "IDEMPOTENCY_MISMATCH", "CONFLICT" -> "На сервере уже есть другая версия записи. Локальная копия сохранена."
    "UNAUTHORIZED" -> "Ключ устройства не принят или отозван"
    else -> fallback?.take(250)?.takeIf { it.any { char -> char in 'А'..'я' || char == 'ё' || char == 'Ё' } } ?: "Сервер не смог обработать запрос. Запись сохранена; попробуйте позже."
}

class ApiClient(private val settings: ConnectionSettings) {
    init { EndpointPolicy.normalize(settings.endpoint, debug = BuildConfig.DEBUG) }
    private val sockets: SSLSocketFactory? = if (settings.caPem.isBlank()) null else trust(settings.caPem)
    private fun trust(pem: String): SSLSocketFactory {
        require(pem.toByteArray().size <= 65536) { "Сертификат слишком большой" }
        val certificates = CertificateFactory.getInstance("X.509").generateCertificates(ByteArrayInputStream(pem.toByteArray()))
        require(certificates.isNotEmpty()) { "В PEM нет сертификата" }
        val custom = KeyStore.getInstance(KeyStore.getDefaultType()).apply { load(null); certificates.forEachIndexed { index, cert -> setCertificateEntry("ca$index", cert) } }
        fun manager(store: KeyStore?): X509TrustManager = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm()).apply { init(store) }.trustManagers.filterIsInstance<X509TrustManager>().single()
        val system = manager(null); val additional = manager(custom)
        val combined = object : X509TrustManager {
            override fun getAcceptedIssuers(): Array<X509Certificate> = system.acceptedIssuers + additional.acceptedIssuers
            override fun checkClientTrusted(chain: Array<X509Certificate>, authType: String) = system.checkClientTrusted(chain, authType)
            override fun checkServerTrusted(chain: Array<X509Certificate>, authType: String) {
                try { system.checkServerTrusted(chain, authType) } catch (_: java.security.cert.CertificateException) { additional.checkServerTrusted(chain, authType) }
            }
        }
        return SSLContext.getInstance("TLS").apply { init(null, arrayOf(combined), null) }.socketFactory
    }
    fun get(path: String): JSONObject = request("GET", path)
    fun post(path: String, body: JSONObject): JSONObject = request("POST", path, body)
    fun upload(row: RecordingRow, file: File, supportsDiary: Boolean = false): JSONObject {
        if (row.kind == "task") TaskCategory.requireValid(row.category)
        val query = "?kind=${row.kind}" + (row.projectId?.let { "&project_id=" + URLEncoder.encode(it, "UTF-8") } ?: "") +
            // Omitting active keeps old servers with strict query parsing compatible.
            (if (row.kind == "task" && row.category != TaskCategory.ACTIVE) "&category=" + row.category else "") +
            (if (row.kind == "diary" && supportsDiary) "&diary_type=" + URLEncoder.encode(row.diaryType, "UTF-8") + (row.diaryDate?.let { "&diary_date=$it" } ?: "") else "")
        return request("PUT", "/v1/recordings/${row.id}$query", audio = file, headers = mapOf("X-Audio-SHA256" to requireNotNull(row.audioSha), "X-Created-At" to row.createdAt))
    }
    private fun request(method: String, path: String, json: JSONObject? = null, audio: File? = null, headers: Map<String, String> = emptyMap()): JSONObject {
        require(path.startsWith("/v1/") && !path.contains(".."))
        val connection = URL(settings.endpoint + path).openConnection(Proxy.NO_PROXY) as HttpURLConnection
        try {
            connection.instanceFollowRedirects = false
            connection.connectTimeout = 15000
            connection.readTimeout = 60000
            connection.requestMethod = method
            connection.setRequestProperty("Authorization", "Bearer ${settings.token}")
            connection.setRequestProperty("Accept", "application/json")
            if (connection is HttpsURLConnection && sockets != null) connection.sslSocketFactory = sockets
            headers.forEach { (key, value) -> connection.setRequestProperty(key, value) }
            if (audio != null) {
                require(audio.length() in 1..RecordingPolicy.MAX_UPLOAD_BYTES) { "Запись пуста или превышает 128 МиБ" }
                connection.doOutput = true
                connection.setRequestProperty("Content-Type", "audio/mpeg")
                connection.setFixedLengthStreamingMode(audio.length())
                connection.outputStream.use { output -> audio.inputStream().use { it.copyTo(output, 65536) } }
            } else if (json != null) {
                val bytes = json.toString().toByteArray()
                connection.doOutput = true; connection.setRequestProperty("Content-Type", "application/json")
                connection.setFixedLengthStreamingMode(bytes.size)
                connection.outputStream.use { it.write(bytes) }
            }
            val status = connection.responseCode
            val stream = if (status in 200..299) connection.inputStream else connection.errorStream
            val bytes = ByteArrayOutputStream()
            stream?.use { input ->
                val buffer = ByteArray(16384)
                while (true) { val count = input.read(buffer); if (count < 0) break; if (bytes.size() + count > 8 * 1024 * 1024) throw ApiException("TOO_LARGE", "Ответ сервера слишком большой", false); bytes.write(buffer, 0, count) }
            }
            val body = try { JSONObject(bytes.toString("UTF-8")) } catch (_: Exception) { JSONObject() }
            if (status !in 200..299) {
                val error = body.optJSONObject("error")
                val code = error?.optString("code")?.takeIf { it.isNotBlank() } ?: "HTTP_$status"
                throw ApiException(code, when (status) {
                    401 -> "Ключ устройства не принят или отозван"
                    403 -> "Недостаточно прав у ключа устройства"
                    in 300..399 -> "Сервер перенаправляет запрос. Укажите конечный HTTPS-адрес"
                    else -> friendlyServerError(code, error?.optString("message"))
                }, error?.optBoolean("retryable") == true || status >= 500 || status == 429, status)
            }
            return body
        } finally { connection.disconnect() }
    }
}
