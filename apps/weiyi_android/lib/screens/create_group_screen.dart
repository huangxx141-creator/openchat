import 'package:flutter/material.dart';

import '../ffi/weiyi_core_client.dart';
import '../models/status_copy.dart';
import '../models/weiyi_models.dart';
import '../state/app_controller.dart';
import '../theme/weiyi_theme.dart';
import '../widgets/avatar_badge.dart';

/// 屏幕 4：发起群聊页。
///
/// - 仅允许从已验证且未拉黑的联系人中勾选；
/// - 实时显示 20 人名额上限（含群主及待处理邀请预留名额）；
/// - 超过 19 位被邀请人（即总计 20 人）时明确阻止勾选并提示。
class CreateGroupScreen extends StatefulWidget {
  const CreateGroupScreen({
    super.key,
    required this.controller,
  });

  final AppController controller;

  @override
  State<CreateGroupScreen> createState() => _CreateGroupScreenState();
}

class _CreateGroupScreenState extends State<CreateGroupScreen> {
  final TextEditingController _nameController = TextEditingController();
  final Set<String> _selectedIds = <String>{};
  bool _submitting = false;
  String? _limitWarning;

  static const int _maxSelectableContacts = kWeiYiGroupMemberLimit - 1; // 含群主共 20 人

  @override
  void dispose() {
    _nameController.dispose();
    super.dispose();
  }

  void _toggleContact(ContactItem contact) {
    setState(() {
      if (_selectedIds.contains(contact.contactId)) {
        _selectedIds.remove(contact.contactId);
        _limitWarning = null;
      } else {
        if (_selectedIds.length >= _maxSelectableContacts) {
          _limitWarning =
              '已达 $kWeiYiGroupMemberLimit 人上限（含群主及待处理邀请预留名额），无法继续勾选第 ${kWeiYiGroupMemberLimit + 1} 人。';
          return;
        }
        _selectedIds.add(contact.contactId);
        _limitWarning = null;
      }
    });
  }

  Future<void> _submit() async {
    final name = _nameController.text.trim();
    if (name.isEmpty) {
      setState(() {
        _limitWarning = '请输入群名称';
      });
      return;
    }
    if (_selectedIds.isEmpty) {
      setState(() {
        _limitWarning = '请至少选择 1 位已验证联系人';
      });
      return;
    }
    setState(() {
      _submitting = true;
      _limitWarning = null;
    });
    try {
      final created = await widget.controller.createGroup(
        name: name,
        memberContactIds: _selectedIds.toList(),
      );
      if (mounted) {
        Navigator.of(context).pop<ConversationSummary>(created);
      }
    } on WeiYiCoreException catch (e) {
      if (mounted) {
        setState(() {
          _limitWarning = e.message;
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
    final verified = widget.controller.verifiedContacts;
    final totalReserved = 1 + _selectedIds.length; // 群主 + 已勾选待邀请人
    final atLimit = totalReserved >= kWeiYiGroupMemberLimit;

    return Scaffold(
      appBar: AppBar(
        title: const Text(WeiYiCopy.menuCreateGroup),
        actions: <Widget>[
          Padding(
            padding: const EdgeInsets.only(right: WeiYiSpacing.sm),
            child: TextButton(
              key: const Key('create_group_submit_button'),
              onPressed: _submitting ? null : _submit,
              child: const Text('创建'),
            ),
          ),
        ],
      ),
      body: SafeArea(
        child: Column(
          children: <Widget>[
            Padding(
              padding: const EdgeInsets.all(WeiYiSpacing.lg),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: <Widget>[
                  TextField(
                    key: const Key('create_group_name_field'),
                    controller: _nameController,
                    maxLength: 40,
                    decoration: const InputDecoration(
                      labelText: '群名称',
                      hintText: '输入群名称（例如：周末徒步小队）',
                    ),
                  ),
                  const SizedBox(height: WeiYiSpacing.xs),
                  Semantics(
                    liveRegion: true,
                    child: Row(
                      children: <Widget>[
                        Icon(
                          atLimit ? Icons.info : Icons.groups_outlined,
                          size: 18,
                          color: atLimit ? colors.warning : colors.primary,
                        ),
                        const SizedBox(width: WeiYiSpacing.sm),
                        Expanded(
                          child: Text(
                            WeiYiCopy.groupQuotaLabel(
                              selectedOrJoinedCount: 1,
                              pendingInviteCount: _selectedIds.length,
                            ),
                            key: const Key('group_quota_indicator'),
                            style: TextStyle(
                              fontSize: 14,
                              fontWeight: FontWeight.w500,
                              color: atLimit
                                  ? colors.warning
                                  : colors.textSecondary,
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
                  if (_limitWarning != null) ...<Widget>[
                    const SizedBox(height: WeiYiSpacing.sm),
                    Container(
                      width: double.infinity,
                      padding: const EdgeInsets.all(WeiYiSpacing.sm),
                      decoration: BoxDecoration(
                        color: colors.warningSurface,
                        borderRadius: BorderRadius.circular(8),
                        border: Border.all(color: colors.warning),
                      ),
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
                              _limitWarning!,
                              key: const Key('group_limit_warning_text'),
                              style: TextStyle(
                                fontSize: 14,
                                color: colors.warning,
                              ),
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
            Expanded(
              child: verified.isEmpty
                  ? Center(
                      child: Padding(
                        padding: const EdgeInsets.all(WeiYiSpacing.xl),
                        child: Text(
                          '暂无可邀请的已验证联系人。建群仅支持从已验证联系人中选择。',
                          textAlign: TextAlign.center,
                          style: Theme.of(context).textTheme.bodyMedium,
                        ),
                      ),
                    )
                  : ListView.separated(
                      key: const Key('create_group_contacts_list'),
                      itemCount: verified.length,
                      separatorBuilder: (_, __) => const Divider(indent: 72),
                      itemBuilder: (context, index) {
                        final contact = verified[index];
                        final selected = _selectedIds.contains(contact.contactId);
                        return CheckboxListTile(
                          key: Key('select_contact_${contact.contactId}'),
                          value: selected,
                          onChanged: (_) => _toggleContact(contact),
                          controlAffinity: ListTileControlAffinity.trailing,
                          secondary: AvatarBadge(label: contact.nickname),
                          title: Text(
                            contact.nickname,
                            softWrap: true,
                            style: Theme.of(context).textTheme.bodyLarge,
                          ),
                          subtitle: const Text('已验证联系人'),
                        );
                      },
                    ),
            ),
          ],
        ),
      ),
    );
  }
}
