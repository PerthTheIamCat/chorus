package com.chorus.mobile.core

import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader
import java.net.ServerSocket
import java.util.UUID

/**
 * End-to-end integration test against apps/mobile-mock/server.py.
 * If -Dchorus.mock.endpoint=http://127.0.0.1:47902 is passed, connects to that running server;
 * otherwise automatically starts apps/mobile-mock/server.py on an ephemeral local port.
 */
class MockServerIntegrationTest {

    private var process: Process? = null
    private lateinit var pairLink: String
    private val api = ChorusApiClient()
    private val sse = SseClient()

    @Before
    fun setUp() {
        val externalEndpoint = System.getProperty("chorus.mock.endpoint")?.trim().orEmpty()
        if (externalEndpoint.isNotEmpty()) {
            pairLink = "chorus://pair?token=mock-pair&endpoint=$externalEndpoint"
            return
        }

        val mockScript = locateMockServerScript()
        assumeTrue("apps/mobile-mock/server.py not found", mockScript != null)

        val port = ServerSocket(0).use { it.localPort }
        val proc = ProcessBuilder("python3", mockScript!!.absolutePath, port.toString())
            .redirectErrorStream(true)
            .start()
        process = proc

        val reader = BufferedReader(InputStreamReader(proc.inputStream))
        val firstLine = reader.readLine()
        assertNotNull("Mock server did not print pairing link", firstLine)
        pairLink = firstLine.trim()
    }

    /** The digits are the ones the Mac computes (knock.rs), and a yes pairs. */
    @Test
    fun pairsWithSixDigits() = runBlocking {
        assertEquals("541291", Knock.code("a".repeat(64), "1".repeat(64), "2".repeat(64)))
        val base = (PairingLinkParser.parse(pairLink) as PairingLinkResult.Valid).params.endpoint
        var digits = ""
        val config = withTimeout(10_000) { Knock(base).pair("Test") { digits = it } }
        assertEquals(6, digits.length)
        assertEquals("Mac จำลอง", api.getSessions(config.endpoint, config.authToken).machine)
    }

    @After
    fun tearDown() {
        process?.destroyForcibly()
        process = null
    }

    @Test
    fun fullFlowAgainstPythonMockServer() = runBlocking {
        // 1. Parse pairing link
        val parsed = PairingLinkParser.parse(pairLink) as PairingLinkResult.Valid
        val endpoint = parsed.params.endpoint

        // 2. Health check
        val health = api.getHealth(endpoint)
        assertEquals("ok", health.status)

        // 3. Invalid pairing token returns 400 with Thai error
        try {
            api.completePairing(endpoint, "wrong-token", "Pixel Test")
            fail("Expected ServerError for invalid token")
        } catch (e: ChorusApiException.ServerError) {
            assertEquals(400, e.statusCode)
            assertTrue(e.message!!.isNotBlank())
        }

        // 4. Valid pairing completes and returns auth_token
        val paired = api.completePairing(endpoint, parsed.params.token, "Pixel Test")
        assertTrue(paired.authToken.isNotBlank())
        val token = paired.authToken

        // 5. Unauthorized request with bad token returns 401
        try {
            api.getSessions(endpoint, "invalid-auth-token")
            fail("Expected Unauthorized")
        } catch (_: ChorusApiException.Unauthorized) {
            // expected
        }

        // 6. Sessions list + organizer puts waiting first
        val sessionsRes = api.getSessions(endpoint, token)
        assertEquals("Mac จำลอง", sessionsRes.machine)
        assertTrue(sessionsRes.sessions.size >= 3)
        val organized = SessionListOrganizer.organize(sessionsRes.sessions)
        assertEquals("shop", organized.first().project)
        assertEquals("shop-1", organized.first().sessions.first().id)

        // 7. Thread fetch + pagination with before=<seq>
        val threadPage1 = api.getThread(endpoint, token, "shop-1", limit = 60)
        assertTrue(threadPage1.more)
        assertEquals(60, threadPage1.messages.size)
        val oldestSeq = threadPage1.messages.first().seq
        val threadPage2 = api.getThread(endpoint, token, "shop-1", before = oldestSeq, limit = 60)
        assertTrue(threadPage2.messages.isNotEmpty())
        assertTrue(threadPage2.messages.last().seq < oldestSeq)
        assertFalse(threadPage2.more)

        // 8. Changes + file diff parsed cleanly
        val changes = api.getChanges(endpoint, token, "shop-1")
        assertEquals(2, changes.files.size)
        val diffRes = api.getFileDiff(endpoint, token, "shop-1", changes.files.first().path)
        val parsedDiff = DiffParser.parse(diffRes.diff)
        assertEquals(3, parsedDiff.addedCount)
        assertEquals(1, parsedDiff.removedCount)

        // 9. Answer ask + verify 409 Conflict on duplicate answer
        val askId = threadPage1.ask?.id
        if (askId != null) {
            val ok = api.answerAsk(endpoint, token, askId, "once")
            assertTrue(ok.ok)
            try {
                api.answerAsk(endpoint, token, askId, "once")
                fail("Expected 409 Conflict on already-answered ask")
            } catch (_: ChorusApiException.Conflict) {
                // expected
            }
        }

        // 10. SSE live stream + sendMessage idempotency + question ask + stop
        // server.py streams 10 chars per chunk ("ได้รับแล้ว: **ทดสอบสตรีม**..."), so wait
        // for progressive live updates until the echoed prompt appears in the stream.
        val receivedChunks = mutableListOf<String>()
        val liveEventDeferred = async {
            withTimeout(10_000L) {
                sse.observeEvents(endpoint, token).first { signal ->
                    val live = (signal as? SseStreamSignal.Event)?.event as? SseEvent.LiveReply
                    if (live != null && live.sessionId == "shop-2") {
                        receivedChunks.add(live.text)
                        live.text.contains("ทดสอบสตรีม")
                    } else {
                        false
                    }
                }
            }
        }
        delay(200)
        val clientId = UUID.randomUUID().toString()
        val send1 = api.sendMessage(endpoint, token, "shop-2", "ทดสอบสตรีม", clientId)
        val send2 = api.sendMessage(endpoint, token, "shop-2", "ทดสอบสตรีม", clientId)
        assertTrue(send1.accepted)
        assertTrue(send2.accepted)

        val liveSignal = liveEventDeferred.await() as SseStreamSignal.Event
        val liveReply = liveSignal.event as SseEvent.LiveReply
        assertTrue(liveReply.text.contains("ทดสอบสตรีม"))
        assertTrue("Expected multiple progressive live chunks", receivedChunks.size >= 2)
        assertTrue(receivedChunks.last().length > receivedChunks.first().length)

        val stopRes = api.stopSession(endpoint, token, "shop-2")
        assertTrue(stopRes.ok)

        // Trigger a question ask via mock server and confirm it arrives
        val questionDeferred = async {
            withTimeout(10_000L) {
                sse.observeEvents(endpoint, token).first { signal ->
                    signal is SseStreamSignal.Event &&
                        signal.event is SseEvent.AskUpdated &&
                        signal.event.sessionId == "blog-1" &&
                        signal.event.ask?.kind == "question"
                }
            }
        }
        delay(200)
        api.sendMessage(endpoint, token, "blog-1", "question", UUID.randomUUID().toString())
        val qSignal = questionDeferred.await() as SseStreamSignal.Event
        val qAsk = (qSignal.event as SseEvent.AskUpdated).ask!!
        assertEquals("question", qAsk.kind)
        assertTrue(qAsk.allowOther)
        assertTrue(qAsk.options.contains("Postgres"))
    }

    private fun locateMockServerScript(): File? {
        var dir: File? = File(System.getProperty("user.dir") ?: ".")
        repeat(6) {
            val candidate = File(dir, "apps/mobile-mock/server.py")
            if (candidate.isFile) return candidate
            dir = dir?.parentFile
        }
        return null
    }
}
