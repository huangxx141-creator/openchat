import 'package:flutter/services.dart';

/// 相机动态权限状态（仅用户点击“扫一扫”时才请求）。
enum CameraPermissionState {
  granted,
  denied,
  permanentlyDenied,
}

/// 对接 `SecurityGuard.kt` 的系统安全、防截屏、安全存储路径与按需相机权限通道。
abstract class SecurityChannelClient {
  Future<String> getNoBackupStorageDir();

  Future<bool> setFlagSecure(bool enabled);

  Future<bool> getFlagSecure();

  Future<void> openDeviceSecuritySettings();

  Future<CameraPermissionState> requestCameraPermission();
}

class AndroidSecurityChannel implements SecurityChannelClient {
  const AndroidSecurityChannel();

  static const MethodChannel _channel = MethodChannel(
    'im.weiyi.android/security',
  );

  @override
  Future<String> getNoBackupStorageDir() async {
    final path = await _channel.invokeMethod<String>('getNoBackupStorageDir');
    if (path == null || path.isEmpty) {
      throw PlatformException(
        code: 'STORAGE_DIR_UNAVAILABLE',
        message: '无法获取 Android 无备份安全存储目录',
      );
    }
    return path;
  }

  @override
  Future<bool> setFlagSecure(bool enabled) async {
    final applied = await _channel.invokeMethod<bool>(
      'setFlagSecure',
      <String, Object?>{'enabled': enabled},
    );
    return applied ?? enabled;
  }

  @override
  Future<bool> getFlagSecure() async {
    final enabled = await _channel.invokeMethod<bool>('getFlagSecure');
    return enabled ?? true;
  }

  @override
  Future<void> openDeviceSecuritySettings() async {
    await _channel.invokeMethod<void>('openDeviceSecuritySettings');
  }

  @override
  Future<CameraPermissionState> requestCameraPermission() async {
    final raw = await _channel.invokeMethod<String>('requestCameraPermission');
    switch (raw) {
      case 'granted':
        return CameraPermissionState.granted;
      case 'permanently_denied':
        return CameraPermissionState.permanentlyDenied;
      default:
        return CameraPermissionState.denied;
    }
  }
}
