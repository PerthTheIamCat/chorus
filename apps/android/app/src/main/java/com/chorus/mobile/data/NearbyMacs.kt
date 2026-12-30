package com.chorus.mobile.data

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeoutOrNull
import java.net.Inet4Address
import kotlin.coroutines.resume

/** Macs on this network that take phones. */
interface NearbyMacs {
    /** Their names, for as long as it is collected. */
    fun names(): Flow<List<String>>

    /** `https://address:port` of that Mac right now, or null. */
    suspend fun address(name: String): String?
}

class NsdNearbyMacs(context: Context) : NearbyMacs {
    private companion object {
        const val SERVICE = "_chorus._tcp"
    }

    private val nsd = context.getSystemService(NsdManager::class.java)
    private val wifi = context.applicationContext.getSystemService(WifiManager::class.java)

    override fun names(): Flow<List<String>> = callbackFlow {
        val found = sortedSetOf<String>()
        fun tell() {
            trySend(synchronized(found) { found.toList() })
        }
        val listener = object : NsdManager.DiscoveryListener {
            override fun onServiceFound(info: NsdServiceInfo) {
                synchronized(found) { found.add(info.serviceName) }
                tell()
            }

            override fun onServiceLost(info: NsdServiceInfo) {
                synchronized(found) { found.remove(info.serviceName) }
                tell()
            }

            override fun onDiscoveryStarted(type: String) = Unit
            override fun onDiscoveryStopped(type: String) = Unit
            override fun onStartDiscoveryFailed(type: String, code: Int) {
                close()
            }

            override fun onStopDiscoveryFailed(type: String, code: Int) = Unit
        }
        // Some phones drop multicast unless an app holds this.
        val lock = wifi?.createMulticastLock("chorus.nearby")?.apply { setReferenceCounted(false) }
        try {
            lock?.acquire()
        } catch (_: SecurityException) {
        }
        nsd.discoverServices(SERVICE, NsdManager.PROTOCOL_DNS_SD, listener)
        awaitClose {
            try {
                nsd.stopServiceDiscovery(listener)
            } catch (_: IllegalArgumentException) {
                // It never started.
            }
            if (lock?.isHeld == true) lock.release()
        }
    }

    @Suppress("DEPRECATION") // The replacement needs Android 14.
    override suspend fun address(name: String): String? = withTimeoutOrNull(8_000) {
        suspendCancellableCoroutine { done ->
            val wanted = NsdServiceInfo().apply {
                serviceName = name
                serviceType = SERVICE
            }
            nsd.resolveService(wanted, object : NsdManager.ResolveListener {
                override fun onServiceResolved(info: NsdServiceInfo) {
                    val all = if (android.os.Build.VERSION.SDK_INT >= 34) info.hostAddresses else listOfNotNull(info.host)
                    // The Mac answers phones on its IPv4 address.
                    val ip = all.firstOrNull { it is Inet4Address }?.hostAddress
                    if (done.isActive) done.resume(ip?.let { "https://$it:${info.port}" })
                }

                override fun onResolveFailed(info: NsdServiceInfo, code: Int) {
                    if (done.isActive) done.resume(null)
                }
            })
        }
    }
}
