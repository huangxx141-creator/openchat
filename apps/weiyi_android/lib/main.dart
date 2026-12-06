import 'dart:async';

import 'package:flutter/material.dart';

import 'app.dart';
import 'ffi/weiyi_ffi_bridge.dart';
import 'platform/keystore_channel.dart';
import 'platform/notification_channel.dart';
import 'platform/security_channel.dart';
import 'state/app_controller.dart';

/// OpenChat Android 生产入口：默认且仅直连真实 `WeiYiFfiBridge`（`libweiyi_ffi.so`）
/// 及原生 AndroidKeyStore / SecurityGuard / NotificationBridge 通道。
void main() {
  WidgetsFlutterBinding.ensureInitialized();

  final controller = AppController(
    core: WeiYiFfiBridge(),
    keystore: const AndroidKeystoreChannel(),
    security: const AndroidSecurityChannel(),
    notifications: const AndroidNotificationChannel(),
  );

  unawaited(controller.bootstrap());

  runApp(WeiYiApp(controller: controller));
}
