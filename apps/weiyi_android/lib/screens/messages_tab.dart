import 'dart:async';

import 'package:flutter/material.dart';

import '../models/status_copy.dart';
import '../models/weiyi_models.dart';
import '../state/app_controller.dart';
import '../theme/weiyi_theme.dart';
import '../widgets/avatar_badge.dart';
import '../widgets/envelope_fold_mark.dart';
import '../widgets/offline_banner.dart';
import 'chat_screen.dart';
import 'create_group_screen.dart';
import 'scan_invite_screen.dart';

enum _PlusMenuAction {
  newDirectChat,
  createGroup,
  scanQr,
}

/// 屏幕 2：消息列表页。
///
/// - 右上角“＋”菜单严格只包含：新建单聊、发起群聊、扫一扫；
/// - 断网时仅在顶部用一行状态条显示“离线，消息会在联网后发送”，绝不遮挡历史；
/// - 列表首行固定本地搜索框（仅在本地加密库中执行），下方混排单聊与群聊（群消息补上发言人名字）。
class MessagesTab extends StatefulWidget {
  const MessagesTab({
    super.key,
    required this.controller,
  });

  final AppController controller;

  @override
  State<MessagesTab> createState() => _MessagesTabState();
}

class _MessagesTabState extends State<MessagesTab> {
  final TextEditingController _searchController = TextEditingController();
  String _searchQuery = '';
  List<LocalSearchHit> _searchHits = const <LocalSearchHit>[];
  bool _searching = false;
  Timer? _debounce;

  @override
  void dispose() {
    _debounce?.cancel();
    _searchController.dispose();
    super.dispose();
  }

  void _onSearchChanged(String value) {
    setState(() {
      _searchQuery = value;
    });
    _debounce?.cancel();
    if (value.trim().isEmpty) {
      setState(() {
        _searchHits = const <LocalSearchHit>[];
        _searching = false;
      });
      return;
    }
    _debounce = Timer(const Duration(milliseconds: 180), () async {
      setState(() {
        _searching = true;
      });
      try {
        final hits = await widget.controller.searchLocalMessages(value.trim());
        if (mounted && _searchQuery == value) {
          setState(() {
            _searchHits = hits;
          });
        }
      } finally {
        if (mounted && _searchQuery == value) {
          setState(() {
            _searching = false;
          });
        }
      }
    });
  }

  Future<void> _onPlusMenuSelected(_PlusMenuAction action) async {
    switch (action) {
      case _PlusMenuAction.newDirectChat:
        await _openNewDirectChatPicker();
        break;
      case _PlusMenuAction.createGroup:
        final created = await Navigator.of(context).push<ConversationSummary>(
          MaterialPageRoute<ConversationSummary>(
            builder: (_) => CreateGroupScreen(controller: widget.controller),
          ),
        );
        if (created != null && mounted) {
          await _openConversation(created.conversationId);
        }
        break;
      case _PlusMenuAction.scanQr:
        await Navigator.of(context).push<bool>(
          MaterialPageRoute<bool>(
            builder: (_) => ScanInviteScreen(controller: widget.controller),
          ),
        );
        break;
    }
  }

  Future<void> _openNewDirectChatPicker() async {
    final verified = widget.controller.verifiedContacts;
    if (verified.isEmpty) {
      if (!mounted) {
        return;
      }
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('还没有已验证联系人，请先通过「扫一扫」添加好友')),
      );
      return;
    }
    final selected = await showModalBottomSheet<ContactItem>(
      context: context,
      isScrollControlled: true,
      builder: (sheetCtx) {
        return SafeArea(
          child: ConstrainedBox(
            constraints: BoxConstraints(
              maxHeight: MediaQuery.sizeOf(sheetCtx).height * 0.65,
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
                  child: Text(
                    '选择已验证联系人开始单聊',
                    style: Theme.of(sheetCtx).textTheme.titleMedium,
                  ),
                ),
                const Divider(),
                Flexible(
                  child: ListView.separated(
                    shrinkWrap: true,
                    itemCount: verified.length,
                    separatorBuilder: (_, __) => const Divider(),
                    itemBuilder: (context, index) {
                      final contact = verified[index];
                      return ListTile(
                        minTileHeight: 60,
                        leading: AvatarBadge(label: contact.nickname),
                        title: Text(contact.nickname),
                        subtitle: const Text('已验证联系人'),
                        onTap: () => Navigator.of(sheetCtx).pop(contact),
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
    if (selected != null && mounted) {
      final conv = await widget.controller.openDirectChat(selected.contactId);
      if (mounted) {
        await _openConversation(conv.conversationId);
      }
    }
  }

  Future<void> _openConversation(
    String conversationId, {
    String? highlightMessageId,
  }) async {
    await Navigator.of(context).push<void>(
      MaterialPageRoute<void>(
        builder: (_) => ChatScreen(
          controller: widget.controller,
          conversationId: conversationId,
          highlightMessageId: highlightMessageId,
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;
    final ctrl = widget.controller;

    return ListenableBuilder(
      listenable: ctrl,
      builder: (context, _) {
        final conversations = ctrl.conversations;
        final trimmedQuery = _searchQuery.trim();
        final filteredConvs = trimmedQuery.isEmpty
            ? conversations
            : conversations
                .where(
                  (c) =>
                      c.title
                          .toLowerCase()
                          .contains(trimmedQuery.toLowerCase()) ||
                      c.lastMessagePreview
                          .toLowerCase()
                          .contains(trimmedQuery.toLowerCase()),
                )
                .toList();

        return Scaffold(
          appBar: AppBar(
            title: const Text(WeiYiCopy.tabMessages),
            actions: <Widget>[
              Semantics(
                button: true,
                label: '新建单聊、发起群聊或扫一扫',
                child: PopupMenuButton<_PlusMenuAction>(
                  key: const Key('messages_plus_menu_button'),
                  tooltip: '更多操作',
                  icon: const Icon(Icons.add),
                  onSelected: _onPlusMenuSelected,
                  itemBuilder: (context) => const <PopupMenuEntry<_PlusMenuAction>>[
                    PopupMenuItem<_PlusMenuAction>(
                      value: _PlusMenuAction.newDirectChat,
                      child: ListTile(
                        dense: true,
                        contentPadding: EdgeInsets.zero,
                        leading: Icon(Icons.chat_outlined),
                        title: Text(WeiYiCopy.menuNewDirectChat),
                      ),
                    ),
                    PopupMenuItem<_PlusMenuAction>(
                      value: _PlusMenuAction.createGroup,
                      child: ListTile(
                        dense: true,
                        contentPadding: EdgeInsets.zero,
                        leading: Icon(Icons.group_add_outlined),
                        title: Text(WeiYiCopy.menuCreateGroup),
                      ),
                    ),
                    PopupMenuItem<_PlusMenuAction>(
                      value: _PlusMenuAction.scanQr,
                      child: ListTile(
                        dense: true,
                        contentPadding: EdgeInsets.zero,
                        leading: Icon(Icons.qr_code_scanner_outlined),
                        title: Text(WeiYiCopy.menuScanQr),
                      ),
                    ),
                  ],
                ),
              ),
            ],
          ),
          body: Column(
            children: <Widget>[
              OfflineStatusBanner(isOffline: !ctrl.isOnline),
              Expanded(
                child: ListView(
                  children: <Widget>[
                    // 首行固定本地搜索框（仅本地加密库搜索，不经驿站）
                    Padding(
                      padding: const EdgeInsets.fromLTRB(
                        WeiYiSpacing.lg,
                        WeiYiSpacing.md,
                        WeiYiSpacing.lg,
                        WeiYiSpacing.md,
                      ),
                      child: TextField(
                        key: const Key('local_search_field'),
                        controller: _searchController,
                        onChanged: _onSearchChanged,
                        textInputAction: TextInputAction.search,
                        decoration: InputDecoration(
                          hintText: '搜索本地聊天记录与会话',
                          prefixIcon: const Icon(Icons.search),
                          suffixIcon: trimmedQuery.isEmpty
                              ? null
                              : IconButton(
                                  tooltip: '清空搜索',
                                  onPressed: () {
                                    _searchController.clear();
                                    _onSearchChanged('');
                                  },
                                  icon: const Icon(Icons.close),
                                ),
                        ),
                      ),
                    ),
                    const Divider(),
                    if (trimmedQuery.isNotEmpty) ...<Widget>[
                      Padding(
                        padding: const EdgeInsets.fromLTRB(
                          WeiYiSpacing.lg,
                          WeiYiSpacing.sm,
                          WeiYiSpacing.lg,
                          WeiYiSpacing.xs,
                        ),
                        child: Text(
                          _searching
                              ? '正在本地加密库中搜索…'
                              : '本地消息命中（${_searchHits.length}）',
                          style: Theme.of(context).textTheme.labelMedium,
                        ),
                      ),
                      if (!_searching && _searchHits.isEmpty && filteredConvs.isEmpty)
                        Padding(
                          padding: const EdgeInsets.all(WeiYiSpacing.xl),
                          child: Center(
                            child: Text(
                              '本地未找到包含「$trimmedQuery」的会话或消息',
                              style: Theme.of(context).textTheme.bodyMedium,
                            ),
                          ),
                        ),
                      ..._searchHits.map(
                        (hit) => Column(
                          children: <Widget>[
                            ListTile(
                              minTileHeight: WeiYiSpacing.conversationRowMinHeight,
                              leading: AvatarBadge(
                                label: hit.conversationTitle,
                                isGroup: hit.isGroup,
                              ),
                              title: Text(
                                hit.conversationTitle,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                              ),
                              subtitle: Text(
                                '${hit.senderName}：${hit.snippet}',
                                maxLines: 2,
                                overflow: TextOverflow.ellipsis,
                              ),
                              trailing: Text(
                                WeiYiCopy.formatCompactTime(hit.createdAtMs),
                                style: Theme.of(context).textTheme.bodyMedium,
                              ),
                              onTap: () => _openConversation(
                                hit.conversationId,
                                highlightMessageId: hit.messageId,
                              ),
                            ),
                            const Divider(indent: 72),
                          ],
                        ),
                      ),
                    ],
                    if (trimmedQuery.isEmpty && conversations.isEmpty)
                      Padding(
                        padding: const EdgeInsets.symmetric(
                          horizontal: WeiYiSpacing.xl,
                          vertical: 56,
                        ),
                        child: Column(
                          children: <Widget>[
                            const EnvelopeFoldMark(
                              size: 64,
                              semanticsLabel: '暂无会话插图',
                            ),
                            const SizedBox(height: WeiYiSpacing.lg),
                            Text(
                              '还没有会话',
                              style: Theme.of(context).textTheme.titleMedium,
                            ),
                            const SizedBox(height: WeiYiSpacing.sm),
                            Text(
                              '点击右上角「＋」扫描好友邀请开始单聊，或从已验证联系人发起群聊。',
                              textAlign: TextAlign.center,
                              style: Theme.of(context).textTheme.bodyMedium,
                            ),
                          ],
                        ),
                      )
                    else
                      ...filteredConvs.map(
                        (conv) => _ConversationRow(
                          summary: conv,
                          colors: colors,
                          onTap: () => _openConversation(conv.conversationId),
                        ),
                      ),
                  ],
                ),
              ),
            ],
          ),
        );
      },
    );
  }
}

class _ConversationRow extends StatelessWidget {
  const _ConversationRow({
    required this.summary,
    required this.colors,
    required this.onTap,
  });

  final ConversationSummary summary;
  final WeiYiColors colors;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final preview = WeiYiCopy.conversationListPreview(summary);
    final timeStr = WeiYiCopy.formatCompactTime(summary.updatedAtMs);
    final titleText = summary.isGroup
        ? WeiYiCopy.groupAppBarTitle(summary.title, summary.memberCount)
        : summary.title;

    final semanticSummary = <String>[
      summary.isGroup ? '群聊 $titleText' : '单聊 ${summary.title}',
      if (summary.unreadCount > 0) '${summary.unreadCount} 条未读',
      if (summary.hasDraft) '有草稿',
      preview,
      if (timeStr.isNotEmpty) timeStr,
    ].join('，');

    return Semantics(
      button: true,
      label: semanticSummary,
      child: Material(
        color: colors.surface,
        child: InkWell(
          onTap: onTap,
          child: ConstrainedBox(
            constraints: const BoxConstraints(
              minHeight: WeiYiSpacing.conversationRowMinHeight,
            ),
            child: Column(
              mainAxisAlignment: MainAxisAlignment.center,
              children: <Widget>[
                Padding(
                  padding: const EdgeInsets.symmetric(
                    horizontal: WeiYiSpacing.lg,
                    vertical: WeiYiSpacing.md,
                  ),
                  child: Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: <Widget>[
                      AvatarBadge(
                        label: summary.title,
                        isGroup: summary.isGroup,
                      ),
                      const SizedBox(width: WeiYiSpacing.md),
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: <Widget>[
                            Row(
                              crossAxisAlignment: CrossAxisAlignment.baseline,
                              textBaseline: TextBaseline.alphabetic,
                              children: <Widget>[
                                Expanded(
                                  child: Text(
                                    titleText,
                                    maxLines: 1,
                                    overflow: TextOverflow.ellipsis,
                                    style:
                                        Theme.of(context).textTheme.titleMedium,
                                  ),
                                ),
                                if (timeStr.isNotEmpty) ...<Widget>[
                                  const SizedBox(width: WeiYiSpacing.sm),
                                  Text(
                                    timeStr,
                                    style: TextStyle(
                                      fontSize: 13,
                                      color: colors.textSecondary,
                                    ),
                                  ),
                                ],
                              ],
                            ),
                            const SizedBox(height: 4),
                            Row(
                              crossAxisAlignment: CrossAxisAlignment.center,
                              children: <Widget>[
                                Expanded(
                                  child: Text(
                                    preview,
                                    maxLines: 2,
                                    overflow: TextOverflow.ellipsis,
                                    style: TextStyle(
                                      fontSize: 14,
                                      color: summary.hasDraft
                                          ? colors.warning
                                          : colors.textSecondary,
                                    ),
                                  ),
                                ),
                                if (summary.unreadCount > 0) ...<Widget>[
                                  const SizedBox(width: WeiYiSpacing.sm),
                                  Container(
                                    padding: const EdgeInsets.symmetric(
                                      horizontal: 7,
                                      vertical: 2,
                                    ),
                                    decoration: BoxDecoration(
                                      color: colors.primary,
                                      borderRadius: BorderRadius.circular(10),
                                    ),
                                    child: Text(
                                      summary.unreadCount > 99
                                          ? '99+'
                                          : '${summary.unreadCount}',
                                      style: TextStyle(
                                        fontSize: 12,
                                        fontWeight: FontWeight.w600,
                                        color: colors.onPrimary,
                                      ),
                                    ),
                                  ),
                                ],
                              ],
                            ),
                          ],
                        ),
                      ),
                    ],
                  ),
                ),
                const Divider(indent: 72),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
