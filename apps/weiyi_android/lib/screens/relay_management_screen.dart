import 'package:flutter/material.dart';

import '../models/status_copy.dart';
import '../models/weiyi_models.dart';
import '../state/app_controller.dart';
import '../theme/weiyi_theme.dart';

/// 驿站管理页。
///
/// - 支持移除全部默认推荐节点；
/// - 支持添加、切换、删除与自检独立自托管 HTTPS 驿站；
/// - 展示每个驿站的健康状态与同步状态；
/// - 单站掉线但另一站正常时仅展示温和状态提示，绝不弹全屏警报。
class RelayManagementScreen extends StatefulWidget {
  const RelayManagementScreen({
    super.key,
    required this.controller,
  });

  final AppController controller;

  @override
  State<RelayManagementScreen> createState() => _RelayManagementScreenState();
}

class _RelayManagementScreenState extends State<RelayManagementScreen> {
  final Set<String> _checkingIds = <String>{};

  Future<void> _showImportBundleDialog() async {
    final bundleCtrl = TextEditingController();
    String? error;
    await showDialog<void>(
      context: context,
      builder: (dialogCtx) => StatefulBuilder(
        builder: (ctx, setDialogState) => AlertDialog(
          title: const Text('导入驿站签发授权'),
          content: SingleChildScrollView(
            child: TextField(
              key: const Key('relay_provisioning_bundle_field'),
              controller: bundleCtrl,
              minLines: 8,
              maxLines: 14,
              keyboardType: TextInputType.multiline,
              decoration: InputDecoration(
                labelText: '离线签发的 JSON 授权描述',
                hintText: '{"version":1,"device_id":"...",...}',
                errorText: error,
              ),
            ),
          ),
          actions: <Widget>[
            TextButton(
              onPressed: () => Navigator.of(ctx).pop(),
              child: const Text('取消'),
            ),
            FilledButton.icon(
              key: const Key('confirm_import_relay_bundle_button'),
              icon: const Icon(Icons.lock_open_outlined),
              label: const Text('导入并绑定设备'),
              onPressed: () async {
                final raw = bundleCtrl.text.trim();
                if (raw.isEmpty) {
                  setDialogState(() => error = '请粘贴节点离线签发的 JSON 授权描述');
                  return;
                }
                try {
                  await widget.controller.importRelayProvisioningBundle(
                    bundleJson: raw,
                  );
                  if (ctx.mounted) {
                    Navigator.of(ctx).pop();
                  }
                } catch (e) {
                  setDialogState(() => error = e.toString());
                }
              },
            ),
          ],
        ),
      ),
    );
    // showDialog may finish before the closing transition has detached TextField;
    // the short-lived controller is intentionally left for the route to release.
  }

  Future<void> _checkHealth(RelayNodeInfo relay) async {
    setState(() {
      _checkingIds.add(relay.relayId);
    });
    try {
      await widget.controller.checkRelayHealth(relay.relayId);
    } catch (e) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('驿站自检失败：$e')),
        );
      }
    } finally {
      if (mounted) {
        setState(() {
          _checkingIds.remove(relay.relayId);
        });
      }
    }
  }

  Future<void> _confirmRemoveAllDefaults() async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (dialogCtx) => AlertDialog(
        title: const Text('移除全部默认推荐驿站'),
        content: const Text(
          '移除后将不再依赖任何官方或内置推荐节点。请确保至少配置一座独立自托管 HTTPS 驿站以正常收发消息。',
        ),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(dialogCtx).pop(false),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(dialogCtx).pop(true),
            child: const Text('确认移除'),
          ),
        ],
      ),
    );
    if (confirmed == true) {
      await widget.controller.removeAllDefaultRelays();
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;

    return ListenableBuilder(
      listenable: widget.controller,
      builder: (context, _) {
        final relays = widget.controller.relays;
        final hasDefaults = relays.any((r) => r.isDefaultRecommended);
        final enabledCount = widget.controller.enabledRelayCount;
        final healthyCount = widget.controller.healthyEnabledRelayCount;

        return Scaffold(
          appBar: AppBar(
            title: const Text('驿站管理'),
            actions: <Widget>[
              IconButton(
                key: const Key('import_relay_bundle_button'),
                tooltip: '导入签发授权',
                icon: const Icon(Icons.file_open_outlined),
                onPressed: _showImportBundleDialog,
              ),
            ],
          ),
          body: SafeArea(
            child: ListView(
              padding: const EdgeInsets.only(bottom: WeiYiSpacing.xxl),
              children: <Widget>[
                // 单站掉线另一站正常时仅给温和状态提示，绝不弹全屏警报
                if (enabledCount > 0 && healthyCount > 0 && healthyCount < enabledCount)
                  Container(
                    width: double.infinity,
                    padding: const EdgeInsets.all(WeiYiSpacing.md),
                    color: colors.surfaceSubtle,
                    child: Row(
                      children: <Widget>[
                        Icon(
                          Icons.info_outline,
                          size: 18,
                          color: colors.primary,
                        ),
                        const SizedBox(width: WeiYiSpacing.sm),
                        Expanded(
                          child: Text(
                            '$healthyCount/$enabledCount 座驿站正常，另一座可用驿站正继续保障收发。',
                            style: Theme.of(context).textTheme.bodyMedium,
                          ),
                        ),
                      ],
                    ),
                  )
                else if (widget.controller.allEnabledRelaysUnavailable)
                  Container(
                    width: double.infinity,
                    padding: const EdgeInsets.all(WeiYiSpacing.md),
                    color: colors.warningSurface,
                    child: Row(
                      children: <Widget>[
                        Icon(
                          Icons.warning_amber_rounded,
                          size: 18,
                          color: colors.warning,
                        ),
                        const SizedBox(width: WeiYiSpacing.sm),
                        Expanded(
                          child: Text(
                            '当前所有已启用驿站均不可达，待发送消息将暂存在本机队列。',
                            style: TextStyle(
                              fontSize: 14,
                              color: colors.warning,
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),

                Padding(
                  padding: const EdgeInsets.all(WeiYiSpacing.lg),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: <Widget>[
                      Text(
                        '驿站只做加密信封的短期盲寄存（最长 7 天），不读取消息正文。请导入节点离线签发、绑定本机设备的 JSON 授权；仅有地址不会生成占位凭据。',
                        style: Theme.of(context).textTheme.bodyMedium,
                      ),
                      const SizedBox(height: WeiYiSpacing.md),
                      Wrap(
                        spacing: WeiYiSpacing.sm,
                        runSpacing: WeiYiSpacing.sm,
                        children: <Widget>[
                          FilledButton.icon(
                            onPressed: _showImportBundleDialog,
                            icon: const Icon(Icons.file_open_outlined),
                            label: const Text('导入签发授权'),
                          ),
                          if (hasDefaults)
                            OutlinedButton(
                              key: const Key('remove_all_default_relays_button'),
                              onPressed: _confirmRemoveAllDefaults,
                              child: const Text('移除全部默认推荐驿站'),
                            ),
                        ],
                      ),
                    ],
                  ),
                ),
                const Divider(),

                if (relays.isEmpty)
                  Padding(
                    padding: const EdgeInsets.all(WeiYiSpacing.xl),
                    child: Text(
                      '当前没有配置任何驿站。请点击「添加自托管驿站」填入你自己的 HTTPS 驿站地址。',
                      textAlign: TextAlign.center,
                      style: Theme.of(context).textTheme.bodyMedium,
                    ),
                  )
                else
                  ...relays.map((relay) {
                    final healthText =
                        WeiYiCopy.relayHealthLabel(relay.healthStatus);
                    final syncText = WeiYiCopy.relaySyncLabel(relay.syncState);
                    final healthColor =
                        relay.healthStatus == RelayHealthStatus.healthy
                            ? colors.primary
                            : (relay.healthStatus == RelayHealthStatus.unknown
                                ? colors.textSecondary
                                : colors.warning);
                    final checking = _checkingIds.contains(relay.relayId);

                    return Column(
                      children: <Widget>[
                        Container(
                          color: colors.surface,
                          padding: const EdgeInsets.symmetric(
                            horizontal: WeiYiSpacing.lg,
                            vertical: WeiYiSpacing.md,
                          ),
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: <Widget>[
                              Row(
                                children: <Widget>[
                                  Expanded(
                                    child: Text(
                                      relay.displayName,
                                      softWrap: true,
                                      style: Theme.of(context)
                                          .textTheme
                                          .titleMedium,
                                    ),
                                  ),
                                  Switch(
                                    value: relay.enabled,
                                    onChanged: (val) => widget.controller
                                        .setRelayEnabled(
                                      relayId: relay.relayId,
                                      enabled: val,
                                    ),
                                  ),
                                ],
                              ),
                              Text(
                                relay.baseUrl,
                                softWrap: true,
                                style: Theme.of(context).textTheme.bodyMedium,
                              ),
                              const SizedBox(height: WeiYiSpacing.xs),
                              Wrap(
                                spacing: WeiYiSpacing.md,
                                runSpacing: 4,
                                children: <Widget>[
                                  Text(
                                    '健康状态：$healthText',
                                    style: TextStyle(
                                      fontSize: 14,
                                      fontWeight: FontWeight.w500,
                                      color: healthColor,
                                    ),
                                  ),
                                  Text(
                                    '同步状态：$syncText',
                                    style:
                                        Theme.of(context).textTheme.bodyMedium,
                                  ),
                                  if (relay.isDefaultRecommended)
                                    Text(
                                      '默认推荐（可移除）',
                                      style: Theme.of(context)
                                          .textTheme
                                          .bodyMedium,
                                    ),
                                ],
                              ),
                              const SizedBox(height: WeiYiSpacing.sm),
                              Wrap(
                                spacing: WeiYiSpacing.sm,
                                children: <Widget>[
                                  OutlinedButton(
                                    onPressed: checking
                                        ? null
                                        : () => _checkHealth(relay),
                                    child: Text(checking ? '自检中…' : '健康自检'),
                                  ),
                                  TextButton(
                                    style: TextButton.styleFrom(
                                      foregroundColor: colors.danger,
                                    ),
                                    onPressed: () => widget.controller
                                        .removeRelay(relay.relayId),
                                    child: const Text('移除节点'),
                                  ),
                                ],
                              ),
                            ],
                          ),
                        ),
                        const Divider(),
                      ],
                    );
                  }),
              ],
            ),
          ),
        );
      },
    );
  }
}
