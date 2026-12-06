import 'package:flutter/material.dart';

import '../ffi/weiyi_core_client.dart';
import '../models/status_copy.dart';
import '../models/weiyi_models.dart';
import '../state/app_controller.dart';
import '../theme/weiyi_theme.dart';
import '../widgets/avatar_badge.dart';
import '../widgets/invite_qr_card.dart';

/// 扫码/输口令后的名片确认页。
///
/// 展示：对方昵称、双方可核对安全指纹、收件节点摘要、“添加联系人”按钮。
/// - 已用/过期邀请明确建议对方刷新；
/// - 离线时提交加友明确显示“等待连接”，绝不提前标“已验证”。
class ContactCardConfirmScreen extends StatefulWidget {
  const ContactCardConfirmScreen({
    super.key,
    required this.controller,
    required this.inviteCard,
  });

  final AppController controller;
  final ParsedInviteCard inviteCard;

  @override
  State<ContactCardConfirmScreen> createState() =>
      _ContactCardConfirmScreenState();
}

class _ContactCardConfirmScreenState extends State<ContactCardConfirmScreen> {
  bool _submitting = false;
  String? _statusNotice;
  bool _isError = false;

  Future<void> _confirmAdd() async {
    setState(() {
      _submitting = true;
      _statusNotice = null;
      _isError = false;
    });
    try {
      final contact = await widget.controller.confirmAddContact(
        widget.inviteCard.rawToken,
      );
      if (!mounted) {
        return;
      }
      if (contact.verificationState ==
          ContactVerificationState.waitingConnection) {
        setState(() {
          _statusNotice = '已保存待确认联系请求，当前处于离线状态：${WeiYiCopy.inviteWaitingConnection}。联网完成握手前不会标记为“已验证”。';
          _isError = false;
        });
      } else {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('已添加联系人「${contact.nickname}」')),
        );
        Navigator.of(context).pop(true);
      }
    } on WeiYiCoreException catch (e) {
      if (mounted) {
        setState(() {
          _isError = true;
          _statusNotice = (e.isInviteExpired || e.isInviteUsed)
              ? WeiYiCopy.inviteExpiredSuggestion
              : e.message;
        });
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _isError = true;
          _statusNotice = '添加联系人失败：$e';
        });
      }
    } finally {
      if (mounted) {
        setState(() {
          _submitting = false;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;
    final card = widget.inviteCard;
    final isExpiredOrUsed = card.status == InviteParseStatus.expired ||
        card.status == InviteParseStatus.alreadyUsed;
    final isOffline = !widget.controller.isOnline;

    return Scaffold(
      appBar: AppBar(
        title: const Text('核对联系人名片'),
      ),
      body: SafeArea(
        child: SingleChildScrollView(
          padding: const EdgeInsets.all(WeiYiSpacing.lg),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              if (isExpiredOrUsed) ...<Widget>[
                Container(
                  width: double.infinity,
                  padding: const EdgeInsets.all(WeiYiSpacing.md),
                  decoration: BoxDecoration(
                    color: colors.dangerSurface,
                    borderRadius: BorderRadius.circular(10),
                    border: Border.all(color: colors.danger),
                  ),
                  child: Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: <Widget>[
                      Icon(Icons.history_toggle_off, color: colors.danger),
                      const SizedBox(width: WeiYiSpacing.sm),
                      Expanded(
                        child: Text(
                          card.errorMessage ?? WeiYiCopy.inviteExpiredSuggestion,
                          style: TextStyle(fontSize: 14, color: colors.danger),
                        ),
                      ),
                    ],
                  ),
                ),
                const SizedBox(height: WeiYiSpacing.lg),
              ],
              if (isOffline && !isExpiredOrUsed) ...<Widget>[
                Container(
                  width: double.infinity,
                  padding: const EdgeInsets.all(WeiYiSpacing.md),
                  decoration: BoxDecoration(
                    color: colors.warningSurface,
                    borderRadius: BorderRadius.circular(10),
                    border: Border.all(color: colors.divider),
                  ),
                  child: Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: <Widget>[
                      Icon(Icons.cloud_off_outlined, color: colors.warning),
                      const SizedBox(width: WeiYiSpacing.sm),
                      Expanded(
                        child: Text(
                          '当前离线：你可以先核对安全指纹。点击“添加联系人”后会进入「${WeiYiCopy.inviteWaitingConnection}」状态，绝不会提前标记为已验证。',
                          style: TextStyle(fontSize: 14, color: colors.warning),
                        ),
                      ),
                    ],
                  ),
                ),
                const SizedBox(height: WeiYiSpacing.lg),
              ],
              Row(
                children: <Widget>[
                  AvatarBadge(label: card.peerNickname ?? '微'),
                  const SizedBox(width: WeiYiSpacing.md),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: <Widget>[
                        Text(
                          card.peerNickname ?? '未知联系人',
                          softWrap: true,
                          style: Theme.of(context).textTheme.titleLarge,
                        ),
                        if (card.expiresAtMs != null && card.expiresAtMs! > 0)
                          Text(
                            '邀请有效期至 ${WeiYiCopy.formatFullDateTime(card.expiresAtMs!)}',
                            style: Theme.of(context).textTheme.bodyMedium,
                          ),
                      ],
                    ),
                  ),
                ],
              ),
              const SizedBox(height: WeiYiSpacing.lg),
              SafetyFingerprintBox(
                title: '对方安全指纹',
                fingerprint: card.peerFingerprint ?? '未提供',
              ),
              const SizedBox(height: WeiYiSpacing.md),
              SafetyFingerprintBox(
                title: '本机安全指纹（请与对方屏幕核对）',
                fingerprint: card.localFingerprint ??
                    widget.controller.identity?.safetyFingerprint ??
                    '未生成',
              ),
              const SizedBox(height: WeiYiSpacing.lg),
              Text(
                '对方收件节点摘要',
                style: Theme.of(context).textTheme.titleMedium,
              ),
              const SizedBox(height: WeiYiSpacing.xs),
              if (card.relaySummary.isEmpty)
                Text(
                  '未附带收件节点摘要',
                  style: Theme.of(context).textTheme.bodyMedium,
                )
              else
                ...card.relaySummary.map(
                  (relay) => Padding(
                    padding: const EdgeInsets.symmetric(vertical: 4),
                    child: Row(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: <Widget>[
                        Icon(
                          Icons.dns_outlined,
                          size: 18,
                          color: colors.textSecondary,
                        ),
                        const SizedBox(width: WeiYiSpacing.sm),
                        Expanded(
                          child: Text(
                            relay,
                            softWrap: true,
                            style: Theme.of(context).textTheme.bodyLarge,
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              if (_statusNotice != null) ...<Widget>[
                const SizedBox(height: WeiYiSpacing.lg),
                Container(
                  width: double.infinity,
                  padding: const EdgeInsets.all(WeiYiSpacing.md),
                  decoration: BoxDecoration(
                    color: _isError
                        ? colors.dangerSurface
                        : colors.warningSurface,
                    borderRadius: BorderRadius.circular(10),
                  ),
                  child: Text(
                    _statusNotice!,
                    style: TextStyle(
                      fontSize: 14,
                      color: _isError ? colors.danger : colors.warning,
                    ),
                  ),
                ),
              ],
              const SizedBox(height: WeiYiSpacing.xl),
              SizedBox(
                width: double.infinity,
                child: FilledButton(
                  key: const Key('confirm_add_contact_button'),
                  onPressed:
                      (!card.isActionable || _submitting) ? null : _confirmAdd,
                  child: _submitting
                      ? const SizedBox(
                          width: 20,
                          height: 20,
                          child: CircularProgressIndicator(strokeWidth: 2),
                        )
                      : Text(
                          isOffline
                              ? '添加联系人（${WeiYiCopy.inviteWaitingConnection}）'
                              : '添加联系人',
                        ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
