package im.weiyi.android

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.provider.Settings
import android.view.WindowManager
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import org.json.JSONObject
import java.io.File

/**
 * OpenChat 界面安全与按需权限守卫：
 * - 默认开启 `FLAG_SECURE` 防截屏与最近任务缩略图泄露聊天正文；
 * - 提供 `noBackupFilesDir` 下的私有无备份存储目录供 SQLCipher 使用；
 * - 仅当用户主动点击“扫一扫”时才请求 `CAMERA` 动态权限。
 */
class SecurityGuard(
    private val activity: FragmentActivity
) : MethodChannel.MethodCallHandler {

    companion object {
        const val CHANNEL_NAME = "im.weiyi.android/security"
        private const val PRIVACY_PREFS_FILE = "weiyi_privacy_prefs.json"
        private const val REQ_CAMERA_PERMISSION = 4102
    }

    private var pendingCameraResult: MethodChannel.Result? = null

    /**
     * 在 `MainActivity.onCreate` 尽早调用，确保首帧渲染前已施加 `FLAG_SECURE`。
     */
    fun applyPersistedFlagSecure() {
        applyFlagSecureWindow(readPersistedFlagSecure())
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "getNoBackupStorageDir" -> {
                try {
                    val dir = File(activity.applicationContext.noBackupFilesDir, "weiyi_data")
                    if (!dir.exists()) {
                        dir.mkdirs()
                    }
                    result.success(dir.absolutePath)
                } catch (e: Exception) {
                    result.error("STORAGE_DIR_ERROR", e.message, null)
                }
            }

            "setFlagSecure" -> {
                val enabled = call.argument<Boolean>("enabled") ?: true
                persistFlagSecure(enabled)
                applyFlagSecureWindow(enabled)
                result.success(enabled)
            }

            "getFlagSecure" -> {
                result.success(readPersistedFlagSecure())
            }

            "openDeviceSecuritySettings" -> {
                try {
                    val intent = Intent(Settings.ACTION_SECURITY_SETTINGS).apply {
                        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    }
                    activity.startActivity(intent)
                    result.success(null)
                } catch (e: Exception) {
                    result.error("OPEN_SETTINGS_FAILED", e.message, null)
                }
            }

            "requestCameraPermission" -> {
                requestCameraPermissionOnDemand(result)
            }

            else -> result.notImplemented()
        }
    }

    private fun applyFlagSecureWindow(enabled: Boolean) {
        activity.runOnUiThread {
            if (enabled) {
                activity.window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
            } else {
                activity.window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
            }
        }
    }

    private fun readPersistedFlagSecure(): Boolean {
        return try {
            val file = File(activity.applicationContext.noBackupFilesDir, PRIVACY_PREFS_FILE)
            if (!file.exists()) {
                true // 默认开启防截屏与最近任务遮罩
            } else {
                JSONObject(file.readText(Charsets.UTF_8)).optBoolean("flag_secure", true)
            }
        } catch (_: Exception) {
            true
        }
    }

    private fun persistFlagSecure(enabled: Boolean) {
        try {
            val file = File(activity.applicationContext.noBackupFilesDir, PRIVACY_PREFS_FILE)
            val json = JSONObject().put("flag_secure", enabled)
            file.writeText(json.toString(), Charsets.UTF_8)
        } catch (_: Exception) {
            // 持久化偏好失败时不影响本次窗口安全标志生效
        }
    }

    private fun requestCameraPermissionOnDemand(result: MethodChannel.Result) {
        val granted = ContextCompat.checkSelfPermission(
            activity,
            Manifest.permission.CAMERA
        ) == PackageManager.PERMISSION_GRANTED
        if (granted) {
            result.success("granted")
            return
        }
        pendingCameraResult?.success("denied")
        pendingCameraResult = result
        ActivityCompat.requestPermissions(
            activity,
            arrayOf(Manifest.permission.CAMERA),
            REQ_CAMERA_PERMISSION
        )
    }

    fun handleRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray
    ): Boolean {
        if (requestCode != REQ_CAMERA_PERMISSION) {
            return false
        }
        val callback = pendingCameraResult ?: return true
        pendingCameraResult = null

        val granted = grantResults.isNotEmpty() &&
            grantResults[0] == PackageManager.PERMISSION_GRANTED
        if (granted) {
            callback.success("granted")
        } else {
            val showRationale = ActivityCompat.shouldShowRequestPermissionRationale(
                activity,
                Manifest.permission.CAMERA
            )
            callback.success(if (showRationale) "denied" else "permanently_denied")
        }
        return true
    }
}
