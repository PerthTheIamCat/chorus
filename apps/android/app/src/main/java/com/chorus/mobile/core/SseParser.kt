package com.chorus.mobile.core

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.isActive
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Request
import java.io.BufferedReader
import java.io.IOException
import java.io.InputStreamReader
import java.nio.charset.StandardCharsets
import java.util.concurrent.TimeUnit

data class RawSseFrame(
    val event: String,
    val data: String,
)

/**
 * Pure line-by-line SSE parser that requires no Android dependencies.
 */
class SseParser {
    private var currentEvent: String = "message"
    private val dataLines = mutableListOf<String>()

    /**
     * Feed one line (without trailing \r or \n). Returns a completed frame when a blank line
     * terminates the current SSE event block, or null otherwise.
     */
    fun feedLine(rawLine: String): RawSseFrame? {
        val line = rawLine.removeSuffix("\r")
        if (line.isEmpty()) {
            return dispatch()
        }
        // Keep-alive comments start with ':'
        if (line.startsWith(":")) {
            return null
        }

        val colonIndex = line.indexOf(':')
        val field: String
        val value: String
        if (colonIndex == -1) {
            field = line
            value = ""
        } else {
            field = line.substring(0, colonIndex)
            val afterColon = line.substring(colonIndex + 1)
            value = if (afterColon.startsWith(" ")) afterColon.substring(1) else afterColon
        }

        when (field) {
            "event" -> currentEvent = value
            "data" -> dataLines.add(value)
            // id / retry / unknown fields ignored per spec
        }
        return null
    }

    /**
     * Flush any buffered data at EOF (only if data lines were collected).
     */
    fun finish(): RawSseFrame? = dispatch()

    fun reset() {
        currentEvent = "message"
        dataLines.clear()
    }

    private fun dispatch(): RawSseFrame? {
        if (dataLines.isEmpty()) {
            currentEvent = "message"
            return null
        }
        val frame = RawSseFrame(
            event = currentEvent.ifBlank { "message" },
            data = dataLines.joinToString("\n"),
        )
        currentEvent = "message"
        dataLines.clear()
        return frame
    }

    companion object {
        fun decodeEvent(frame: RawSseFrame): SseEvent? {
            return try {
                when (frame.event) {
                    "session" -> {
                        val session = ChorusJson.decodeFromString<SessionSummary>(frame.data)
                        SseEvent.SessionUpdated(session)
                    }
                    "message" -> {
                        val payload = ChorusJson.decodeFromString<SseMessagePayload>(frame.data)
                        SseEvent.MessageAdded(payload.session, payload.message)
                    }
                    "live" -> {
                        val payload = ChorusJson.decodeFromString<SseLivePayload>(frame.data)
                        SseEvent.LiveReply(payload.session, payload.agent, payload.text)
                    }
                    "ask" -> {
                        val payload = ChorusJson.decodeFromString<SseAskPayload>(frame.data)
                        SseEvent.AskUpdated(payload.session, payload.ask)
                    }
                    else -> null
                }
            } catch (_: Exception) {
                // Unknown or malformed payloads are safely ignored without killing the stream.
                null
            }
        }
    }
}

sealed interface SseStreamSignal {
    data class Connected(val isReconnect: Boolean) : SseStreamSignal
    data class Event(val event: SseEvent) : SseStreamSignal
    data class Disconnected(val message: String) : SseStreamSignal
    data object Unauthorized : SseStreamSignal
}

class SseClient(
    private val httpClient: OkHttpClient = defaultSseHttpClient(),
) {
    companion object {
        const val READ_TIMEOUT_SECONDS = 25L
        private const val INITIAL_BACKOFF_MS = 1_000L
        private const val MAX_BACKOFF_MS = 30_000L

        fun defaultSseHttpClient(): OkHttpClient = OkHttpClient.Builder()
            .protocols(listOf(Protocol.HTTP_1_1))
            .connectTimeout(10, TimeUnit.SECONDS)
            .readTimeout(READ_TIMEOUT_SECONDS, TimeUnit.SECONDS)
            .writeTimeout(10, TimeUnit.SECONDS)
            .build()

        /**
         * Exponential backoff: 1s, 2s, 4s, 8s, 16s, 30s, 30s...
         */
        fun nextReconnectDelayMs(attempt: Int): Long {
            val safeAttempt = attempt.coerceAtLeast(0).coerceAtMost(10)
            val delay = INITIAL_BACKOFF_MS shl safeAttempt
            return delay.coerceAtMost(MAX_BACKOFF_MS)
        }
    }

    fun observeEvents(endpoint: String, authToken: String): Flow<SseStreamSignal> = flow {
        val route = MacRoutes.of(endpoint)
        if (route == null) {
            emit(SseStreamSignal.Disconnected("ที่อยู่ Mac ไม่ถูกต้อง"))
            return@flow
        }

        val client = route.client(httpClient)
        val url = route.base.newBuilder()
            .addPathSegment("api")
            .addPathSegment("mobile")
            .addPathSegment("v1")
            .addPathSegment("events")
            .build()

        var attempt = 0
        var hasConnectedBefore = false

        while (currentCoroutineContext().isActive) {
            val request = Request.Builder()
                .url(url)
                .header("Accept", "text/event-stream")
                .header("Authorization", "Bearer $authToken")
                .header("Cache-Control", "no-cache")
                .get()
                .build()

            val call = client.newCall(request)
            val cancelHandle = currentCoroutineContext()[Job]?.invokeOnCompletion {
                call.cancel()
            }
            try {
                call.execute().use { response ->
                    if (response.code == 401) {
                        emit(SseStreamSignal.Unauthorized)
                        return@flow
                    }
                    if (!response.isSuccessful) {
                        emit(SseStreamSignal.Disconnected("เชื่อมต่อสตรีมไม่สำเร็จ (${response.code})"))
                    } else {
                        val isReconnect = hasConnectedBefore
                        hasConnectedBefore = true
                        attempt = 0
                        emit(SseStreamSignal.Connected(isReconnect = isReconnect))

                        val body = response.body
                        if (body != null) {
                            val parser = SseParser()
                            BufferedReader(
                                InputStreamReader(body.byteStream(), StandardCharsets.UTF_8)
                            ).use { reader ->
                                while (currentCoroutineContext().isActive) {
                                    val line = reader.readLine() ?: break
                                    val frame = parser.feedLine(line)
                                    if (frame != null) {
                                        SseParser.decodeEvent(frame)?.let { event ->
                                            emit(SseStreamSignal.Event(event))
                                        }
                                    }
                                }
                                parser.finish()?.let { trailing ->
                                    SseParser.decodeEvent(trailing)?.let { event ->
                                        emit(SseStreamSignal.Event(event))
                                    }
                                }
                            }
                        }
                        if (currentCoroutineContext().isActive) {
                            emit(SseStreamSignal.Disconnected("การเชื่อมต่อขาดช่วง"))
                        }
                    }
                }
            } catch (e: CancellationException) {
                call.cancel()
                throw e
            } catch (_: IOException) {
                if (!currentCoroutineContext().isActive) break
                emit(SseStreamSignal.Disconnected("ติดต่อ Mac ไม่ได้"))
            } finally {
                cancelHandle?.dispose()
            }

            if (!currentCoroutineContext().isActive) break
            val backoff = nextReconnectDelayMs(attempt)
            attempt++
            delay(backoff)
        }
    }.flowOn(Dispatchers.IO)
}
