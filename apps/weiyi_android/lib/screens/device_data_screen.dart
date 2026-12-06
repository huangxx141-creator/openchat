import 'package:flutter/material.dart';

import '../models/status_copy.dart';
import '../state/app_controller.dart';
import '../theme/weiyi_theme.dart';
import '../widgets/sensitive_auth_gate.dart';

/// 设备与数据页：展示本机 Keystore 真实硬件保护级别、SQLCipher 状态及卸载不可恢复风险提示。
class DeviceDataScreen extends StatelessWidget {
  const DeviceDataScreen({
    super.key,
    required this.controller,
  });

  final AppController controller;

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;

    return ListenableBuilder(
      listenable: controller,
      builder: (context, _) {
        final ks = controller.keystoreStatus;
        final identity = controller.identity;

        return Scaffold(
          appBar: AppBar(title: const Text('设备与数据')),
          body: SafeArea(
            child: SensitiveAuthGate(
              controller: controller,
              reason: '查看 OpenChat 本机设备与加密密钥保护状态',
              builder: (context) => ListView(
                padding: const EdgeInsets.all(WeiYiSpacing.lg),
                children: <Widget>[
                  Container(
                    width: double.infinity,
                    padding: const EdgeInsets.all(WeiYiSpacing.md),
                    decoration: BoxDecoration(
                      color: colors.warningSurface,
                      borderRadius: BorderRadius.circular(10),
                      border: Border.all(color: colors.warning),
                    ),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: <Widget>[
                        Row(
                          children: <Widget>[
                            Icon(
                              Icons.warning_amber_rounded,
                              color: colors.warning,
                            ),
                            const SizedBox(width: WeiYiSpacing.sm),
                            Expanded(
                              child: Text(
                                '卸载前数据不可恢复风险提示',
                                style: TextStyle(
                                  fontSize: 16,
                                  fontWeight: FontWeight.w600,
                                  color: colors.warning,
                                ),
                              ),
                            ),
                          ],
                        ),
                        const SizedBox(height: WeiYiSpacing.sm),
                        Text(
                          WeiYiCopy.singleDeviceDataNotice,
                          style: TextStyle(
                            fontSize: 14,
                            height: 1.45,
                            color: colors.warning,
                          ),
                        ),
                      ],
                    ),
                  ),
                  const SizedBox(height: WeiYiSpacing.lg),
                  _InfoBlock(
                    title: '本地存储加密与系统密钥库',
                    rows: <(String, String)>[
                      (
                        '系统安全锁屏',
                        ks.isDeviceSecure ? '已开启' : '未开启（已阻止静默降级）',
                      ),
                      (
                        'Keystore 硬件保护级别',
                        WeiYiCopy.keystoreHardwareLevelLabel(ks.hardwareLevel),
                      ),
                      (
                        '数据库加密方式',
                        'SQLCipher（独立 32 字节随机密钥经 AndroidKeyStore AES-256-GCM 包裹）',
                      ),
                      (
                        '云端自动备份',
                        '已禁用（allowBackup=false，存储于无备份私有目录）',
                      ),
                      (
                        '多端在线与换机找回',
                        '首版不支持；每账号单台 Android 活动设备',
                      ),
                      if (identity != null) ('当前设备标识', identity.deviceId),
                    ],
                  ),
                ],
              ),
            ),
          ),
        );
      },
    );
  }
}

class _InfoBlock extends StatelessWidget {
  const _InfoBlock({
    required this.title,
    required this.rows,
  });

  final String title;
  final List<(String, String)> rows;

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;
    return Container(
      decoration: BoxDecoration(
        color: colors.surface,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: colors.divider),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Padding(
            padding: const EdgeInsets.all(WeiYiSpacing.md),
            child: Text(title, style: Theme.of(context).textTheme.titleMedium),
          ),
          const Divider(),
          ...rows.map(
            (row) => Padding(
              padding: const EdgeInsets.symmetric(
                horizontal: WeiYiSpacing.md,
                vertical: WeiYiSpacing.sm,
              ),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: <Widget>[
                  Text(row.$1, style: Theme.of(context).textTheme.labelMedium),
                  const SizedBox(height: 2),
                  Text(
                    row.$2,
                    softWrap: true,
                    style: Theme.of(context).textTheme.bodyLarge,
                  ),
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }
}
