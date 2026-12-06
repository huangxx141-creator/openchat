import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../models/status_copy.dart';
import '../state/app_controller.dart';
import '../theme/weiyi_theme.dart';
import '../widgets/avatar_badge.dart';
import '../widgets/invite_qr_card.dart';
import '../widgets/offline_banner.dart';
import 'device_data_screen.dart';
import 'my_invite_code_screen.dart';
import 'privacy_settings_screen.dart';
import 'relay_management_screen.dart';

/// “我”标签页：本机身份与安全指纹、设备与数据、隐私设置、驿站管理、外观模式。
class MeTab extends StatelessWidget {
  const MeTab({
    super.key,
    required this.controller,
  });

  final AppController controller;

  String _relaySummaryText() {
    final enabled = controller.enabledRelayCount;
    final healthy = controller.healthyEnabledRelayCount;
    if (enabled == 0) {
      return '未配置驿站（可添加自托管 HTTPS 驿站）';
    }
    return '$healthy/$enabled 座已启用驿站正常';
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;

    return ListenableBuilder(
      listenable: controller,
      builder: (context, _) {
        final identity = controller.identity;
        return Scaffold(
          appBar: AppBar(title: const Text(WeiYiCopy.tabMe)),
          body: Column(
            children: <Widget>[
              OfflineStatusBanner(isOffline: !controller.isOnline),
              Expanded(
                child: ListView(
                  children: <Widget>[
                    // 本机身份与安全指纹
                    Container(
                      color: colors.surface,
                      padding: const EdgeInsets.all(WeiYiSpacing.lg),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: <Widget>[
                          Row(
                            children: <Widget>[
                              AvatarBadge(
                                label: identity?.nickname ?? '微',
                                size: 52,
                              ),
                              const SizedBox(width: WeiYiSpacing.md),
                              Expanded(
                                child: Column(
                                  crossAxisAlignment: CrossAxisAlignment.start,
                                  children: <Widget>[
                                    Text(
                                      identity?.nickname ?? '未创建身份',
                                      softWrap: true,
                                      style: Theme.of(context)
                                          .textTheme
                                          .titleLarge,
                                    ),
                                    if (identity != null)
                                      Text(
                                        '本机单设备身份 · ${identity.deviceId}',
                                        maxLines: 1,
                                        overflow: TextOverflow.ellipsis,
                                        style: Theme.of(context)
                                            .textTheme
                                            .bodyMedium,
                                      ),
                                  ],
                                ),
                              ),
                              if (identity != null)
                                IconButton(
                                  key: const Key('copy_device_id_button'),
                                  tooltip: '复制设备 ID 供节点签发授权',
                                  icon: const Icon(Icons.content_copy_outlined),
                                  onPressed: () async {
                                    await Clipboard.setData(
                                      ClipboardData(text: identity.deviceId),
                                    );
                                    if (context.mounted) {
                                      ScaffoldMessenger.of(context).showSnackBar(
                                        const SnackBar(content: Text('已复制设备 ID')),
                                      );
                                    }
                                  },
                                ),
                              IconButton(
                                tooltip: '出示我的邀请二维码',
                                icon: const Icon(Icons.qr_code_2_outlined),
                                onPressed: () {
                                  Navigator.of(context).push<void>(
                                    MaterialPageRoute<void>(
                                      builder: (_) => MyInviteCodeScreen(
                                        controller: controller,
                                      ),
                                    ),
                                  );
                                },
                              ),
                            ],
                          ),
                          if (identity != null) ...<Widget>[
                            const SizedBox(height: WeiYiSpacing.md),
                            SafetyFingerprintBox(
                              title: '本机安全指纹',
                              fingerprint: identity.safetyFingerprint,
                            ),
                          ],
                        ],
                      ),
                    ),
                    const Divider(),
                    const SizedBox(height: WeiYiSpacing.md),
                    Material(
                      color: colors.surface,
                      child: Column(
                        children: <Widget>[
                          ListTile(
                            minTileHeight: 60,
                            leading: const Icon(Icons.dns_outlined),
                            title: const Text('驿站管理'),
                            subtitle: Text(_relaySummaryText()),
                            trailing: const Icon(Icons.chevron_right),
                            onTap: () {
                              Navigator.of(context).push<void>(
                                MaterialPageRoute<void>(
                                  builder: (_) => RelayManagementScreen(
                                    controller: controller,
                                  ),
                                ),
                              );
                            },
                          ),
                          const Divider(indent: 56),
                          ListTile(
                            minTileHeight: 60,
                            leading: const Icon(Icons.shield_outlined),
                            title: const Text('隐私设置'),
                            subtitle: Text(
                              '防截屏遮罩${controller.privacySettings.flagSecureEnabled ? '已开启' : '已关闭'} · 通知隐藏正文${controller.privacySettings.hideNotificationBody ? '已开启' : '已关闭'}',
                            ),
                            trailing: const Icon(Icons.chevron_right),
                            onTap: () {
                              Navigator.of(context).push<void>(
                                MaterialPageRoute<void>(
                                  builder: (_) => PrivacySettingsScreen(
                                    controller: controller,
                                  ),
                                ),
                              );
                            },
                          ),
                          const Divider(indent: 56),
                          ListTile(
                            minTileHeight: 60,
                            leading: const Icon(Icons.devices_outlined),
                            title: const Text('设备与数据'),
                            subtitle: const Text('本地加密存储状态与卸载不可恢复说明'),
                            trailing: const Icon(Icons.chevron_right),
                            onTap: () {
                              Navigator.of(context).push<void>(
                                MaterialPageRoute<void>(
                                  builder: (_) => DeviceDataScreen(
                                    controller: controller,
                                  ),
                                ),
                              );
                            },
                          ),
                          const Divider(indent: 56),
                          Padding(
                            padding: const EdgeInsets.symmetric(
                              horizontal: WeiYiSpacing.lg,
                              vertical: WeiYiSpacing.md,
                            ),
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: <Widget>[
                                Row(
                                  children: <Widget>[
                                    const Icon(Icons.contrast_outlined),
                                    const SizedBox(width: WeiYiSpacing.md),
                                    Expanded(
                                      child: Column(
                                        crossAxisAlignment:
                                            CrossAxisAlignment.start,
                                        children: <Widget>[
                                          Text(
                                            '显示外观',
                                            style: Theme.of(context)
                                                .textTheme
                                                .bodyLarge,
                                          ),
                                          Text(
                                            _themeLabel(controller.themeMode),
                                            style: Theme.of(context)
                                                .textTheme
                                                .bodyMedium,
                                          ),
                                        ],
                                      ),
                                    ),
                                  ],
                                ),
                                const SizedBox(height: WeiYiSpacing.sm),
                                SizedBox(
                                  width: double.infinity,
                                  child: SegmentedButton<ThemeMode>(
                                    showSelectedIcon: false,
                                    segments: const <ButtonSegment<ThemeMode>>[
                                      ButtonSegment<ThemeMode>(
                                        value: ThemeMode.system,
                                        label: Text('系统'),
                                      ),
                                      ButtonSegment<ThemeMode>(
                                        value: ThemeMode.light,
                                        label: Text('亮色'),
                                      ),
                                      ButtonSegment<ThemeMode>(
                                        value: ThemeMode.dark,
                                        label: Text('深色'),
                                      ),
                                    ],
                                    selected: <ThemeMode>{controller.themeMode},
                                    onSelectionChanged: (set) {
                                      if (set.isNotEmpty) {
                                        controller.setThemeMode(set.first);
                                      }
                                    },
                                  ),
                                ),
                              ],
                            ),
                          ),
                        ],
                      ),
                    ),
                    const Divider(),
                  ],
                ),
              ),
            ],
          ),
        );
      },
    );
  }

  String _themeLabel(ThemeMode mode) {
    switch (mode) {
      case ThemeMode.light:
        return '亮色模式（雾白与墨色）';
      case ThemeMode.dark:
        return '深色模式（低眩光深墨）';
      case ThemeMode.system:
        return '跟随系统外观';
    }
  }
}
