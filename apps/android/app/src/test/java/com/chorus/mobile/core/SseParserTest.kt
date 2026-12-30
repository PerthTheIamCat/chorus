package com.chorus.mobile.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SseParserTest {

    @Test
    fun ignoresKeepAliveCommentsAndParsesSessionEvent() {
        val parser = SseParser()
        assertNull(parser.feedLine(": keepalive"))
        assertNull(parser.feedLine(""))

        assertNull(parser.feedLine("event: session"))
        assertNull(
            parser.feedLine(
                """data: {"id":"shop-1","project":"shop","title":"แก้ตะกร้า","agent":"codex","status":"waiting","updated_at":1798600000000,"preview":"ขอรัน npm test","unknown_extra":true}"""
            )
        )
        val frame = parser.feedLine("")
        assertNotNull(frame)

        val event = SseParser.decodeEvent(frame!!)
        assertTrue(event is SseEvent.SessionUpdated)
        val updated = (event as SseEvent.SessionUpdated).session
        assertEquals("shop-1", updated.id)
        assertEquals("waiting", updated.status)
    }

    @Test
    fun parsesMessageLiveAndAskEventsIncludingNullAsk() {
        val parser = SseParser()

        // message event with CRLF
        assertNull(parser.feedLine("event: message\r"))
        assertNull(
            parser.feedLine(
                """data: {"session":"shop-1","message":{"seq":42,"kind":"agent","agent":"codex","text":"เสร็จแล้ว","at":1798600000100}}"""
            )
        )
        val msgEvent = SseParser.decodeEvent(parser.feedLine("")!!) as SseEvent.MessageAdded
        assertEquals("shop-1", msgEvent.sessionId)
        assertEquals(42L, msgEvent.message.seq)
        assertEquals("เสร็จแล้ว", msgEvent.message.text)

        // live event
        parser.feedLine("event: live")
        parser.feedLine("""data: {"session":"shop-1","agent":"codex","text":"กำลังคิด..."}""")
        val liveEvent = SseParser.decodeEvent(parser.feedLine("")!!) as SseEvent.LiveReply
        assertEquals("shop-1", liveEvent.sessionId)
        assertEquals("กำลังคิด...", liveEvent.text)

        // ask = null event
        parser.feedLine("event: ask")
        parser.feedLine("""data: {"session":"shop-1","ask":null}""")
        val askEvent = SseParser.decodeEvent(parser.feedLine("")!!) as SseEvent.AskUpdated
        assertEquals("shop-1", askEvent.sessionId)
        assertNull(askEvent.ask)
    }

    @Test
    fun concatenatesMultipleDataLinesAndIgnoresUnknownEvents() {
        val parser = SseParser()
        parser.feedLine("event: custom_future_event")
        parser.feedLine("data: line1")
        parser.feedLine("data: line2")
        val frame = parser.feedLine("")!!
        assertEquals("custom_future_event", frame.event)
        assertEquals("line1\nline2", frame.data)
        assertNull(SseParser.decodeEvent(frame))
    }

    @Test
    fun reconnectBackoffFollowsSpecSchedule() {
        assertEquals(1_000L, SseClient.nextReconnectDelayMs(0))
        assertEquals(2_000L, SseClient.nextReconnectDelayMs(1))
        assertEquals(4_000L, SseClient.nextReconnectDelayMs(2))
        assertEquals(8_000L, SseClient.nextReconnectDelayMs(3))
        assertEquals(16_000L, SseClient.nextReconnectDelayMs(4))
        assertEquals(30_000L, SseClient.nextReconnectDelayMs(5))
        assertEquals(30_000L, SseClient.nextReconnectDelayMs(9))
    }
}
