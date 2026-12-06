import 'package:flutter/material.dart';

import '../models/status_copy.dart';
import '../models/weiyi_models.dart';
import '../state/app_controller.dart';
import '../theme/weiyi_theme.dart';
import '../widgets/avatar_badge.dart';
import '../widgets/offline_banner.dart';
import 'contact_detail_screen.dart';
import 'my_invite_code_screen.dart';
import 'scan_invite_screen.dart';

/// 联系人标签页：
/// - 顶部单列展示待处理加友/群邀请区（明确接受 / 拒绝，无人能替他人同意）；
/// - 下方展示已验证联系人列表（含等待连接、指纹变化或已拉黑明确标签）。
class ContactsTab extends StatelessWidget {
  const ContactsTab({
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
        final requests = controller.incomingRequests;
        final contacts = controller.contacts;

        return Scaffold(
          appBar: AppBar(
            title: const Text(WeiYiCopy.tabContacts),
            actions: <Widget>[
              IconButton(
                tooltip: '我的邀请二维码',
                icon: const Icon(Icons.qr_code_2_outlined),
                onPressed: () {
                  Navigator.of(context).push<void>(
                    MaterialPageRoute<void>(
                      builder: (_) =>
                          MyInviteCodeScreen(controller: controller),
                    ),
                  );
                },
              ),
              IconButton(
                tooltip: '扫一扫添加联系人',
                icon: const Icon(Icons.qr_code_scanner_outlined),
                onPressed: () {
                  Navigator.of(context).push<void>(
                    MaterialPageRoute<void>(
                      builder: (_) => ScanInviteScreen(controller: controller),
                    ),
                  );
                },
              ),
            ],
          ),
          body: Column(
            children: <Widget>[
              OfflineStatusBanner(isOffline: !controller.isOnline),
              Expanded(
                child: ListView(
                  children: <Widget>[
                    // 待处理加友与群邀请区（单列清晰）
                    if (requests.isNotEmpty) ...<Widget>[
                      Padding(
                        padding: const EdgeInsets.fromLTRB(
                          WeiYiSpacing.lg,
                          WeiYiSpacing.md,
                          WeiYiSpacing.lg,
                          WeiYiSpacing.sm,
                        ),
                        child: Text(
                          '待处理加友与群邀请（${requests.length}）',
                          style: Theme.of(context).textTheme.labelMedium,
                        ),
                      ),
                      ...requests.map(
                        (req) => _IncomingRequestRow(
                          request: req,
                          onRespond: (accept) async {
                            await controller.respondIncomingRequest(
                              requestId: req.requestId,
                              kind: req.kind,
                              accept: accept,
                            );
                          },
                        ),
                      ),
                      const Divider(),
                    ],
                    Padding(
                      padding: const EdgeInsets.fromLTRB(
                        WeiYiSpacing.lg,
                        WeiYiSpacing.md,
                        WeiYiSpacing.lg,
                        WeiYiSpacing.sm,
                      ),
                      child: Text(
                        '已验证联系人（${contacts.length}）',
                        style: Theme.of(context).textTheme.labelMedium,
                      ),
                    ),
                    if (contacts.isEmpty)
                      Padding(
                        padding: const EdgeInsets.all(WeiYiSpacing.xl),
                        child: Column(
                          children: <Widget>[
                            Text(
                              '还没有联系人',
                              style: Theme.of(context).textTheme.titleMedium,
                            ),
                            const SizedBox(height: WeiYiSpacing.sm),
                            Text(
                              '你可以点击右上角出示「我的邀请二维码」，或用「扫一扫 / 输入口令」添加已核对指纹的好友。',
                              textAlign: TextAlign.center,
                              style: Theme.of(context).textTheme.bodyMedium,
                            ),
                            const SizedBox(height: WeiYiSpacing.lg),
                            Wrap(
                              spacing: WeiYiSpacing.sm,
                              runSpacing: WeiYiSpacing.sm,
                              alignment: WrapAlignment.center,
                              children: <Widget>[
                                FilledButton.icon(
                                  onPressed: () {
                                    Navigator.of(context).push<void>(
                                      MaterialPageRoute<void>(
                                        builder: (_) => ScanInviteScreen(
                                          controller: controller,
                                        ),
                                      ),
                                    );
                                  },
                                  icon: const Icon(Icons.qr_code_scanner),
                                  label: const Text('扫一扫加好友'),
                                ),
                                OutlinedButton.icon(
                                  onPressed: () {
                                    Navigator.of(context).push<void>(
                                      MaterialPageRoute<void>(
                                        builder: (_) => MyInviteCodeScreen(
                                          controller: controller,
                                        ),
                                      ),
                                    );
                                  },
                                  icon: const Icon(Icons.qr_code_2),
                                  label: const Text('我的邀请名片'),
                                ),
                              ],
                            ),
                          ],
                        ),
                      )
                    else
                      ...contacts.map((contact) {
                        final statusLabel = _contactBadgeText(contact);
                        final statusColor = contact.blocked ||
                                contact.verificationState ==
                                    ContactVerificationState.fingerprintChanged
                            ? colors.danger
                            : (contact.verificationState ==
                                    ContactVerificationState.waitingConnection
                                ? colors.warning
                                : colors.textSecondary);
                        return Column(
                          children: <Widget>[
                            Material(
                              color: colors.surface,
                              child: ListTile(
                                minTileHeight: 68,
                                leading: AvatarBadge(label: contact.nickname),
                                title: Text(
                                  contact.nickname,
                                  softWrap: true,
                                  style: Theme.of(context).textTheme.titleMedium,
                                ),
                                subtitle: Text(
                                  statusLabel,
                                  style: TextStyle(
                                    fontSize: 14,
                                    color: statusColor,
                                  ),
                                ),
                                trailing: const Icon(Icons.chevron_right),
                                onTap: () {
                                  Navigator.of(context).push<void>(
                                    MaterialPageRoute<void>(
                                      builder: (_) => ContactDetailScreen(
                                        controller: controller,
                                        contactId: contact.contactId,
                                      ),
                                    ),
                                  );
                                },
                              ),
                            ),
                            const Divider(indent: 72),
                          ],
                        );
                      }),
                  ],
                ),
              ),
            ],
          ),
        );
      },
    );
  }

  String _contactBadgeText(ContactItem contact) {
    if (contact.blocked) {
      return '已拉黑（仅阻止私聊，不影响共同群）';
    }
    switch (contact.verificationState) {
      case ContactVerificationState.verified:
        return '已验证';
      case ContactVerificationState.waitingConnection:
        return WeiYiCopy.inviteWaitingConnection;
      case ContactVerificationState.fingerprintChanged:
        return '安全指纹已变化，需重新核对';
    }
  }
}

class _IncomingRequestRow extends StatelessWidget {
  const _IncomingRequestRow({
    required this.request,
    required this.onRespond,
  });

  final IncomingRequest request;
  final Future<void> Function(bool accept) onRespond;

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;
    final isGroupInvite = request.kind == IncomingRequestKind.groupInvite;
    final title = isGroupInvite
        ? '群邀请：${request.groupName ?? '未命名群聊'}'
        : '加友请求：${request.fromNickname}';
    final subtitle = isGroupInvite
        ? '邀请人：${request.fromNickname} · 指纹 ${request.fromFingerprint}'
        : '安全指纹：${request.fromFingerprint}';

    return Container(
      color: colors.surface,
      padding: const EdgeInsets.symmetric(
        horizontal: WeiYiSpacing.lg,
        vertical: WeiYiSpacing.md,
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Text(title, style: Theme.of(context).textTheme.titleMedium),
          const SizedBox(height: 4),
          Text(
            subtitle,
            softWrap: true,
            style: Theme.of(context).textTheme.bodyMedium,
          ),
          const SizedBox(height: WeiYiSpacing.sm),
          Wrap(
            spacing: WeiYiSpacing.sm,
            runSpacing: WeiYiSpacing.sm,
            children: <Widget>[
              FilledButton(
                onPressed: () => onRespond(true),
                child: const Text('接受'),
              ),
              OutlinedButton(
                onPressed: () => onRespond(false),
                child: const Text('拒绝'),
              ),
            ],
          ),
        ],
      ),
    );
  }
}
