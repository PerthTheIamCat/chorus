package com.chorus.mobile.core

import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.serialization.encodeToString
import okhttp3.Call
import okhttp3.Callback
import okhttp3.HttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import java.io.IOException
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

sealed class ChorusApiException(
    message: String,
    cause: Throwable? = null,
) : Exception(message, cause) {
    class Unauthorized(message: String = "ยังไม่ได้เชื่อมกับเครื่องนี้") : ChorusApiException(message)
    class Conflict(message: String = "รายการนี้ถูกตอบไปแล้ว") : ChorusApiException(message)
    class ServerError(val statusCode: Int, message: String) : ChorusApiException(message)
    class Unreachable(cause: Throwable? = null, message: String = "ติดต่อ Mac ไม่ได้") :
        ChorusApiException(message, cause)
}

class ChorusApiClient(
    private val httpClient: OkHttpClient = defaultHttpClient(),
) {
    companion object {
        private val JSON_MEDIA_TYPE = "application/json; charset=utf-8".toMediaType()

        fun defaultHttpClient(): OkHttpClient = OkHttpClient.Builder()
            .protocols(listOf(Protocol.HTTP_1_1))
            .connectTimeout(10, TimeUnit.SECONDS)
            .readTimeout(20, TimeUnit.SECONDS)
            .writeTimeout(20, TimeUnit.SECONDS)
            .build()
    }

    suspend fun getHealth(endpoint: String): HealthResponse {
        val url = buildUrl(endpoint, listOf("health"))
        val request = Request.Builder()
            .url(url)
            .get()
            .build()
        return executeJson(endpoint, request)
    }

    suspend fun completePairing(
        endpoint: String,
        pairingToken: String,
        deviceName: String,
    ): PairingCompleteResponse {
        val url = buildUrl(endpoint, listOf("api", "pairing", "complete"))
        val payload = ChorusJson.encodeToString(
            PairingCompleteRequest(
                pairingToken = pairingToken,
                deviceName = deviceName,
            )
        )
        val request = Request.Builder()
            .url(url)
            .post(payload.toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return executeJson(endpoint, request)
    }

    suspend fun getSessions(endpoint: String, authToken: String): SessionsResponse {
        val url = buildUrl(endpoint, listOf("api", "mobile", "v1", "sessions"))
        val request = authorizedRequest(url, authToken).get().build()
        return executeJson(endpoint, request)
    }

    suspend fun getThread(
        endpoint: String,
        authToken: String,
        sessionId: String,
        before: Long? = null,
        limit: Int = 60,
    ): ThreadResponse {
        val query = buildMap {
            if (before != null) put("before", before.toString())
            put("limit", limit.toString())
        }
        val url = buildUrl(endpoint, listOf("api", "mobile", "v1", "sessions", sessionId), query)
        val request = authorizedRequest(url, authToken).get().build()
        return executeJson(endpoint, request)
    }

    suspend fun sendMessage(
        endpoint: String,
        authToken: String,
        sessionId: String,
        text: String,
        clientId: String,
    ): SendMessageResponse {
        val url = buildUrl(endpoint, listOf("api", "mobile", "v1", "sessions", sessionId, "messages"))
        val payload = ChorusJson.encodeToString(SendMessageRequest(text = text, clientId = clientId))
        val request = authorizedRequest(url, authToken)
            .post(payload.toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return executeJson(endpoint, request)
    }

    suspend fun stopSession(
        endpoint: String,
        authToken: String,
        sessionId: String,
    ): OkResponse {
        val url = buildUrl(endpoint, listOf("api", "mobile", "v1", "sessions", sessionId, "stop"))
        val request = authorizedRequest(url, authToken)
            .post(emptyJsonBody())
            .build()
        return executeJson(endpoint, request)
    }

    suspend fun answerAsk(
        endpoint: String,
        authToken: String,
        askId: String,
        answer: String,
    ): OkResponse {
        val url = buildUrl(endpoint, listOf("api", "mobile", "v1", "asks", askId))
        val payload = ChorusJson.encodeToString(AnswerAskRequest(answer = answer))
        val request = authorizedRequest(url, authToken)
            .post(payload.toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return executeJson(endpoint, request)
    }

    suspend fun getChanges(
        endpoint: String,
        authToken: String,
        sessionId: String,
    ): ChangesResponse {
        val url = buildUrl(endpoint, listOf("api", "mobile", "v1", "sessions", sessionId, "changes"))
        val request = authorizedRequest(url, authToken).get().build()
        return executeJson(endpoint, request)
    }

    suspend fun getFileDiff(
        endpoint: String,
        authToken: String,
        sessionId: String,
        path: String,
    ): FileDiffResponse {
        val url = buildUrl(
            endpoint = endpoint,
            segments = listOf("api", "mobile", "v1", "sessions", sessionId, "changes", "file"),
            query = mapOf("path" to path),
        )
        val request = authorizedRequest(url, authToken).get().build()
        return executeJson(endpoint, request)
    }

    private fun authorizedRequest(url: HttpUrl, authToken: String): Request.Builder {
        // Never send an Origin header; never log authToken.
        return Request.Builder()
            .url(url)
            .header("Authorization", "Bearer $authToken")
    }

    private fun emptyJsonBody(): RequestBody = "{}".toRequestBody(JSON_MEDIA_TYPE)

    private fun buildUrl(
        endpoint: String,
        segments: List<String>,
        query: Map<String, String> = emptyMap(),
    ): HttpUrl {
        val base = MacRoutes.of(endpoint)?.base
            ?: throw ChorusApiException.Unreachable(message = "ที่อยู่ Mac ไม่ถูกต้อง")
        val builder = base.newBuilder()
        for (segment in segments) {
            builder.addPathSegment(segment)
        }
        for ((key, value) in query) {
            builder.addQueryParameter(key, value)
        }
        return builder.build()
    }

    private suspend inline fun <reified T> executeJson(endpoint: String, request: Request): T {
        val (code, rawBody) = awaitCall(endpoint, request)
        if (code in 200..299) {
            return try {
                ChorusJson.decodeFromString<T>(rawBody)
            } catch (e: Exception) {
                throw ChorusApiException.ServerError(statusCode = code, message = "ข้อมูลจาก Mac ไม่ถูกต้อง")
            }
        }

        val serverMessage = extractErrorMessage(rawBody)
        when (code) {
            401 -> throw ChorusApiException.Unauthorized(serverMessage.ifBlank { "ยังไม่ได้เชื่อมกับเครื่องนี้" })
            409 -> throw ChorusApiException.Conflict(serverMessage.ifBlank { "รายการนี้ถูกตอบไปแล้ว" })
            else -> throw ChorusApiException.ServerError(
                statusCode = code,
                message = serverMessage.ifBlank { "เกิดข้อผิดพลาดจาก Mac (รหัส $code)" },
            )
        }
    }

    private fun extractErrorMessage(rawBody: String): String {
        if (rawBody.isBlank()) return ""
        return try {
            ChorusJson.decodeFromString<ApiErrorBody>(rawBody).error
        } catch (_: Exception) {
            ""
        }
    }

    /** Status and body. The body is read here, off the main thread: it can still be on its way. */
    private suspend fun awaitCall(endpoint: String, request: Request): Pair<Int, String> =
        suspendCancellableCoroutine { continuation ->
            val client = MacRoutes.of(endpoint)?.client(httpClient) ?: throw ChorusApiException.Unreachable()
            val call = client.newCall(request)
            continuation.invokeOnCancellation {
                call.cancel()
            }
            call.enqueue(object : Callback {
                override fun onFailure(call: Call, e: IOException) {
                    if (continuation.isActive) {
                        continuation.resumeWithException(ChorusApiException.Unreachable(e))
                    }
                }

                override fun onResponse(call: Call, response: Response) {
                    val reply = try {
                        response.use { it.code to it.body?.string().orEmpty() }
                    } catch (e: IOException) {
                        return onFailure(call, e)
                    }
                    if (continuation.isActive) {
                        continuation.resume(reply)
                    }
                }
            })
        }
}
