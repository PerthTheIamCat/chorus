package com.chorus.mobile

import android.app.Application
import com.chorus.mobile.core.ChorusApiClient
import com.chorus.mobile.core.SseClient
import com.chorus.mobile.data.KeystorePairingStore
import com.chorus.mobile.data.NearbyMacs
import com.chorus.mobile.data.NsdNearbyMacs
import com.chorus.mobile.data.PairingStore

class ChorusApplication : Application() {
    lateinit var pairingStore: PairingStore
        private set
    lateinit var apiClient: ChorusApiClient
        private set
    lateinit var nearbyMacs: NearbyMacs
        private set
    lateinit var sseClient: SseClient
        private set

    override fun onCreate() {
        super.onCreate()
        pairingStore = KeystorePairingStore(this)
        apiClient = ChorusApiClient()
        sseClient = SseClient()
        nearbyMacs = NsdNearbyMacs(this)
    }
}
