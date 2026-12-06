import 'dart:async';

import 'package:flutter/material.dart';

import '../ffi/weiyi_core_client.dart';
import '../models/status_copy.dart';
import '../models/weiyi_models.dart';
import '../state/app_controller.dart';
import '../theme/weiyi_theme.dart';
import '../widgets/avatar_badge.dart';

/// 屏幕 4：群详情页。
///
/// - 展示群主、已加入成员列表与 20 人名额计数；
/// - “待处理邀请”区块仅群主可见（群主可邀请、取消待处理邀请、移除成员）；
/// - 移除成员弹窗必须写明对象姓名与“无法删除对方手机已存记录”；
/// - 普通成员只有退出群聊按钮，确认后本机立即禁发并标记“退群待生效”；
/// - 群主尚有其他成员时退出按钮禁用，并明确说明首版不支持群主退群或转让。
class GroupDetailsScreen extends StatefulWidget {
  const GroupDetailsScreen({
    super.key,
    required this.controller,
    required this.groupId,
  });

  final AppController controller;
  final String groupId;

  @override
  State<GroupDetailsScreen> createState() => _GroupDetailsScreenState();
}

class _GroupDetailsScreenState extends State<GroupDetailsScreen> {
  GroupDetailInfo? _detail;
  bool _loading = true;
  String? _error;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  @override
  void didUpdateWidget(covariant GroupDetailsScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.groupId != widget.groupId) {
      _detail = null;
      _error = null;
      unawaited(_load());
    }
  }

  Future<void> _load() async {
    setState(() {
      _loading = true;
      _error = null;
    });
    try {
      final info = await widget.controller.getGroupDetail(widget.groupId);
      if (mounted) {
        setState(() {
          _detail = info;
        });
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _error = '读取群详情失败：$e';
        });
      }
    } finally {
      if (mounted) {
        setState(() {
          _loading = false;
        });
      }
    }
  }

  Future<void> _inviteMoreMembers(GroupDetailInfo detail) async {
    if (detail.remainingSlots <= 0) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text('群成员已达 20 人上限（含群主及待处理邀请预留名额）'),
        ),
      );
      return;
    }

    final existingAccountIds = <String>{
      ...detail.members.map((m) => m.accountId),
      ...detail.pendingInvites.map((p) => p.targetAccountId),
    };
    final candidates = widget.controller.verifiedContacts
        .where((c) => !existingAccountIds.contains(c.contactId))
        .toList();

    if (candidates.isEmpty) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('没有更多可邀请的已验证联系人')),
      );
      return;
    }

    final chosen = <String>{};
    final confirmed = await showModalBottomSheet<List<String>>(
      context: context,
      isScrollControlled: true,
      builder: (sheetCtx) {
        return StatefulBuilder(
          builder: (ctx, setSheetState) {
            return SafeArea(
              child: ConstrainedBox(
                constraints: BoxConstraints(
                  maxHeight: MediaQuery.sizeOf(ctx).height * 0.72,
                ),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: <Widget>[
                    Padding(
                      padding: const EdgeInsets.fromLTRB(
                        WeiYiSpacing.lg,
                        WeiYiSpacing.lg,
                        WeiYiSpacing.lg,
                        WeiYiSpacing.sm,
                      ),
                      child: Row(
                        children: <Widget>[
                          Expanded(
                            child: Text(
                              '邀请新成员（剩余 ${detail.remainingSlots - chosen.length} 个名额）',
                              style: Theme.of(ctx).textTheme.titleMedium,
                            ),
                          ),
                          TextButton(
                            onPressed: chosen.isEmpty
                                ? null
                                : () => Navigator.of(ctx).pop(chosen.toList()),
                            child: const Text('发送邀请'),
                          ),
                        ],
                      ),
                    ),
                    const Divider(),
                    Flexible(
                      child: ListView.builder(
                        shrinkWrap: true,
                        itemCount: candidates.length,
                        itemBuilder: (context, index) {
                          final c = candidates[index];
                          final isPicked = chosen.contains(c.contactId);
                          final reached = chosen.length >= detail.remainingSlots;
                          return CheckboxListTile(
                            value: isPicked,
                            onChanged: (!isPicked && reached)
                                ? null
                                : (_) {
                                    setSheetState(() {
                                      if (isPicked) {
                                        chosen.remove(c.contactId);
                                      } else {
                                        chosen.add(c.contactId);
                                      }
                                    });
                                  },
                            secondary: AvatarBadge(label: c.nickname),
                            title: Text(c.nickname),
                          );
                        },
                      ),
                    ),
                  ],
                ),
              ),
            );
          },
        );
      },
    );

    if (confirmed != null && confirmed.isNotEmpty) {
      try {
        await widget.controller.inviteGroupMembers(
          groupId: widget.groupId,
          contactIds: confirmed,
        );
        await _load();
      } on WeiYiCoreException catch (e) {
        if (mounted) {
          ScaffoldMessenger.of(context).showSnackBar(
            SnackBar(content: Text(e.message)),
          );
        }
      }
    }
  }

  Future<void> _confirmRemoveMember(GroupMemberItem member) async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (dialogCtx) => AlertDialog(
        title: Text('移除成员「${member.nickname}」'),
        content: Text(WeiYiCopy.removeMemberExplanation(member.nickname)),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(dialogCtx).pop(false),
            child: const Text('取消'),
          ),
          FilledButton(
            key: Key('confirm_remove_member_${member.accountId}'),
            onPressed: () => Navigator.of(dialogCtx).pop(true),
            child: const Text('确认移除'),
          ),
        ],
      ),
    );
    if (confirmed == true) {
      try {
        await widget.controller.removeGroupMember(
          groupId: widget.groupId,
          targetAccountId: member.accountId,
        );
        await _load();
      } on WeiYiCoreException catch (e) {
        if (mounted) {
          ScaffoldMessenger.of(context).showSnackBar(
            SnackBar(content: Text(e.message)),
          );
        }
      }
    }
  }

  Future<void> _confirmLeaveGroup(GroupDetailInfo detail) async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (dialogCtx) => AlertDialog(
        title: const Text('退出群聊'),
        content: const Text(
          '确认退出该群聊吗？确认后本机将立即停止发送新消息并标记为「退群待生效」，待群主完成成员变更后正式退出；本机历史记录仍会保留。',
        ),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(dialogCtx).pop(false),
            child: const Text('取消'),
          ),
          FilledButton(
            key: const Key('confirm_leave_group_button'),
            onPressed: () => Navigator.of(dialogCtx).pop(true),
            child: const Text('确认退出'),
          ),
        ],
      ),
    );
    if (confirmed == true) {
      try {
        await widget.controller.leaveGroup(widget.groupId);
        await _load();
      } on WeiYiCoreException catch (e) {
        if (mounted) {
          ScaffoldMessenger.of(context).showSnackBar(
            SnackBar(content: Text(e.message)),
          );
        }
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;

    return Scaffold(
      appBar: AppBar(title: const Text('群详情')),
      body: SafeArea(
        child: _loading
            ? const Center(child: CircularProgressIndicator())
            : _error != null || _detail == null
                ? Center(
                    child: Padding(
                      padding: const EdgeInsets.all(WeiYiSpacing.lg),
                      child: Text(
                        _error ?? '无法加载群详情',
                        style: TextStyle(color: colors.danger),
                      ),
                    ),
                  )
                : _buildContent(context, colors, _detail!),
      ),
    );
  }

  Widget _buildContent(
    BuildContext context,
    WeiYiColors colors,
    GroupDetailInfo detail,
  ) {
    final ownerHasOtherMembers =
        detail.isSelfOwner && (detail.members.length > 1 || detail.pendingInvites.isNotEmpty);

    return ListView(
      padding: const EdgeInsets.only(bottom: WeiYiSpacing.xxl),
      children: <Widget>[
        Container(
          color: colors.surface,
          padding: const EdgeInsets.all(WeiYiSpacing.lg),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              Text(
                detail.name,
                softWrap: true,
                style: Theme.of(context).textTheme.titleLarge,
              ),
              const SizedBox(height: WeiYiSpacing.xs),
              Text(
                WeiYiCopy.groupQuotaLabel(
                  selectedOrJoinedCount: detail.members.length,
                  pendingInviteCount:
                      detail.isSelfOwner ? detail.pendingInvites.length : 0,
                ),
                style: Theme.of(context).textTheme.bodyMedium,
              ),
              if (detail.membershipState ==
                  GroupMembershipState.leavingPending) ...<Widget>[
                const SizedBox(height: WeiYiSpacing.sm),
                Container(
                  width: double.infinity,
                  padding: const EdgeInsets.all(WeiYiSpacing.sm),
                  decoration: BoxDecoration(
                    color: colors.warningSurface,
                    borderRadius: BorderRadius.circular(8),
                  ),
                  child: Row(
                    children: <Widget>[
                      Icon(Icons.hourglass_top, size: 18, color: colors.warning),
                      const SizedBox(width: WeiYiSpacing.sm),
                      Expanded(
                        child: Text(
                          '${WeiYiCopy.groupLeavePending}：本机已停发新消息，等待群主提交移除。',
                          style: TextStyle(fontSize: 14, color: colors.warning),
                        ),
                      ),
                    ],
                  ),
                ),
              ],
            ],
          ),
        ),
        const Divider(),

        // 已加入成员列表
        Padding(
          padding: const EdgeInsets.fromLTRB(
            WeiYiSpacing.lg,
            WeiYiSpacing.lg,
            WeiYiSpacing.lg,
            WeiYiSpacing.sm,
          ),
          child: Row(
            children: <Widget>[
              Expanded(
                child: Text(
                  '已加入成员（${detail.members.length}）',
                  style: Theme.of(context).textTheme.labelMedium,
                ),
              ),
              if (detail.isSelfOwner)
                TextButton.icon(
                  key: const Key('group_invite_members_button'),
                  onPressed: detail.remainingSlots > 0
                      ? () => _inviteMoreMembers(detail)
                      : null,
                  icon: const Icon(Icons.person_add_alt_1_outlined, size: 18),
                  label: Text(
                    detail.remainingSlots > 0 ? '邀请成员' : '已满 20 人',
                  ),
                ),
            ],
          ),
        ),
        ...detail.members.map(
          (member) => Column(
            children: <Widget>[
              Material(
                color: colors.surface,
                child: ListTile(
                  minTileHeight: 64,
                  leading: AvatarBadge(label: member.nickname),
                  title: Row(
                    children: <Widget>[
                      Flexible(
                        child: Text(
                          member.isSelf
                              ? '${member.nickname}（我）'
                              : member.nickname,
                          softWrap: true,
                          style: Theme.of(context).textTheme.bodyLarge,
                        ),
                      ),
                      if (member.isOwner) ...<Widget>[
                        const SizedBox(width: WeiYiSpacing.sm),
                        Container(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 6,
                            vertical: 2,
                          ),
                          decoration: BoxDecoration(
                            color: colors.selfBubble,
                            borderRadius: BorderRadius.circular(6),
                          ),
                          child: Text(
                            '群主',
                            style: TextStyle(
                              fontSize: 12,
                              fontWeight: FontWeight.w600,
                              color: colors.primary,
                            ),
                          ),
                        ),
                      ],
                    ],
                  ),
                  subtitle: Text(
                    '安全指纹：${member.safetyFingerprint}',
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: Theme.of(context).textTheme.bodyMedium,
                  ),
                  trailing: (detail.isSelfOwner && !member.isOwner)
                      ? TextButton(
                          key: Key('remove_member_btn_${member.accountId}'),
                          style: TextButton.styleFrom(
                            foregroundColor: colors.danger,
                          ),
                          onPressed: () => _confirmRemoveMember(member),
                          child: const Text('移除'),
                        )
                      : null,
                ),
              ),
              const Divider(indent: 72),
            ],
          ),
        ),

        // 待处理邀请列表：严格仅群主可见
        if (detail.isSelfOwner) ...<Widget>[
          Padding(
            padding: const EdgeInsets.fromLTRB(
              WeiYiSpacing.lg,
              WeiYiSpacing.lg,
              WeiYiSpacing.lg,
              WeiYiSpacing.sm,
            ),
            child: Text(
              '待处理邀请（仅群主可见，${detail.pendingInvites.length}）',
              key: const Key('owner_pending_invites_section'),
              style: Theme.of(context).textTheme.labelMedium,
            ),
          ),
          if (detail.pendingInvites.isEmpty)
            Container(
              color: colors.surface,
              padding: const EdgeInsets.all(WeiYiSpacing.lg),
              child: Text(
                '当前没有待处理邀请',
                style: Theme.of(context).textTheme.bodyMedium,
              ),
            )
          else
            ...detail.pendingInvites.map(
              (inv) => Column(
                children: <Widget>[
                  Material(
                    color: colors.surface,
                    child: ListTile(
                      minTileHeight: 64,
                      leading: AvatarBadge(label: inv.targetNickname),
                      title: Text(inv.targetNickname),
                      subtitle: Text(
                        '等待对方确认 · 截止至 ${WeiYiCopy.formatFullDateTime(inv.expiresAtMs)}',
                        style: Theme.of(context).textTheme.bodyMedium,
                      ),
                      trailing: TextButton(
                        onPressed: () async {
                          await widget.controller.cancelGroupPendingInvite(
                            groupId: widget.groupId,
                            inviteId: inv.inviteId,
                          );
                          await _load();
                        },
                        child: const Text('取消邀请'),
                      ),
                    ),
                  ),
                  const Divider(indent: 72),
                ],
              ),
            ),
        ],

        // 退出群聊区块（群主尚有其他成员时明确禁用并说明原因）
        Padding(
          padding: const EdgeInsets.all(WeiYiSpacing.lg),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              SizedBox(
                width: double.infinity,
                child: OutlinedButton(
                  key: const Key('leave_group_button'),
                  style: OutlinedButton.styleFrom(
                    foregroundColor: colors.danger,
                    side: BorderSide(
                      color: (detail.canSelfLeave)
                          ? colors.danger
                          : colors.divider,
                    ),
                  ),
                  onPressed: detail.canSelfLeave
                      ? () => _confirmLeaveGroup(detail)
                      : null,
                  child: Text(
                    detail.membershipState == GroupMembershipState.leavingPending
                        ? WeiYiCopy.groupLeavePending
                        : '退出群聊',
                  ),
                ),
              ),
              if (ownerHasOtherMembers) ...<Widget>[
                const SizedBox(height: WeiYiSpacing.sm),
                Text(
                  WeiYiCopy.groupOwnerCannotLeave,
                  key: const Key('owner_leave_disabled_reason'),
                  style: Theme.of(context).textTheme.bodyMedium,
                ),
              ],
            ],
          ),
        ),
      ],
    );
  }
}
