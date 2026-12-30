package com.chorus.mobile.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class PairingLinkParserTest {

    @Test
    fun parsesPlainMockServerLink() {
        val result = PairingLinkParser.parse("chorus://pair?token=mock-pair&endpoint=http://127.0.0.1:47902")
        assertTrue(result is PairingLinkResult.Valid)
        val params = (result as PairingLinkResult.Valid).params
        assertEquals("mock-pair", params.token)
        assertEquals("http://127.0.0.1:47902", params.endpoint)
    }

    @Test
    fun parsesTheLinkOfARealMac() {
        val pin = "a".repeat(64)
        val result = PairingLinkParser.parse(
            "  chorus://pair?token=abc-123&endpoint=https%3A%2F%2F192.168.1.5%3A47832%23pin%3D$pin%26host%3DMac.local  "
        )
        val params = (result as PairingLinkResult.Valid).params
        assertEquals("abc-123", params.token)
        assertEquals("https://192.168.1.5:47832#pin=$pin&host=Mac.local", params.endpoint)
        assertEquals("https://mac.local:47832/", MacRoute.parse(params.endpoint)?.base.toString())
    }

    @Test
    fun refusesAMacItCannotTellApart() {
        for (bad in listOf("http://192.168.1.5:47832", "https://192.168.1.5:47832", "https://192.168.1.5:47832%23pin%3Dabc")) {
            assertTrue(bad, PairingLinkParser.parse("chorus://pair?token=t&endpoint=$bad") is PairingLinkResult.Invalid)
        }
    }

    @Test
    fun rejectsEmptyInput() {
        val result = PairingLinkParser.parse("   ")
        assertTrue(result is PairingLinkResult.Invalid)
    }

    @Test
    fun rejectsWrongSchemeOrHost() {
        assertTrue(PairingLinkParser.parse("https://example.com?token=a&endpoint=http://1.2.3.4") is PairingLinkResult.Invalid)
        assertTrue(PairingLinkParser.parse("chorus://other?token=a&endpoint=http://1.2.3.4") is PairingLinkResult.Invalid)
    }

    @Test
    fun rejectsMissingTokenOrEndpoint() {
        assertTrue(PairingLinkParser.parse("chorus://pair?endpoint=http://127.0.0.1:47900") is PairingLinkResult.Invalid)
        assertTrue(PairingLinkParser.parse("chorus://pair?token=mock-pair") is PairingLinkResult.Invalid)
    }

    @Test
    fun rejectsNonHttpEndpoint() {
        assertTrue(PairingLinkParser.parse("chorus://pair?token=mock-pair&endpoint=ftp://127.0.0.1") is PairingLinkResult.Invalid)
    }
}
