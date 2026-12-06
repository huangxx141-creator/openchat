package im.weiyi.android

import android.app.KeyguardManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyInfo
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import android.util.Base64
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import org.json.JSONObject
import java.io.File
import java.security.KeyStore
import java.security.SecureRandom
import java.util.Arrays
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.SecretKeyFactory
import javax.crypto.spec.GCMParameterSpec

/**
 * OpenChat AndroidKeyStore 密钥包裹与系统认证桥接。
 *
 * 安全红线：
 * 1. 启动与生成/解包密钥前必须校验 `KeyguardManager.isDeviceSecure`；
 *    无系统安全锁屏时返回 `DEVICE_NOT_SECURE` 明确阻断，绝不静默降级为弱保护。
 * 2. 优先使用 StrongBox 生成不可导出的 AES-256-GCM 包裹密钥；若设备不支持则降级至 TEE，
 *    并通过 `KeyInfo` 读取真实硬件级别（`strong_box` / `tee` / `software`）如实上报给 Flutter 与 Rust Core。
 * 3. 仅使用独立随机 32 字节数据密钥供 SQLCipher 加密，密文包裹文件保存在 `noBackupFilesDir`。
 * 4. 敏感认证通过 `BiometricPrompt` + `DEVICE_CREDENTIAL`（系统 PIN/图案/密码回退）完成，
 *    不把生物特征当作备份口令，也不由 Passkey 派生主密钥。
 */
class KeystoreBridge(
    private val activity: FragmentActivity
) : MethodChannel.MethodCallHandler {

    companion object {
        const val CHANNEL_NAME = "im.weiyi.android/keystore"
        private const val ANDROID_KEYSTORE = "AndroidKeyStore"
        private const val KEK_ALIAS = "im.weiyi.android.sqlcipher_kek.v1"
        private const val WRAPPED_KEY_FILENAME = "weiyi_wrapped_sqlcipher_key.json"
        private const val SQLCIPHER_KEY_BYTES = 32
        private const val GCM_TAG_BITS = 128
        private const val CIPHER_TRANSFORMATION = "AES/GCM/NoPadding"
    }

    private val appContext: Context = activity.applicationContext
    private val secureRandom = SecureRandom()
    private external fun nativeOpenCore(path: String, key: ByteArray, level: String): Long

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "checkSecurityStatus" -> {
                try {
                    result.success(buildSecurityStatusMap())
                } catch (e: Exception) {
                    result.error("KEYSTORE_STATUS_ERROR", e.message, null)
                }
            }

            "openDatabaseSession" -> {
                try {
                    if (!isDeviceSecure()) {
                        result.error(
                            "DEVICE_NOT_SECURE",
                            "设备未开启系统安全锁屏，OpenChat 拒绝静默降级为弱保护。",
                            null
                        )
                        return
                    }
                    result.success(openDatabaseSession())
                } catch (_: UnsatisfiedLinkError) {
                    result.error("NATIVE_CORE_MISSING", "原生核心缺失或版本不匹配", null)
                } catch (e: Exception) {
                    result.error("KEYSTORE_KEY_ERROR", e.message ?: "密钥库操作失败", null)
                }
            }

            "authenticateUser" -> {
                val reason = call.argument<String>("reason") ?: "验证身份以继续 OpenChat 敏感操作"
                authenticateUser(reason, result)
            }

            else -> result.notImplemented()
        }
    }

    fun isDeviceSecure(): Boolean {
        val keyguard = appContext.getSystemService(Context.KEYGUARD_SERVICE) as? KeyguardManager
        return keyguard?.isDeviceSecure == true
    }

    private fun buildSecurityStatusMap(): Map<String, Any?> {
        val secure = isDeviceSecure()
        if (!secure) {
            return mapOf(
                "is_device_secure" to false,
                "hardware_level" to "unavailable",
                "key_alias" to KEK_ALIAS,
                "detail" to "device_lock_screen_not_set"
            )
        }
        val keyStore = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        val existing = keyStore.getKey(KEK_ALIAS, null) as? SecretKey
        val level = if (existing != null) {
            inspectHardwareLevel(existing, requestedStrongBox = false)
        } else {
            predictSupportedLevel()
        }
        return mapOf(
            "is_device_secure" to true,
            "hardware_level" to level,
            "key_alias" to KEK_ALIAS,
            "detail" to "ready"
        )
    }

    private fun openDatabaseSession(): Map<String, Any?> {
        System.loadLibrary("weiyi_ffi")
        val dir = File(appContext.noBackupFilesDir, "weiyi_data")
        check(dir.isDirectory || dir.mkdirs()) { "无法打开核心数据目录" }
        val (kek, hardwareLevel) = getOrCreateMasterWrappingKey()
        val wrappedFile = File(appContext.noBackupFilesDir, WRAPPED_KEY_FILENAME)

        val rawKeyBytes: ByteArray = if (wrappedFile.exists()) {
            unwrapExistingKey(kek, wrappedFile)
        } else {
            val freshKey = ByteArray(SQLCIPHER_KEY_BYTES)
            secureRandom.nextBytes(freshKey)
            try {
                wrapAndPersistKey(kek, freshKey, hardwareLevel, wrappedFile)
                freshKey.copyOf()
            } finally {
                Arrays.fill(freshKey, 0.toByte())
            }
        }

        val session = try {
            nativeOpenCore(File(dir, "weiyi.db").absolutePath, rawKeyBytes, hardwareLevel)
        } finally {
            Arrays.fill(rawKeyBytes, 0.toByte())
        }

        check(session != 0L) { "无法解锁本地数据库；未覆盖现有记录" }
        return mapOf(
            "native_handle" to session,
            "is_device_secure" to true,
            "hardware_level" to hardwareLevel,
            "key_alias" to KEK_ALIAS,
            "detail" to "wrapped_in_android_keystore"
        )
    }

    private fun getOrCreateMasterWrappingKey(): Pair<SecretKey, String> {
        val keyStore = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        val existing = keyStore.getKey(KEK_ALIAS, null) as? SecretKey
        if (existing != null) {
            val level = inspectHardwareLevel(existing, requestedStrongBox = false)
            return existing to level
        }

        val hasStrongBoxFeature = Build.VERSION.SDK_INT >= Build.VERSION_CODES.P &&
            appContext.packageManager.hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE)

        if (hasStrongBoxFeature) {
            try {
                val strongBoxKey = generateAesGcmKey(useStrongBox = true)
                val observedLevel = inspectHardwareLevel(strongBoxKey, requestedStrongBox = true)
                return strongBoxKey to observedLevel
            } catch (_: StrongBoxUnavailableException) {
                // 设备声称支持 StrongBox 但实际不可用时，回退至标准 TEE KeyStore 并如实上报真实级别
            } catch (_: Exception) {
                // 部分机型在 StrongBox 密钥生成期抛出 ProviderException，回退至标准硬件 KeyStore 并如实检测
            }
        }

        val teeOrFallbackKey = generateAesGcmKey(useStrongBox = false)
        val observedLevel = inspectHardwareLevel(teeOrFallbackKey, requestedStrongBox = false)
        return teeOrFallbackKey to observedLevel
    }

    private fun generateAesGcmKey(useStrongBox: Boolean): SecretKey {
        val keyGenerator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        val builder = KeyGenParameterSpec.Builder(
            KEK_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setRandomizedEncryptionRequired(true)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P && useStrongBox) {
            builder.setIsStrongBoxBacked(true)
        }
        keyGenerator.init(builder.build())
        return keyGenerator.generateKey()
    }

    /**
     * 读取 AndroidKeyStore 实际分配的硬件安全级别，严格对齐 `weiyi_ffi.h` 约定枚举：
     * `"strong_box"` | `"tee"` | `"software"`。
     */
    private fun inspectHardwareLevel(key: SecretKey, requestedStrongBox: Boolean): String {
        return try {
            val factory = SecretKeyFactory.getInstance(key.algorithm, ANDROID_KEYSTORE)
            val keyInfo = factory.getKeySpec(key, KeyInfo::class.java) as KeyInfo
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                when (keyInfo.securityLevel) {
                    KeyProperties.SECURITY_LEVEL_STRONGBOX -> "strong_box"
                    KeyProperties.SECURITY_LEVEL_TRUSTED_ENVIRONMENT -> "tee"
                    KeyProperties.SECURITY_LEVEL_SOFTWARE -> "software"
                    else -> "software"
                }
            } else {
                @Suppress("DEPRECATION")
                if (keyInfo.isInsideSecureHardware) {
                    if (requestedStrongBox) "strong_box" else "tee"
                } else {
                    "software"
                }
            }
        } catch (_: Exception) {
            "software"
        }
    }

    private fun predictSupportedLevel(): String {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P &&
            appContext.packageManager.hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE)
        ) {
            "strong_box"
        } else {
            "tee"
        }
    }

    private fun wrapAndPersistKey(
        kek: SecretKey,
        rawKeyBytes: ByteArray,
        hardwareLevel: String,
        targetFile: File
    ) {
        val cipher = Cipher.getInstance(CIPHER_TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, kek)
        val iv = cipher.iv
        val ciphertext = cipher.doFinal(rawKeyBytes)

        val json = JSONObject().apply {
            put("version", 1)
            put("key_alias", KEK_ALIAS)
            put("hardware_level", hardwareLevel)
            put("iv_b64", Base64.encodeToString(iv, Base64.NO_WRAP))
            put("ciphertext_b64", Base64.encodeToString(ciphertext, Base64.NO_WRAP))
        }

        targetFile.parentFile?.mkdirs()
        val tempFile = File(targetFile.parentFile, "$WRAPPED_KEY_FILENAME.tmp")
        tempFile.writeText(json.toString(), Charsets.UTF_8)
        if (!tempFile.renameTo(targetFile)) {
            targetFile.writeText(json.toString(), Charsets.UTF_8)
            tempFile.delete()
        }
    }

    private fun unwrapExistingKey(kek: SecretKey, wrappedFile: File): ByteArray {
        val json = JSONObject(wrappedFile.readText(Charsets.UTF_8))
        val iv = Base64.decode(json.getString("iv_b64"), Base64.NO_WRAP)
        val ciphertext = Base64.decode(json.getString("ciphertext_b64"), Base64.NO_WRAP)

        val cipher = Cipher.getInstance(CIPHER_TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, kek, GCMParameterSpec(GCM_TAG_BITS, iv))
        val plaintext = cipher.doFinal(ciphertext)
        require(plaintext.size == SQLCIPHER_KEY_BYTES) {
            "解包后的 SQLCipher 数据密钥长度无效：${plaintext.size}"
        }
        return plaintext
    }

    private fun authenticateUser(reason: String, result: MethodChannel.Result) {
        if (!isDeviceSecure()) {
            result.error("DEVICE_NOT_SECURE", "设备未设置系统安全锁屏，无法执行系统认证。", null)
            return
        }

        activity.runOnUiThread {
            val executor = ContextCompat.getMainExecutor(activity)
            val callback = object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(authResult: BiometricPrompt.AuthenticationResult) {
                    result.success(true)
                }

                override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                    if (errorCode == BiometricPrompt.ERROR_USER_CANCELED ||
                        errorCode == BiometricPrompt.ERROR_NEGATIVE_BUTTON ||
                        errorCode == BiometricPrompt.ERROR_CANCELED
                    ) {
                        result.success(false)
                    } else {
                        result.error("BIOMETRIC_AUTH_ERROR", errString.toString(), errorCode)
                    }
                }

                override fun onAuthenticationFailed() {
                    // 单次识别失败由系统弹窗继续提示重试，不立即结束回调
                }
            }

            val prompt = BiometricPrompt(activity, executor, callback)
            val builder = BiometricPrompt.PromptInfo.Builder()
                .setTitle("OpenChat 安全验证")
                .setSubtitle(reason)

            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                builder.setAllowedAuthenticators(
                    BiometricManager.Authenticators.BIOMETRIC_STRONG or
                        BiometricManager.Authenticators.DEVICE_CREDENTIAL
                )
            } else {
                @Suppress("DEPRECATION")
                builder.setDeviceCredentialAllowed(true)
            }

            try {
                prompt.authenticate(builder.build())
            } catch (e: Exception) {
                result.error("BIOMETRIC_PROMPT_FAILED", e.message, null)
            }
        }
    }
}
