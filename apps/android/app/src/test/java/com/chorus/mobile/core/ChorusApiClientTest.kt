package com.chorus.mobile.core

import kotlinx.coroutines.flow.take
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Before
import org.junit.Test
import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.SocketException
import java.nio.charset.StandardCharsets
import java.util.concurrent.Executors

class ChorusApiClientTest {

    private lateinit var server: LocalHttpTestServer
    private lateinit var endpoint: String
    private val api = ChorusApiClient()
    private val sse = SseClient()

    @Volatile private var lastOriginHeader: String? = null
    @Volatile private var lastAuthHeader: String? = null
    @Volatile private var lastFileQuery: String? = null

    @Before
    fun setUp() {
        server = LocalHttpTestServer { req ->
            val path = req.rawTarget.substringBefore('?')
            val rawQuery = req.rawTarget.substringAfter('?', "")
            when {
                path == "/health" -> {
                    lastOriginHeader = req.header("origin")
                    lastAuthHeader = req.header("authorization")
                    TestHttpResponse(
                        statusCode = 200,
                        contentType = "application/json",
                        body = """{"status":"ok","version":"0.2.0","extra":"ignored"}""",
                    )
                }
                path.startsWith("/api/mobile/v1/sessions") -> {
                    lastOriginHeader = req.header("origin")
                    lastAuthHeader = req.header("authorization")
                    if (lastAuthHeader != "Bearer secret-tok") {
                        TestHttpResponse(
                            statusCode = 401,
                            contentType = "application/json",
                            body = """{"error":"ยังไม่ได้เชื่อมกับเครื่องนี้"}""",
                        )
                    } else if (path.endsWith("/changes/file")) {
                        lastFileQuery = rawQuery
                        TestHttpResponse(
                            statusCode = 200,
                            contentType = "application/json",
                            body = """{"path":"src/cart.ts","diff":"--- a/src/cart.ts\n+++ b/src/cart.ts\n@@ -1 +1 @@\n-a\n+b\n"}""",
                        )
                    } else {
                        TestHttpResponse(
                            statusCode = 200,
                            contentType = "application/json",
                            body = """{"machine":"Test Mac","sessions":[{"id":"s1","project":"shop","title":"งาน","agent":"codex","status":"custom_status","updated_at":123,"preview":"hi","future_field":99}]}""",
                        )
                    }
                }
                path == "/api/mobile/v1/asks/a1" -> {
                    TestHttpResponse(
                        statusCode = 409,
                        contentType = "application/json",
                        body = """{"error":"ตอบไปแล้ว"}""",
                    )
                }
                path == "/api/mobile/v1/events" -> {
                    if (req.header("authorization") != "Bearer secret-tok") {
                        TestHttpResponse(
                            statusCode = 401,
                            contentType = "application/json",
                            body = """{"error":"unauthorized"}""",
                        )
                    } else {
                        val payload = ": keepalive\n\n" +
                            "event: live\n" +
                            """data: {"session":"s1","agent":"codex","text":"สวัสดี"}""" +
                            "\n\n"
                        TestHttpResponse(
                            statusCode = 200,
                            contentType = "text/event-stream",
                            body = payload,
                        )
                    }
                }
                else -> TestHttpResponse(404, "application/json", """{"error":"not found"}""")
            }
        }
        server.start()
        endpoint = "http://127.0.0.1:${server.port}"
    }

    @After
    fun tearDown() {
        server.stop()
    }

    @Test
    fun healthSendsNoAuthAndNoOriginAndIgnoresUnknownFields() = runBlocking {
        val health = api.getHealth(endpoint)
        assertEquals("ok", health.status)
        assertEquals("0.2.0", health.version)
        assertNull(lastOriginHeader)
        assertNull(lastAuthHeader)
    }

    @Test
    fun sessionsSendsBearerTokenAndPreservesUnknownStatus() = runBlocking {
        val res = api.getSessions(endpoint, "secret-tok")
        assertEquals("Bearer secret-tok", lastAuthHeader)
        assertNull(lastOriginHeader)
        assertEquals("Test Mac", res.machine)
        assertEquals("custom_status", res.sessions.single().status)
    }

    @Test
    fun unauthorizedThrowsUnauthorizedException() = runBlocking {
        try {
            api.getSessions(endpoint, "wrong-tok")
            fail("Expected Unauthorized")
        } catch (e: ChorusApiException.Unauthorized) {
            assertEquals("ยังไม่ได้เชื่อมกับเครื่องนี้", e.message)
        }
    }

    @Test
    fun aReplyCutOffMidwayIsUnreachable() = runBlocking {
        ServerSocket(0, 1, InetAddress.getByName("127.0.0.1")).use { half ->
            Thread {
                half.accept().use {
                    it.getInputStream().read(ByteArray(4096))
                    it.getOutputStream().write("HTTP/1.1 200 OK\r\nContent-Length: 90\r\n\r\n{".toByteArray())
                }
            }.start()
            try {
                api.getSessions("http://127.0.0.1:${half.localPort}", "secret-tok")
                fail("half a reply was taken for a whole one")
            } catch (_: ChorusApiException.Unreachable) {
            }
        }
    }

    @Test
    fun askConflictThrowsConflictException() = runBlocking {
        try {
            api.answerAsk(endpoint, "secret-tok", "a1", "once")
            fail("Expected Conflict")
        } catch (e: ChorusApiException.Conflict) {
            assertEquals("ตอบไปแล้ว", e.message)
        }
    }

    @Test
    fun fileDiffEncodesPathQueryParameter() = runBlocking {
        val res = api.getFileDiff(endpoint, "secret-tok", "s1", "src/cart.ts")
        assertEquals("path=src%2Fcart.ts", lastFileQuery)
        assertEquals("src/cart.ts", res.path)
        assertTrue(res.diff.contains("+b"))
    }

    @Test
    fun sseClientReceivesEventsAndDetectsUnauthorized() = runBlocking {
        val signals = sse.observeEvents(endpoint, "secret-tok").take(2).toList()
        assertTrue(signals[0] is SseStreamSignal.Connected)
        val live = (signals[1] as SseStreamSignal.Event).event as SseEvent.LiveReply
        assertEquals("s1", live.sessionId)
        assertEquals("สวัสดี", live.text)

        val unauth = sse.observeEvents(endpoint, "bad").take(1).toList()
        assertEquals(SseStreamSignal.Unauthorized, unauth.single())
    }
}

private data class TestHttpRequest(
    val method: String,
    val rawTarget: String,
    val headers: Map<String, String>,
) {
    fun header(name: String): String? = headers[name.lowercase()]
}

private data class TestHttpResponse(
    val statusCode: Int,
    val contentType: String,
    val body: String,
)

private class LocalHttpTestServer(
    private val handler: (TestHttpRequest) -> TestHttpResponse,
) {
    private val serverSocket = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
    private val executor = Executors.newCachedThreadPool()
    @Volatile private var running = false

    val port: Int get() = serverSocket.localPort

    fun start() {
        running = true
        executor.execute {
            while (running) {
                val socket = try {
                    serverSocket.accept()
                } catch (_: SocketException) {
                    break
                } catch (_: Exception) {
                    if (!running) break else continue
                }
                executor.execute { handle(socket) }
            }
        }
    }

    fun stop() {
        running = false
        try {
            serverSocket.close()
        } catch (_: Exception) {
        }
        executor.shutdownNow()
    }

    private fun handle(socket: Socket) {
        socket.use { s ->
            val reader = BufferedReader(InputStreamReader(s.getInputStream(), StandardCharsets.UTF_8))
            val requestLine = reader.readLine() ?: return
            val parts = requestLine.split(" ")
            if (parts.size < 2) return
            val method = parts[0]
            val target = parts[1]

            val headers = LinkedHashMap<String, String>()
            while (true) {
                val line = reader.readLine() ?: break
                if (line.isEmpty()) break
                val colon = line.indexOf(':')
                if (colon > 0) {
                    headers[line.substring(0, colon).trim().lowercase()] =
                        line.substring(colon + 1).trim()
                }
            }

            val contentLength = headers["content-length"]?.toIntOrNull() ?: 0
            if (contentLength > 0) {
                val buf = CharArray(contentLength)
                var read = 0
                while (read < contentLength) {
                    val n = reader.read(buf, read, contentLength - read)
                    if (n <= 0) break
                    read += n
                }
            }

            val res = handler(TestHttpRequest(method, target, headers))
            val bodyBytes = res.body.toByteArray(StandardCharsets.UTF_8)
            val reason = when (res.statusCode) {
                200 -> "OK"
                401 -> "Unauthorized"
                409 -> "Conflict"
                else -> "Error"
            }
            val head = buildString {
                append("HTTP/1.1 ${res.statusCode} $reason\r\n")
                append("Content-Type: ${res.contentType}\r\n")
                append("Content-Length: ${bodyBytes.size}\r\n")
                append("Connection: close\r\n")
                append("\r\n")
            }.toByteArray(StandardCharsets.ISO_8859_1)

            val out = s.getOutputStream()
            out.write(head)
            out.write(bodyBytes)
            out.flush()
        }
    }
}
