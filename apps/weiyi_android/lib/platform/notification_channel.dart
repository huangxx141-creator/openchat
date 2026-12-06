import 'package:flutter/services.dart';

import '../models/status_copy.dart';

/// 对接 `NotificationBridge.kt` 的隐私通知通道。
///
/// 当 `hideBody` 开启（默认开启）时，永远只传递固定提示语“收到新消息”，
/// 绝不向 Android 系统通知栏泄露消息正文、发送人昵称或群名。
abstract class NotificationChannelClient {
  Future<void> showNewMessageNotification({required bool hideBody});
}

class AndroidNotificationChannel implements NotificationChannelClient {
  const AndroidNotificationChannel();

  static const MethodChannel _channel = MethodChannel(
    'im.weiyi.android/notifications',
  );

  @override
  Future<void> showNewMessageNotification({required bool hideBody}) async {
    await _channel.invokeMethod<void>(
      'showNewMessageNotification',
      <String, Object?>{
        'hide_body': hideBody,
        'title': 'OpenChat',
        'body': WeiYiCopy.notificationHiddenBody,
      },
    );
  }
}
