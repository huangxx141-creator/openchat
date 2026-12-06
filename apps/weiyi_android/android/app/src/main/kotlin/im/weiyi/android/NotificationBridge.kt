package im.weiyi.android

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel

/**
 * OpenChat 隐私通知桥接：
 * 默认且强制隐藏聊天正文、发言人昵称与群名，锁屏与通知栏仅展示固定文案“收到新消息”。
 */
class NotificationBridge(
    private val context: Context
) : MethodChannel.MethodCallHandler {

    companion object {
        const val CHANNEL_NAME = "im.weiyi.android/notifications"
        private const val NOTIFICATION_CHANNEL_ID = "weiyi_private_messages"
        // Keep this ID stable so upgrades adopt the existing channel and its user settings.
        private const val NOTIFICATION_CHANNEL_NAME = "OpenChat 新消息提醒"
        private const val NOTIFICATION_ID_MESSAGE = 1001
        private const val REDACTED_BODY = "收到新消息"
    }

    init {
        ensureNotificationChannel()
    }

    private fun ensureNotificationChannel() {
        val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
            ?: return
        val channel = NotificationChannel(
            NOTIFICATION_CHANNEL_ID,
            NOTIFICATION_CHANNEL_NAME,
            NotificationManager.IMPORTANCE_DEFAULT
        ).apply {
            description = "OpenChat 本地加密消息到达提醒（隐藏正文）"
            lockscreenVisibility = NotificationCompat.VISIBILITY_PRIVATE
        }
        manager.createNotificationChannel(channel)
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "showNewMessageNotification" -> {
                showPrivacySafeNotification()
                result.success(null)
            }

            else -> result.notImplemented()
        }
    }

    private fun showPrivacySafeNotification() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val granted = ContextCompat.checkSelfPermission(
                context,
                Manifest.permission.POST_NOTIFICATIONS
            ) == PackageManager.PERMISSION_GRANTED
            if (!granted) {
                return
            }
        }

        val launchIntent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val pendingIntent = PendingIntent.getActivity(
            context,
            0,
            launchIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

        val publicVersion = NotificationCompat.Builder(context, NOTIFICATION_CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_splash_envelope)
            .setContentTitle(context.getString(R.string.app_name))
            .setContentText(REDACTED_BODY)
            .setPriority(NotificationCompat.PRIORITY_DEFAULT)
            .setAutoCancel(true)
            .build()

        // 绝不把任何业务正文、发件人或群名送入系统通知栏
        val notification = NotificationCompat.Builder(context, NOTIFICATION_CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_splash_envelope)
            .setContentTitle(context.getString(R.string.app_name))
            .setContentText(REDACTED_BODY)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(publicVersion)
            .setContentIntent(pendingIntent)
            .setAutoCancel(true)
            .build()

        NotificationManagerCompat.from(context).notify(NOTIFICATION_ID_MESSAGE, notification)
    }
}
