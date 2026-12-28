package dev.pts.mobile

import java.io.IOException
import java.net.ConnectException
import java.net.SocketTimeoutException
import java.net.UnknownHostException
import java.security.cert.CertificateException
import javax.net.ssl.SSLException

internal class ConnectionInputException(message: String) : IllegalArgumentException(message)

internal fun connectionProblem(error: Exception): String = when (error) {
    is ConnectionInputException -> error.message.orEmpty()
    is SSLException, is CertificateException -> "Не удалось проверить сертификат HTTPS. Проверьте адрес сервера и выберите его доверенный сертификат CA."
    is UnknownHostException -> "Сервер с таким именем не найден. Проверьте адрес и доступ к сети."
    is SocketTimeoutException -> "Сервер не ответил вовремя. Проверьте адрес, порт и доступ к сети, затем повторите."
    is ConnectException -> "Не удалось подключиться. Проверьте, запущен ли сервер и открыт ли указанный порт."
    is ApiException -> when (error.httpStatus) {
        401, 403 -> "Сервер отклонил ключ. Проверьте, что это действующий ключ роли mobile."
        in 300..399 -> "Сервер перенаправляет запрос. Укажите конечный HTTPS-адрес."
        else -> "Сервер не подтвердил подключение (HTTP ${error.httpStatus}). Проверьте настройки сервера и повторите."
    }
    is IOException -> "Не удалось связаться с сервером. Проверьте сеть и повторите."
    else -> "Не удалось настроить подключение. Проверьте адрес, ключ и версию сервера."
}
