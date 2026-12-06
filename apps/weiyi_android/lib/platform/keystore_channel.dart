import 'package:flutter/services.dart';

import '../models/weiyi_models.dart';

/// Already-open native session; no database key crosses the Flutter channel.
class NativeDatabaseSession {
  const NativeDatabaseSession({
    required this.handle,
    required this.securityStatus,
  });

  final int handle;
  final KeystoreSecurityStatus securityStatus;
}

/// 对接 `KeystoreBridge.kt` 的系统密钥库桥接接口。
abstract class KeystoreChannelClient {
  Future<KeystoreSecurityStatus> checkSecurityStatus();

  /// Open the database within the native boundary.
  /// 当设备未设置安全锁屏时必须抛出 `PlatformException(code: 'DEVICE_NOT_SECURE')`，严禁静默降级。
  Future<NativeDatabaseSession> openDatabaseSession();

  /// 触发系统生物识别或锁屏凭据（PIN/图案/密码）回退认证。
  Future<bool> authenticateUser({required String reason});
}

class AndroidKeystoreChannel implements KeystoreChannelClient {
  const AndroidKeystoreChannel();

  static const MethodChannel _channel = MethodChannel(
    'im.weiyi.android/keystore',
  );

  @override
  Future<KeystoreSecurityStatus> checkSecurityStatus() async {
    final result = await _channel.invokeMethod<Map<Object?, Object?>>(
      'checkSecurityStatus',
    );
    if (result == null) {
      return const KeystoreSecurityStatus(
        isDeviceSecure: false,
        hardwareLevel: KeystoreHardwareLevel.unavailable,
        keyAlias: '',
        detail: '无法读取 AndroidKeyStore 状态',
      );
    }
    return KeystoreSecurityStatus.fromMap(result);
  }

  @override
  Future<NativeDatabaseSession> openDatabaseSession() async {
    final result = await _channel.invokeMethod<Map<Object?, Object?>>(
      'openDatabaseSession',
    );
    if (result == null) {
      throw PlatformException(
        code: 'KEYSTORE_EMPTY_RESULT',
        message: 'AndroidKeyStore 未返回有效数据密钥',
      );
    }
    final handle = result['native_handle'];
    if (handle is! int || handle == 0) {
      throw PlatformException(
        code: 'INVALID_NATIVE_HANDLE',
        message: '本机数据会话未打开',
      );
    }
    return NativeDatabaseSession(
      handle: handle,
      securityStatus: KeystoreSecurityStatus.fromMap(result),
    );
  }

  @override
  Future<bool> authenticateUser({required String reason}) async {
    final ok = await _channel.invokeMethod<bool>(
      'authenticateUser',
      <String, Object?>{'reason': reason},
    );
    return ok ?? false;
  }
}
