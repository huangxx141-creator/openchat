package im.weiyi.android

import android.os.Bundle
import io.flutter.embedding.android.FlutterFragmentActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel

/**
 * OpenChat Android 主 Activity。
 *
 * 继承 `FlutterFragmentActivity` 以支持 `androidx.biometric.BiometricPrompt`
 * 与系统锁屏凭据（DEVICE_CREDENTIAL）回退认证；并在 `onCreate` 立即应用 `FLAG_SECURE`。
 */
class MainActivity : FlutterFragmentActivity() {

    // FlutterFragmentActivity.onCreate 期间即会调用 configureFlutterEngine，使用 lazy 避免未初始化异常
    private val keystoreBridge: KeystoreBridge by lazy { KeystoreBridge(this) }
    private val securityGuard: SecurityGuard by lazy { SecurityGuard(this) }
    private val notificationBridge: NotificationBridge by lazy {
        NotificationBridge(applicationContext)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        // 首帧前施加 FLAG_SECURE，防止多任务缩略图与截屏泄露正文
        securityGuard.applyPersistedFlagSecure()
    }

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        val messenger = flutterEngine.dartExecutor.binaryMessenger

        MethodChannel(messenger, KeystoreBridge.CHANNEL_NAME)
            .setMethodCallHandler(keystoreBridge)
        MethodChannel(messenger, SecurityGuard.CHANNEL_NAME)
            .setMethodCallHandler(securityGuard)
        MethodChannel(messenger, NotificationBridge.CHANNEL_NAME)
            .setMethodCallHandler(notificationBridge)
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray
    ) {
        if (securityGuard.handleRequestPermissionsResult(requestCode, permissions, grantResults)) {
            return
        }
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
    }
}
