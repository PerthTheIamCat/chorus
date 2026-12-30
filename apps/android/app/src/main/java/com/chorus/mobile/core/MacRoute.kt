package com.chorus.mobile.core

import okhttp3.Dns
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.OkHttpClient
import java.net.InetAddress
import java.net.UnknownHostException
import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.util.concurrent.ConcurrentHashMap
import javax.net.ssl.SSLContext
import javax.net.ssl.X509TrustManager

/**
 * Where the Mac is: `https://address:port#pin=…&host=…`. What follows `#`
 * never leaves the phone: `pin` is the SHA-256 of the Mac's certificate, `host`
 * its name on the network, for when its address changes.
 */
class MacRoute private constructor(val url: HttpUrl, private val pin: String?, private val host: String?) {
    companion object {
        private val LOOPBACK = setOf("127.0.0.1", "localhost", "::1", "10.0.2.2")

        /** Null unless the Mac can be told apart: plain HTTP only on this device. */
        fun parse(endpoint: String): MacRoute? {
            val full = endpoint.trim().toHttpUrlOrNull() ?: return null
            if (full.encodedPath != "/" || full.encodedQuery != null || full.username.isNotEmpty() || full.password.isNotEmpty()) return null
            val extra = full.fragment.orEmpty().split('&').associate { it.substringBefore('=') to it.substringAfter('=', "") }
            val url = full.newBuilder().fragment(null).build()
            if (!url.isHttps) return if (url.host in LOOPBACK) MacRoute(url, null, null) else null
            val pin = extra["pin"].orEmpty().lowercase()
            if (!Regex("[0-9a-f]{64}").matches(pin)) return null
            return MacRoute(url, pin, extra["host"]?.takeIf { it.isNotBlank() })
        }
    }

    private val clients = ConcurrentHashMap<OkHttpClient, OkHttpClient>()

    /** [base], talking to this Mac and to nothing else. */
    fun client(base: OkHttpClient): OkHttpClient {
        val pin = pin ?: return base
        return clients.getOrPut(base) {
            val only = OnlyThisMac(pin)
            val tls = SSLContext.getInstance("TLS").apply { init(null, arrayOf(only), null) }
            base.newBuilder()
                .sslSocketFactory(tls.socketFactory, only)
                // The certificate itself was checked; the address may be any.
                .hostnameVerifier { _, _ -> true }
                .followRedirects(false)
                .dns(if (host == null) Dns.SYSTEM else BothWays(host, url.host))
                .build()
        }
    }

    /** Named after the Mac when it has a name, so [BothWays] finds it either way. */
    val base: HttpUrl = if (host == null) url else url.newBuilder().host(host).build()

    /** The Mac's name as the network knows it now, then the address it had. */
    private class BothWays(private val host: String, private val address: String) : Dns {
        override fun lookup(hostname: String): List<InetAddress> {
            if (!hostname.equals(host, ignoreCase = true)) return Dns.SYSTEM.lookup(hostname)
            val known = InetAddress.getAllByName(address).toList()
            val named = try {
                Dns.SYSTEM.lookup(hostname)
            } catch (_: UnknownHostException) {
                emptyList()
            }
            return (named + known).distinct()
        }
    }

    private class OnlyThisMac(private val pin: String) : X509TrustManager {
        override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) {
            val leaf = chain?.firstOrNull() ?: throw CertificateException("no certificate")
            val hash = MessageDigest.getInstance("SHA-256").digest(leaf.encoded).joinToString("") { "%02x".format(it) }
            if (hash != pin) throw CertificateException("not the paired Mac")
        }

        override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?) =
            throw CertificateException("not a server")

        override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
    }
}

/** Routes by endpoint, so each keeps its connections. */
internal object MacRoutes {
    private val known = ConcurrentHashMap<String, MacRoute>()

    fun of(endpoint: String): MacRoute? =
        known[endpoint] ?: MacRoute.parse(endpoint)?.let { known.putIfAbsent(endpoint, it) ?: it }
}
