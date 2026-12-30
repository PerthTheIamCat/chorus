package com.chorus.mobile.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException
import java.security.MessageDigest
import java.security.SecureRandom
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import javax.net.ssl.SSLContext
import javax.net.ssl.X509TrustManager

/**
 * Pairing with six digits instead of a QR code: `docs/mobile/api.md`, and why
 * it is safe in `chorus-daemon/src/knock.rs`. [base] is where the Mac was found.
 */
class Knock(private val base: String, http: OkHttpClient = ChorusApiClient.defaultHttpClient()) {
    @Serializable
    private data class Hello(val id: String, val nonce: String)

    @Serializable
    private data class Reply(
        val status: String = "",
        val endpoint: String? = null,
        @SerialName("auth_token") val authToken: String = "",
        @SerialName("device_id") val deviceId: String = "",
        @SerialName("device_name") val deviceName: String = "",
    )

    companion object {
        private val JSON = "application/json; charset=utf-8".toMediaType()

        fun sha256(bytes: ByteArray): String =
            MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

        fun code(pin: String, number: String, nonce: String): String {
            val n = sha256("chorus-pair-1|$pin|$number|$nonce".toByteArray()).take(8).toLong(16)
            return (n % 1_000_000).toString().padStart(6, '0')
        }
    }

    private val mac = FirstMac()
    private val client = http.newBuilder()
        .sslSocketFactory(SSLContext.getInstance("TLS").apply { init(null, arrayOf(mac), null) }.socketFactory, mac)
        // Its name says nothing: the digits say whether it is the person's Mac.
        .hostnameVerifier { _, _ -> true }
        .followRedirects(false)
        .build()

    /** Returns once the person allowed it on the Mac. [show] gets the digits. */
    suspend fun pair(deviceName: String, show: (String) -> Unit): PairedConfig {
        val number = sha256(ByteArray(32).also { SecureRandom().nextBytes(it) })
        // Promised before the Mac's number is known, so neither side can aim.
        val hello: Hello = post("hello", mapOf("promise" to sha256(number.toByteArray()), "device_name" to deviceName))
        val pin = mac.pin.orEmpty()
        try {
            post<Reply>("open", mapOf("id" to hello.id, "number" to number))
            show(code(pin, number, hello.nonce))
            var failures = 0
            while (true) {
                delay(1000)
                val reply = try {
                    post<Reply>("wait", mapOf("id" to hello.id)).also { failures = 0 }
                } catch (e: ChorusApiException.Unreachable) {
                    if (++failures > 5) throw e
                    continue
                }
                if (reply.status != "allowed" || reply.authToken.isEmpty()) continue
                // The Mac also knows its name; believed only for the same certificate.
                val named = reply.endpoint?.takeIf { MacRoute.parse(it)?.pin == mac.pin }
                return PairedConfig(
                    endpoint = named ?: if (pin.isEmpty()) base else "$base#pin=$pin",
                    authToken = reply.authToken,
                    deviceId = reply.deviceId,
                    deviceName = reply.deviceName.ifBlank { deviceName },
                )
            }
        } catch (e: Exception) {
            // Take the question off the Mac's screen, also when this job is over.
            CoroutineScope(SupervisorJob() + Dispatchers.IO).launch {
                try {
                    post<Reply>("cancel", mapOf("id" to hello.id))
                } catch (_: Exception) {
                }
            }
            throw e
        }
    }

    private suspend inline fun <reified T> post(step: String, body: Map<String, String>): T {
        val request = Request.Builder().url("$base/api/pairing/$step")
            .post(ChorusJson.encodeToString(body).toRequestBody(JSON)).build()
        val (status, text) = withContext(Dispatchers.IO) {
            try {
                client.newCall(request).execute().use { it.code to it.body?.string().orEmpty() }
            } catch (e: IOException) {
                throw ChorusApiException.Unreachable(e)
            }
        }
        if (status in 200..299) {
            return try {
                ChorusJson.decodeFromString<T>(text)
            } catch (_: Exception) {
                throw ChorusApiException.ServerError(status, "ข้อมูลจาก Mac ไม่ถูกต้อง")
            }
        }
        // An older Chorus answers 401 to a call it does not know.
        if (status == 401 || status == 404) throw ChorusApiException.ServerError(status, "Chorus บน Mac เป็นรุ่นเก่า อัปเดตก่อน หรือใช้ QR")
        val why = try {
            ChorusJson.decodeFromString<ApiErrorBody>(text).error
        } catch (_: Exception) {
            ""
        }
        throw ChorusApiException.ServerError(status, why.ifBlank { "ติดต่อ Mac ไม่ได้" })
    }

    /** Whoever answered first, and nobody else after that. */
    private class FirstMac : X509TrustManager {
        @Volatile
        var pin: String? = null
            private set

        @Synchronized
        override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) {
            val leaf = chain?.firstOrNull() ?: throw CertificateException("no certificate")
            val hash = sha256(leaf.encoded)
            if ((pin ?: hash) != hash) throw CertificateException("another Mac answered")
            pin = hash
        }

        override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?) =
            throw CertificateException("not a server")

        override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
    }
}
