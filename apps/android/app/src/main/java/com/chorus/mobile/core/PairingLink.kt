package com.chorus.mobile.core

import java.net.URI
import java.net.URLDecoder
import java.nio.charset.StandardCharsets

data class PairingParams(
    val token: String,
    val endpoint: String,
)

sealed interface PairingLinkResult {
    data class Valid(val params: PairingParams) : PairingLinkResult
    data class Invalid(val messageThai: String) : PairingLinkResult
}

object PairingLinkParser {
    fun parse(rawInput: String): PairingLinkResult {
        val trimmed = rawInput.trim()
        if (trimmed.isEmpty()) {
            return PairingLinkResult.Invalid("กรุณาวางลิงก์ chorus://pair หรือสแกน QR")
        }

        val uri = try {
            URI(trimmed)
        } catch (_: Exception) {
            return PairingLinkResult.Invalid("รูปแบบลิงก์ไม่ถูกต้อง ต้องขึ้นต้นด้วย chorus://pair")
        }

        if (!"chorus".equals(uri.scheme, ignoreCase = true) ||
            !"pair".equals(uri.host, ignoreCase = true)
        ) {
            return PairingLinkResult.Invalid("ลิงก์ไม่ถูกต้อง ต้องเป็นลิงก์ chorus://pair")
        }

        val rawQuery = uri.rawQuery
        if (rawQuery.isNullOrBlank()) {
            return PairingLinkResult.Invalid("ลิงก์เชื่อมขาดรหัส token หรือที่อยู่ Mac")
        }

        val params = parseQuery(rawQuery)
        val token = params["token"]?.trim().orEmpty()
        val rawEndpoint = params["endpoint"]?.trim().orEmpty()

        if (token.isEmpty()) {
            return PairingLinkResult.Invalid("ไม่พบรหัสเชื่อมต่อ (token) ในลิงก์")
        }
        if (rawEndpoint.isEmpty()) {
            return PairingLinkResult.Invalid("ไม่พบที่อยู่ของ Mac (endpoint) ในลิงก์")
        }

        val normalizedEndpoint = normalizeEndpoint(rawEndpoint)
            ?: return PairingLinkResult.Invalid("ลิงก์นี้ใช้ไม่ได้ เปิด QR ใหม่บน Mac แล้วลองอีกครั้ง")

        return PairingLinkResult.Valid(
            PairingParams(
                token = token,
                endpoint = normalizedEndpoint,
            )
        )
    }

    fun normalizeEndpoint(rawEndpoint: String): String? {
        val trimmed = rawEndpoint.trim().trimEnd('/')
        return trimmed.takeIf { MacRoute.parse(it) != null }
    }

    private fun parseQuery(rawQuery: String): Map<String, String> {
        val map = LinkedHashMap<String, String>()
        for (pair in rawQuery.split('&')) {
            if (pair.isEmpty()) continue
            val idx = pair.indexOf('=')
            val rawKey = if (idx >= 0) pair.substring(0, idx) else pair
            val rawValue = if (idx >= 0) pair.substring(idx + 1) else ""
            val key = decodeComponent(rawKey)
            val value = decodeComponent(rawValue)
            map[key] = value
        }
        return map
    }

    private fun decodeComponent(value: String): String {
        return try {
            URLDecoder.decode(value, StandardCharsets.UTF_8.name())
        } catch (_: Exception) {
            value
        }
    }
}
