package com.chorus.mobile.data

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import com.chorus.mobile.core.PairedConfig
import java.nio.charset.StandardCharsets
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

interface PairingStore {
    fun load(): PairedConfig?
    fun save(config: PairedConfig)
    fun updateMachineName(machineName: String)
    fun clear()
}

/**
 * Encrypts the auth token with an AES-256-GCM key stored in AndroidKeyStore and saves
 * ciphertext + IV alongside non-secret pairing metadata in private SharedPreferences.
 * Never logs the token.
 */
class KeystorePairingStore(context: Context) : PairingStore {
    private val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    override fun load(): PairedConfig? {
        val endpoint = prefs.getString(KEY_ENDPOINT, null) ?: return null
        val deviceId = prefs.getString(KEY_DEVICE_ID, null) ?: return null
        val deviceName = prefs.getString(KEY_DEVICE_NAME, "").orEmpty()
        val machineName = prefs.getString(KEY_MACHINE_NAME, "").orEmpty()
        val encryptedToken = prefs.getString(KEY_TOKEN_CIPHERTEXT, null) ?: return null
        val iv = prefs.getString(KEY_TOKEN_IV, null) ?: return null

        val authToken = decrypt(encryptedToken, iv) ?: return null
        if (authToken.isBlank()) return null

        return PairedConfig(
            endpoint = endpoint,
            authToken = authToken,
            deviceId = deviceId,
            deviceName = deviceName,
            machineName = machineName,
        )
    }

    override fun save(config: PairedConfig) {
        val (ciphertextB64, ivB64) = encrypt(config.authToken)
        prefs.edit()
            .putString(KEY_ENDPOINT, config.endpoint)
            .putString(KEY_DEVICE_ID, config.deviceId)
            .putString(KEY_DEVICE_NAME, config.deviceName)
            .putString(KEY_MACHINE_NAME, config.machineName)
            .putString(KEY_TOKEN_CIPHERTEXT, ciphertextB64)
            .putString(KEY_TOKEN_IV, ivB64)
            .apply()
    }

    override fun updateMachineName(machineName: String) {
        if (machineName.isNotBlank()) {
            prefs.edit().putString(KEY_MACHINE_NAME, machineName).apply()
        }
    }

    override fun clear() {
        prefs.edit().clear().apply()
    }

    private fun getOrCreateSecretKey(): SecretKey {
        val keyStore = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        val existing = keyStore.getKey(KEY_ALIAS, null) as? SecretKey
        if (existing != null) return existing

        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        val spec = KeyGenParameterSpec.Builder(
            KEY_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        generator.init(spec)
        return generator.generateKey()
    }

    private fun encrypt(plainText: String): Pair<String, String> {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, getOrCreateSecretKey())
        val encrypted = cipher.doFinal(plainText.toByteArray(StandardCharsets.UTF_8))
        val ciphertextB64 = Base64.encodeToString(encrypted, Base64.NO_WRAP)
        val ivB64 = Base64.encodeToString(cipher.iv, Base64.NO_WRAP)
        return ciphertextB64 to ivB64
    }

    private fun decrypt(ciphertextB64: String, ivB64: String): String? {
        return try {
            val keyStore = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
            val secretKey = keyStore.getKey(KEY_ALIAS, null) as? SecretKey ?: return null
            val ciphertext = Base64.decode(ciphertextB64, Base64.NO_WRAP)
            val iv = Base64.decode(ivB64, Base64.NO_WRAP)
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, secretKey, GCMParameterSpec(GCM_TAG_BITS, iv))
            String(cipher.doFinal(ciphertext), StandardCharsets.UTF_8)
        } catch (_: Exception) {
            null
        }
    }

    companion object {
        private const val ANDROID_KEYSTORE = "AndroidKeyStore"
        private const val KEY_ALIAS = "chorus_mobile_auth_token_aes_gcm"
        private const val TRANSFORMATION = "AES/GCM/NoPadding"
        private const val GCM_TAG_BITS = 128

        private const val PREFS_NAME = "chorus_mobile_pairing_prefs"
        private const val KEY_ENDPOINT = "endpoint"
        private const val KEY_DEVICE_ID = "device_id"
        private const val KEY_DEVICE_NAME = "device_name"
        private const val KEY_MACHINE_NAME = "machine_name"
        private const val KEY_TOKEN_CIPHERTEXT = "token_ct"
        private const val KEY_TOKEN_IV = "token_iv"
    }
}

class InMemoryPairingStore(initial: PairedConfig? = null) : PairingStore {
    private var config: PairedConfig? = initial

    override fun load(): PairedConfig? = config

    override fun save(config: PairedConfig) {
        this.config = config
    }

    override fun updateMachineName(machineName: String) {
        config = config?.copy(machineName = machineName)
    }

    override fun clear() {
        config = null
    }
}
