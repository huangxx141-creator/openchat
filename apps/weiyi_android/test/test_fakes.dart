import 'package:flutter/services.dart';
import 'package:weiyi_android/models/weiyi_models.dart';
import 'package:weiyi_android/platform/keystore_channel.dart';
import 'package:weiyi_android/platform/notification_channel.dart';
import 'package:weiyi_android/platform/security_channel.dart';

class FakeKeystoreChannel implements KeystoreChannelClient {
  FakeKeystoreChannel({
    this.isDeviceSecure = true,
    this.hardwareLevel = KeystoreHardwareLevel.strongBox,
    this.authResult = true,
  });

  bool isDeviceSecure;
  KeystoreHardwareLevel hardwareLevel;
  bool authResult;

  @override
  Future<KeystoreSecurityStatus> checkSecurityStatus() async {
    return KeystoreSecurityStatus(
      isDeviceSecure: isDeviceSecure,
      hardwareLevel:
          isDeviceSecure ? hardwareLevel : KeystoreHardwareLevel.unavailable,
      keyAlias: 'im.weiyi.android.sqlcipher_kek.v1',
      detail: isDeviceSecure ? 'ready' : 'device_lock_screen_not_set',
    );
  }

  @override
  Future<NativeDatabaseSession> openDatabaseSession() async {
    if (!isDeviceSecure) {
      throw PlatformException(
        code: 'DEVICE_NOT_SECURE',
        message: '设备未开启系统安全锁屏',
      );
    }
    return NativeDatabaseSession(
      handle: 1,
      securityStatus: await checkSecurityStatus(),
    );
  }

  @override
  Future<bool> authenticateUser({required String reason}) async => authResult;
}

class FakeSecurityChannel implements SecurityChannelClient {
  FakeSecurityChannel({
    this.flagSecure = true,
    this.cameraPermission = CameraPermissionState.denied,
  });

  bool flagSecure;
  CameraPermissionState cameraPermission;
  int cameraRequestCount = 0;
  bool openedSecuritySettings = false;

  @override
  Future<String> getNoBackupStorageDir() async => '/tmp/weiyi_test_nobackup';

  @override
  Future<bool> setFlagSecure(bool enabled) async {
    flagSecure = enabled;
    return flagSecure;
  }

  @override
  Future<bool> getFlagSecure() async => flagSecure;

  @override
  Future<void> openDeviceSecuritySettings() async {
    openedSecuritySettings = true;
  }

  @override
  Future<CameraPermissionState> requestCameraPermission() async {
    cameraRequestCount++;
    return cameraPermission;
  }
}

class FakeNotificationChannel implements NotificationChannelClient {
  final List<bool> hideBodyCalls = <bool>[];

  @override
  Future<void> showNewMessageNotification({required bool hideBody}) async {
    hideBodyCalls.add(hideBody);
  }
}
