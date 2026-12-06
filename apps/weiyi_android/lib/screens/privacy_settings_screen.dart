import 'package:flutter/material.dart';

import '../models/status_copy.dart';
import '../state/app_controller.dart';
import '../theme/weiyi_theme.dart';

/// 隐私设置页：截屏/最近任务遮罩开关（默认开启）、通知隐藏正文开关（默认开启）、敏感操作认证。
class PrivacySettingsScreen extends StatelessWidget {
  const PrivacySettingsScreen({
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
        final prefs = controller.privacySettings;
        return Scaffold(
          appBar: AppBar(title: const Text('隐私设置')),
          body: SafeArea(
            child: ListView(
              children: <Widget>[
                Material(
                  color: colors.surface,
                  child: Column(
                    children: <Widget>[
                      SwitchListTile(
                        key: const Key('toggle_flag_secure'),
                        title: const Text('防截屏与最近任务遮罩'),
                        subtitle: const Text(
                          '默认开启（Android FLAG_SECURE），防止截屏与多任务切换预览泄露聊天正文。',
                        ),
                        value: prefs.flagSecureEnabled,
                        onChanged: (value) async {
                          await controller.setFlagSecure(value);
                        },
                      ),
                      const Divider(),
                      SwitchListTile(
                        key: const Key('toggle_hide_notification_body'),
                        title: const Text('通知隐藏消息正文'),
                        subtitle: const Text(
                          '默认开启。锁屏与通知栏仅提示「${WeiYiCopy.notificationHiddenBody}」，绝不显示发件人、群名与聊天正文。',
                        ),
                        value: prefs.hideNotificationBody,
                        onChanged: (value) {
                          controller.setHideNotificationBody(value);
                        },
                      ),
                      const Divider(),
                      SwitchListTile(
                        key: const Key('toggle_sensitive_auth'),
                        title: const Text('查看敏感凭据时要求系统认证'),
                        subtitle: const Text(
                          '通过系统生物识别或锁屏密码（PIN / 图案 / 密码）回退验证后再执行敏感操作。',
                        ),
                        value: prefs.requireAuthForSensitiveViews,
                        onChanged: (value) async {
                          final ok = await controller
                              .authenticateSensitiveAction(
                              value ? '开启 OpenChat 敏感信息认证保护' : '关闭 OpenChat 敏感信息认证保护',
                          );
                          if (ok) {
                            controller.setRequireAuthForSensitiveViews(value);
                          }
                        },
                      ),
                    ],
                  ),
                ),
                const Divider(),
              ],
            ),
          ),
        );
      },
    );
  }
}
