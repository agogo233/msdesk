// @author kongweiguang
package com.nndesk.mobile.service

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.io.File
import java.io.IOException
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * 基于 Android 硬件支持 `AndroidKeyStore` AES-256-GCM 的 32 字节 Vault 主密钥封装提供器。
 *
 * 设计原因：移动端 Ed25519 节点身份私钥与敏感会话凭据存储在 Rust `EncryptedSecretVault` 中，
 * 由本类使用硬件不可导出的对称包装密钥（KEK）对 32B 主密钥做 AES-GCM 认证加密落盘，严禁明文保存。
 */
class KeystoreMasterKeyProvider(
    filesDir: File,
    private val keyAlias: String = DEFAULT_KEYSTORE_ALIAS,
) {
    private val storageDir = File(filesDir, "security")
    private val wrappedKeyFile = File(storageDir, "wrapped_master_key.bin")
    private val lock = Any()

    /**
     * 读取并解封已保存的 32 字节主密钥；首次启动未初始化或密文损坏时返回 `null`。
     */
    fun loadMasterKey(): ByteArray? = synchronized(lock) {
        if (!wrappedKeyFile.exists()) return null
        return runCatching {
            val payload = wrappedKeyFile.readBytes()
            if (payload.size < 3) return null
            val version = payload[0].toInt() and 0xFF
            if (version != FORMAT_VERSION) return null
            val ivLen = payload[1].toInt() and 0xFF
            if (ivLen !in 12..16 || payload.size <= 2 + ivLen) return null

            val iv = payload.copyOfRange(2, 2 + ivLen)
            val cipherText = payload.copyOfRange(2 + ivLen, payload.size)
            val secretKey = loadExistingSecretKey() ?: return null

            val cipher = Cipher.getInstance(AES_GCM_TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, secretKey, GCMParameterSpec(GCM_TAG_BITS, iv))
            val plain = cipher.doFinal(cipherText)
            if (plain.size != EXPECTED_MASTER_KEY_BYTES) null else plain
        }.getOrNull()
    }

    /**
     * 使用 `AndroidKeyStore` AES-256-GCM 密钥封装并原子写入 32 字节主密钥。
     */
    fun storeMasterKey(key: ByteArray) = synchronized(lock) {
        require(key.size == EXPECTED_MASTER_KEY_BYTES) {
            "Vault 主密钥长度必须精确为 $EXPECTED_MASTER_KEY_BYTES 字节，实际为 ${key.size}"
        }
        if (!storageDir.exists() && !storageDir.mkdirs()) {
            throw IOException("无法创建安全密钥目录：${storageDir.absolutePath}")
        }

        val secretKey = getOrCreateSecretKey()
        val cipher = Cipher.getInstance(AES_GCM_TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, secretKey)
        val iv = cipher.iv
        val cipherText = cipher.doFinal(key)

        val out = ByteArray(2 + iv.size + cipherText.size)
        out[0] = FORMAT_VERSION.toByte()
        out[1] = iv.size.toByte()
        System.arraycopy(iv, 0, out, 2, iv.size)
        System.arraycopy(cipherText, 0, out, 2 + iv.size, cipherText.size)

        val tempFile = File(storageDir, "wrapped_master_key.bin.tmp")
        tempFile.writeBytes(out)
        if (wrappedKeyFile.exists() && !wrappedKeyFile.delete()) {
            throw IOException("无法替换旧封装主密钥文件")
        }
        if (!tempFile.renameTo(wrappedKeyFile)) {
            tempFile.copyTo(wrappedKeyFile, overwrite = true)
            tempFile.delete()
        }
    }

    /**
     * 删除本地封装主密钥文件及对应的 Keystore 包装密钥条目。
     */
    fun deleteMasterKey() = synchronized(lock) {
        if (wrappedKeyFile.exists()) {
            wrappedKeyFile.delete()
        }
        runCatching {
            val ks = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
            if (ks.containsAlias(keyAlias)) {
                ks.deleteEntry(keyAlias)
            }
        }
    }

    private fun loadExistingSecretKey(): SecretKey? {
        val ks = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        val entry = ks.getEntry(keyAlias, null) as? KeyStore.SecretKeyEntry
        return entry?.secretKey
    }

    private fun getOrCreateSecretKey(): SecretKey {
        loadExistingSecretKey()?.let { return it }
        val keyGenerator = KeyGenerator.getInstance(
            KeyProperties.KEY_ALGORITHM_AES,
            ANDROID_KEYSTORE,
        )
        val spec = KeyGenParameterSpec.Builder(
            keyAlias,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setRandomizedEncryptionRequired(true)
            .build()
        keyGenerator.init(spec)
        return keyGenerator.generateKey()
    }

    companion object {
        private const val ANDROID_KEYSTORE = "AndroidKeyStore"
        private const val DEFAULT_KEYSTORE_ALIAS = "com.nndesk.mobile.vault_master_kek_v1"
        private const val AES_GCM_TRANSFORMATION = "AES/GCM/NoPadding"
        private const val GCM_TAG_BITS = 128
        private const val FORMAT_VERSION = 1
        const val EXPECTED_MASTER_KEY_BYTES = 32
    }
}
