import 'package:flutter/material.dart';

import '../models/status_copy.dart';
import '../models/weiyi_models.dart';
import '../state/app_controller.dart';
import '../theme/weiyi_theme.dart';
import '../widgets/avatar_badge.dart';
import '../widgets/invite_qr_card.dart';
import 'chat_screen.dart';

/// 联系人详情页：安全指纹核对、发消息、拉黑（明确说明不删对方记录且不退共同群）、删除联系人。
class ContactDetailScreen extends StatelessWidget {
  const ContactDetailScreen({
    super.key,
    required this.controller,
    required this.contactId,
  });

  final AppController controller;
  final String contactId;

  Future<void> _handleBlockToggle(
    BuildContext context,
    ContactItem contact,
  ) async {
    if (!contact.blocked) {
      final confirmed = await showDialog<bool>(
        context: context,
        builder: (dialogCtx) => AlertDialog(
          title: Text('拉黑「${contact.nickname}」'),
          content: const Text(WeiYiCopy.blockContactExplanation),
          actions: <Widget>[
            TextButton(
              onPressed: () => Navigator.of(dialogCtx).pop(false),
              child: const Text('取消'),
            ),
            FilledButton(
              key: const Key('confirm_block_contact_button'),
              onPressed: () => Navigator.of(dialogCtx).pop(true),
              child: const Text('确认拉黑'),
            ),
          ],
        ),
      );
      if (confirmed != true) {
        return;
      }
    }
    await controller.setContactBlocked(
      contactId: contact.contactId,
      blocked: !contact.blocked,
    );
  }

  Future<void> _handleDelete(BuildContext context, ContactItem contact) async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (dialogCtx) => AlertDialog(
        title: Text('删除联系人「${contact.nickname}」'),
        content: const Text(
          '删除后仅解除本机联系人关系，不会删除对方手机已存记录，也不会自动退出共同群聊。',
        ),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(dialogCtx).pop(false),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(dialogCtx).pop(true),
            child: const Text('删除联系人'),
          ),
        ],
      ),
    );
    if (confirmed == true) {
      await controller.deleteContact(contact.contactId);
      if (context.mounted) {
        Navigator.of(context).pop();
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;

    return ListenableBuilder(
      listenable: controller,
      builder: (context, _) {
        final contact = controller.findContact(contactId);
        if (contact == null) {
          return Scaffold(
            appBar: AppBar(title: const Text('联系人详情')),
            body: const Center(child: Text('联系人已不存在')),
          );
        }

        return Scaffold(
          appBar: AppBar(title: const Text('联系人详情')),
          body: SafeArea(
            child: SingleChildScrollView(
              padding: const EdgeInsets.all(WeiYiSpacing.lg),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: <Widget>[
                  Row(
                    children: <Widget>[
                      AvatarBadge(label: contact.nickname, size: 52),
                      const SizedBox(width: WeiYiSpacing.md),
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: <Widget>[
                            Text(
                              contact.nickname,
                              softWrap: true,
                              style: Theme.of(context).textTheme.titleLarge,
                            ),
                            const SizedBox(height: 2),
                            Text(
                              contact.blocked
                                  ? '已拉黑（仅阻止新私聊）'
                                  : switch (contact.verificationState) {
                                      ContactVerificationState.verified =>
                                        '身份指纹已验证',
                                      ContactVerificationState
                                            .waitingConnection =>
                                        WeiYiCopy.inviteWaitingConnection,
                                      ContactVerificationState
                                            .fingerprintChanged =>
                                        '安全指纹已变化，需重新核对',
                                    },
                              style: Theme.of(context).textTheme.bodyMedium,
                            ),
                          ],
                        ),
                      ),
                    ],
                  ),
                  const SizedBox(height: WeiYiSpacing.lg),
                  if (contact.verificationState ==
                      ContactVerificationState.fingerprintChanged) ...<Widget>[
                    Container(
                      width: double.infinity,
                      padding: const EdgeInsets.all(WeiYiSpacing.md),
                      decoration: BoxDecoration(
                        color: colors.dangerSurface,
                        borderRadius: BorderRadius.circular(10),
                        border: Border.all(color: colors.danger),
                      ),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: <Widget>[
                          Text(
                            '对方设备安全指纹已变化，已暂停自动向该联系人发送新消息。请通过当面或语音核对下方指纹后确认。',
                            style: TextStyle(
                              fontSize: 14,
                              color: colors.danger,
                            ),
                          ),
                          const SizedBox(height: WeiYiSpacing.sm),
                          FilledButton(
                            onPressed: () => controller
                                .confirmContactFingerprint(contact.contactId),
                            child: const Text('已当面核对，确认新指纹'),
                          ),
                        ],
                      ),
                    ),
                    const SizedBox(height: WeiYiSpacing.lg),
                  ],
                  SafetyFingerprintBox(
                    title: '对方安全指纹',
                    fingerprint: contact.safetyFingerprint,
                  ),
                  if (controller.identity != null) ...<Widget>[
                    const SizedBox(height: WeiYiSpacing.md),
                    SafetyFingerprintBox(
                      title: '本机安全指纹',
                      fingerprint: controller.identity!.safetyFingerprint,
                    ),
                  ],
                  if (contact.relayEndpoints.isNotEmpty) ...<Widget>[
                    const SizedBox(height: WeiYiSpacing.lg),
                    Text(
                      '对方收件驿站',
                      style: Theme.of(context).textTheme.titleMedium,
                    ),
                    const SizedBox(height: WeiYiSpacing.xs),
                    ...contact.relayEndpoints.map(
                      (url) => Padding(
                        padding: const EdgeInsets.symmetric(vertical: 2),
                        child: Text(
                          url,
                          softWrap: true,
                          style: Theme.of(context).textTheme.bodyMedium,
                        ),
                      ),
                    ),
                  ],
                  const SizedBox(height: WeiYiSpacing.xl),
                  SizedBox(
                    width: double.infinity,
                    child: FilledButton(
                      onPressed: contact.blocked ||
                              contact.verificationState !=
                                  ContactVerificationState.verified
                          ? null
                          : () async {
                              final conv = await controller
                                  .openDirectChat(contact.contactId);
                              if (context.mounted) {
                                await Navigator.of(context).push<void>(
                                  MaterialPageRoute<void>(
                                    builder: (_) => ChatScreen(
                                      controller: controller,
                                      conversationId: conv.conversationId,
                                    ),
                                  ),
                                );
                              }
                            },
                      child: const Text('发送私聊消息'),
                    ),
                  ),
                  const SizedBox(height: WeiYiSpacing.md),
                  SizedBox(
                    width: double.infinity,
                    child: OutlinedButton(
                      key: const Key('block_contact_button'),
                      onPressed: () => _handleBlockToggle(context, contact),
                      child: Text(contact.blocked ? '解除拉黑' : '拉黑联系人'),
                    ),
                  ),
                  const SizedBox(height: WeiYiSpacing.xs),
                  Text(
                    WeiYiCopy.blockContactExplanation,
                    style: Theme.of(context).textTheme.bodyMedium,
                  ),
                  const SizedBox(height: WeiYiSpacing.lg),
                  SizedBox(
                    width: double.infinity,
                    child: OutlinedButton(
                      style: OutlinedButton.styleFrom(
                        foregroundColor: colors.danger,
                        side: BorderSide(color: colors.danger),
                      ),
                      onPressed: () => _handleDelete(context, contact),
                      child: const Text('删除联系人'),
                    ),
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
