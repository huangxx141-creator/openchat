import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../ffi/weiyi_core_client.dart';
import '../models/status_copy.dart';
import '../models/weiyi_models.dart';
import '../state/app_controller.dart';
import '../theme/weiyi_theme.dart';
import '../widgets/delivery_detail_sheet.dart';
import '../widgets/message_bubble.dart';
import '../widgets/offline_banner.dart';
import 'contact_detail_screen.dart';
import 'group_details_screen.dart';
import 'relay_management_screen.dart';

/// 屏幕 2 / 3 / 4：单聊与群聊会话页。
///
/// 关键工程约束：
/// - 顶栏固定“返回 | 联系人/群名（已加入人数） | 更多”；
/// - 底部输入区严格仅含多行文本输入框 + 发送按钮（严禁语音/红包/图片/文件/通话按钮）；
/// - 单聊与群聊按 `conversationId` 独立保存草稿，切换不串味；
/// - 向上分页加载更早历史使用 `reverse: true` 列表保证阅读位置不跳动；
/// - 长按消息提供：复制、在本地搜索中定位、查看投递详情、删除本机记录（绝不写“为所有人撤回”）；
/// - 群成员变化后发送草稿弹出“群成员已变化，请确认发送”保护确认框；
/// - 退群待生效、已退群/被移除、拉黑与指纹变更状态均有精确防护与禁发处理。
class ChatScreen extends StatefulWidget {
  const ChatScreen({
    super.key,
    required this.controller,
    required this.conversationId,
    this.highlightMessageId,
  });

  final AppController controller;
  final String conversationId;
  final String? highlightMessageId;

  @override
  State<ChatScreen> createState() => _ChatScreenState();
}

class _ChatScreenState extends State<ChatScreen> {
  final TextEditingController _inputController = TextEditingController();
  final ScrollController _scrollController = ScrollController();

  List<ChatMessage> _messages = const <ChatMessage>[];
  bool _loadingInitial = true;
  bool _loadingMore = false;
  bool _hasMore = false;
  String? _nextBeforeCursor;
  bool _sending = false;
  String? _highlightedMessageId;
  String? _inlineSearchQuery;
  bool _refreshingFromController = false;

  @override
  void initState() {
    super.initState();
    _highlightedMessageId = widget.highlightMessageId;
    final conv = widget.controller.findConversation(widget.conversationId);
    if (conv != null && conv.draftText.isNotEmpty) {
      _inputController.text = conv.draftText;
    }
    _scrollController.addListener(_handleScroll);
    widget.controller.addListener(_handleControllerChanged);
    unawaited(_loadInitial());
  }

  void _handleControllerChanged() {
    if (!mounted || _loadingInitial || _refreshingFromController) {
      return;
    }
    // 收件轮询/发件同步后，已打开的会话立即读回最新加密库分页。
    _refreshingFromController = true;
    unawaited(_reloadCurrentMessages().then(
      (_) {
        _refreshingFromController = false;
      },
      onError: (Object _, StackTrace __) {
        _refreshingFromController = false;
      },
    ));
  }

  @override
  void didUpdateWidget(covariant ChatScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.conversationId != widget.conversationId) {
      final conv = widget.controller.findConversation(widget.conversationId);
      _inputController.text = conv?.draftText ?? '';
      _messages = const <ChatMessage>[];
      _hasMore = false;
      _nextBeforeCursor = null;
      _highlightedMessageId = widget.highlightMessageId;
      _inlineSearchQuery = null;
      unawaited(_loadInitial());
    }
  }

  @override
  void dispose() {
    widget.controller.removeListener(_handleControllerChanged);
    _scrollController.removeListener(_handleScroll);
    _scrollController.dispose();
    _inputController.dispose();
    super.dispose();
  }

  Future<void> _loadInitial() async {
    setState(() {
      _loadingInitial = true;
    });
    try {
      await widget.controller.markConversationRead(widget.conversationId);
      final page = await widget.controller.core.listMessages(
        conversationId: widget.conversationId,
        limit: 40,
      );
      if (mounted) {
        setState(() {
          _messages = page.messages;
          _hasMore = page.hasMore;
          _nextBeforeCursor = page.nextBeforeCursor;
        });
      }
    } finally {
      if (mounted) {
        setState(() {
          _loadingInitial = false;
        });
      }
    }
  }

  void _handleScroll() {
    if (!_hasMore || _loadingMore || !_scrollController.hasClients) {
      return;
    }
    // reverse: true 时 maxScrollExtent 位于最早历史顶部；提前 120dp 触发静默前翻页，
    // 由于视口锚定在底部，在旧端追加更早消息不会导致当前阅读位置跳动。
    if (_scrollController.position.pixels >=
        _scrollController.position.maxScrollExtent - 120) {
      unawaited(_loadOlderMessages());
    }
  }

  Future<void> _loadOlderMessages() async {
    if (_loadingMore || !_hasMore || _nextBeforeCursor == null) {
      return;
    }
    setState(() {
      _loadingMore = true;
    });
    try {
      final page = await widget.controller.core.listMessages(
        conversationId: widget.conversationId,
        beforeCursor: _nextBeforeCursor,
        limit: 40,
      );
      if (mounted) {
        setState(() {
          _messages = <ChatMessage>[...page.messages, ..._messages];
          _hasMore = page.hasMore;
          _nextBeforeCursor = page.nextBeforeCursor;
        });
      }
    } finally {
      if (mounted) {
        setState(() {
          _loadingMore = false;
        });
      }
    }
  }

  Future<void> _reloadCurrentMessages() async {
    final page = await widget.controller.core.listMessages(
      conversationId: widget.conversationId,
      limit: _messages.length < 40 ? 40 : _messages.length + 10,
    );
    if (mounted) {
      setState(() {
        _messages = page.messages;
        _hasMore = page.hasMore;
        _nextBeforeCursor = page.nextBeforeCursor;
      });
    }
  }

  Future<void> _onDraftChanged(String text) async {
    await widget.controller.saveDraft(
      conversationId: widget.conversationId,
      draftText: text,
    );
  }

  Future<void> _handleSend({bool confirmMemberChange = false}) async {
    final text = _inputController.text.trim();
    if (text.isEmpty || _sending) {
      return;
    }
    final conv = widget.controller.findConversation(widget.conversationId);
    if (conv == null) {
      return;
    }

    // 群成员变化草稿保护确认
    if (conv.isGroup && conv.memberChangedSinceDraft && !confirmMemberChange) {
      final confirmed = await _showMemberChangedConfirmDialog();
      if (!confirmed || !mounted) {
        return;
      }
      return _handleSend(confirmMemberChange: true);
    }

    setState(() {
      _sending = true;
    });
    try {
      final result = await widget.controller.sendTextMessage(
        conversationId: widget.conversationId,
        body: text,
        confirmMemberChange: confirmMemberChange,
      );
      if (!mounted) {
        return;
      }
      if (result.requiresMemberChangeConfirmation) {
        final confirmed = await _showMemberChangedConfirmDialog();
        if (confirmed && mounted) {
          setState(() {
            _sending = false;
          });
          await _handleSend(confirmMemberChange: true);
          return;
        }
        return;
      }

      if (result.message.deliveryStatus == MessageDeliveryStatus.storageFull) {
        // 空间不足未保存时保留输入框内容，并附带清晰状态提示
        setState(() {
          _messages = <ChatMessage>[..._messages, result.message];
        });
        ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(
            content: Text('${WeiYiCopy.statusStorageFull}，请清理设备存储空间后重试'),
          ),
        );
      } else {
        _inputController.clear();
        await widget.controller.saveDraft(
          conversationId: widget.conversationId,
          draftText: '',
        );
        await _reloadCurrentMessages();
      }
    } on WeiYiCoreException catch (e) {
      if (!mounted) {
        return;
      }
      if (e.isMemberChanged && !confirmMemberChange) {
        final confirmed = await _showMemberChangedConfirmDialog();
        if (confirmed && mounted) {
          setState(() {
            _sending = false;
          });
          await _handleSend(confirmMemberChange: true);
          return;
        }
      } else if (e.isStorageFull) {
        ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(
            content: Text('${WeiYiCopy.statusStorageFull}，请清理设备存储空间后重试'),
          ),
        );
      } else {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text(e.message)),
        );
      }
    } finally {
      if (mounted) {
        setState(() {
          _sending = false;
        });
      }
    }
  }

  Future<bool> _showMemberChangedConfirmDialog() async {
    final result = await showDialog<bool>(
      context: context,
      builder: (dialogCtx) => AlertDialog(
        title: const Text(WeiYiCopy.groupMemberChangedTitle),
        content: const Text(
          '在你编辑草稿或待发送期间，群成员列表已发生变化。请确认是否仍向当前群成员发送这条消息。',
        ),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(dialogCtx).pop(false),
            child: const Text('暂不发送'),
          ),
          FilledButton(
            key: const Key('confirm_send_after_member_change'),
            onPressed: () => Navigator.of(dialogCtx).pop(true),
            child: const Text('确认发送'),
          ),
        ],
      ),
    );
    return result ?? false;
  }

  void _openDeliveryDetail(ChatMessage message, bool isGroup) {
    showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      builder: (sheetCtx) => DeliveryDetailSheet(
        message: message,
        isGroup: isGroup,
        onCancelPending: message.canCancelBeforeSend
            ? () async {
                await widget.controller.cancelPendingMessage(
                  conversationId: widget.conversationId,
                  messageId: message.messageId,
                );
                await _reloadCurrentMessages();
              }
            : null,
        onRetry: () async {
          await widget.controller.retryMessage(
            conversationId: widget.conversationId,
            messageId: message.messageId,
          );
          await _reloadCurrentMessages();
        },
        onSwitchRelay: () {
          Navigator.of(context).push<void>(
            MaterialPageRoute<void>(
              builder: (_) =>
                  RelayManagementScreen(controller: widget.controller),
            ),
          );
        },
        onResendExpiredAsNew: () async {
          await widget.controller.resendExpiredAsNewMessage(
            conversationId: widget.conversationId,
            originalMessageId: message.messageId,
          );
          await _reloadCurrentMessages();
        },
      ),
    );
  }

  void _openMessageActions(ChatMessage message, bool isGroup) {
    final colors = context.wyColors;
    showModalBottomSheet<void>(
      context: context,
      builder: (sheetCtx) => SafeArea(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            ListTile(
              minTileHeight: WeiYiSpacing.minTouchTarget,
              leading: const Icon(Icons.copy_outlined),
              title: const Text('复制'),
              onTap: () async {
                Navigator.of(sheetCtx).pop();
                await Clipboard.setData(ClipboardData(text: message.body));
                if (mounted) {
                  ScaffoldMessenger.of(context).showSnackBar(
                    const SnackBar(content: Text('已复制消息文本')),
                  );
                }
              },
            ),
            ListTile(
              minTileHeight: WeiYiSpacing.minTouchTarget,
              leading: const Icon(Icons.search),
              title: const Text('在本机搜索中定位'),
              onTap: () {
                Navigator.of(sheetCtx).pop();
                setState(() {
                  _highlightedMessageId = message.messageId;
                  _inlineSearchQuery = message.body.length > 16
                      ? message.body.substring(0, 16)
                      : message.body;
                });
              },
            ),
            if (message.isOutgoing)
              ListTile(
                minTileHeight: WeiYiSpacing.minTouchTarget,
                leading: const Icon(Icons.info_outline),
                title: const Text('查看投递详情'),
                onTap: () {
                  Navigator.of(sheetCtx).pop();
                  _openDeliveryDetail(message, isGroup);
                },
              ),
            const Divider(),
            ListTile(
              minTileHeight: WeiYiSpacing.minTouchTarget,
              leading: Icon(Icons.delete_outline, color: colors.danger),
              title: Text(
                WeiYiCopy.deleteLocalRecord,
                style: TextStyle(color: colors.danger),
              ),
              subtitle: const Text(WeiYiCopy.deleteLocalRecordHint),
              onTap: () async {
                Navigator.of(sheetCtx).pop();
                final confirmed = await showDialog<bool>(
                  context: context,
                  builder: (dialogCtx) => AlertDialog(
                    title: const Text(WeiYiCopy.deleteLocalRecord),
                    content: const Text(WeiYiCopy.deleteLocalRecordHint),
                    actions: <Widget>[
                      TextButton(
                        onPressed: () => Navigator.of(dialogCtx).pop(false),
                        child: const Text('取消'),
                      ),
                      FilledButton(
                        onPressed: () => Navigator.of(dialogCtx).pop(true),
                        child: const Text(WeiYiCopy.deleteLocalRecord),
                      ),
                    ],
                  ),
                );
                if (confirmed == true && mounted) {
                  await widget.controller.deleteLocalMessage(
                    conversationId: widget.conversationId,
                    messageId: message.messageId,
                  );
                  await _reloadCurrentMessages();
                }
              },
            ),
          ],
        ),
      ),
    );
  }

  Future<void> _openMore(ConversationSummary conv) async {
    if (conv.isGroup) {
      await Navigator.of(context).push<void>(
        MaterialPageRoute<void>(
          builder: (_) => GroupDetailsScreen(
            controller: widget.controller,
            groupId: conv.effectiveGroupId,
          ),
        ),
      );
      await _reloadCurrentMessages();
    } else if (conv.peerContactId != null) {
      await Navigator.of(context).push<void>(
        MaterialPageRoute<void>(
          builder: (_) => ContactDetailScreen(
            controller: widget.controller,
            contactId: conv.peerContactId!,
          ),
        ),
      );
    }
  }

  String? _disabledInputReason(ConversationSummary conv) {
    if (!conv.isGroup) {
      if (conv.peerBlocked) {
        return '已拉黑该联系人，解除拉黑后可继续发起私聊。';
      }
      if (conv.fingerprintChanged) {
        return '对方设备安全指纹已变化，已暂停自动发送，请点右上角「更多」重新核对指纹。';
      }
      return null;
    }
    switch (conv.groupMembershipState) {
      case GroupMembershipState.active:
        return null;
      case GroupMembershipState.leavingPending:
        return '${WeiYiCopy.groupLeavePending}：本机已立即停止发送新消息，等待群主提交移除后正式生效。';
      case GroupMembershipState.left:
        return '你已退出该群，本机历史记录保留只读，无法再发送消息。';
      case GroupMembershipState.removed:
        return '你已被群主移出该群，本机历史记录保留只读，无法读取或发送新消息。';
      case GroupMembershipState.epochGapUnrecoverable:
        return '离线期间错过了超过 7 天的群密钥变更，无法补齐，请让群主重新邀请加入。';
    }
  }

  /// 生成倒序（最新在 index 0）的消息与日期分组列表，用于 `reverse: true` 视口稳定分页。
  List<_TimelineEntry> _buildReversedTimeline() {
    if (_messages.isEmpty) {
      return const <_TimelineEntry>[];
    }
    final entries = <_TimelineEntry>[];
    String? lastDateHeader;
    for (final msg in _messages) {
      final header = WeiYiCopy.formatDateDivider(msg.createdAtMs);
      if (header != lastDateHeader) {
        entries.add(_TimelineEntry.date(header));
        lastDateHeader = header;
      }
      entries.add(_TimelineEntry.message(msg));
    }
    return entries.reversed.toList();
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;

    return ListenableBuilder(
      listenable: widget.controller,
      builder: (context, _) {
        final conv = widget.controller.findConversation(widget.conversationId);
        if (conv == null) {
          return Scaffold(
            appBar: AppBar(title: const Text('会话')),
            body: const Center(child: Text('未找到该会话')),
          );
        }

        final appBarTitle = conv.isGroup
            ? WeiYiCopy.groupAppBarTitle(conv.title, conv.memberCount)
            : conv.title;
        final disabledReason = _disabledInputReason(conv);
        final timeline = _buildReversedTimeline();

        return Scaffold(
          appBar: AppBar(
            leading: IconButton(
              tooltip: '返回',
              icon: const Icon(Icons.arrow_back),
              onPressed: () => Navigator.of(context).maybePop(),
            ),
            title: Text(
              appBarTitle,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
            ),
            actions: <Widget>[
              IconButton(
                key: const Key('chat_more_button'),
                tooltip: '更多',
                icon: const Icon(Icons.more_horiz),
                onPressed: () => _openMore(conv),
              ),
            ],
          ),
          body: Column(
            children: <Widget>[
              OfflineStatusBanner(isOffline: !widget.controller.isOnline),
              if (_inlineSearchQuery != null)
                Container(
                  width: double.infinity,
                  padding: const EdgeInsets.symmetric(
                    horizontal: WeiYiSpacing.lg,
                    vertical: WeiYiSpacing.xs,
                  ),
                  color: colors.surfaceSubtle,
                  child: Row(
                    children: <Widget>[
                      Icon(Icons.search, size: 16, color: colors.primary),
                      const SizedBox(width: WeiYiSpacing.sm),
                      Expanded(
                        child: Text(
                          '已定位本地消息：「$_inlineSearchQuery」',
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: Theme.of(context).textTheme.bodyMedium,
                        ),
                      ),
                      TextButton(
                        onPressed: () {
                          setState(() {
                            _inlineSearchQuery = null;
                            _highlightedMessageId = null;
                          });
                        },
                        child: const Text('清除定位'),
                      ),
                    ],
                  ),
                ),
              if (conv.fingerprintChanged && !conv.isGroup)
                Container(
                  width: double.infinity,
                  padding: const EdgeInsets.all(WeiYiSpacing.md),
                  color: colors.dangerSurface,
                  child: Row(
                    children: <Widget>[
                      Icon(Icons.security_outlined, color: colors.danger),
                      const SizedBox(width: WeiYiSpacing.sm),
                      Expanded(
                        child: Text(
                          '对方安全指纹已变更，已暂停自动发送。请重新核对安全指纹。',
                          style: TextStyle(fontSize: 14, color: colors.danger),
                        ),
                      ),
                      TextButton(
                        onPressed: () => _openMore(conv),
                        child: const Text('去核对'),
                      ),
                    ],
                  ),
                ),
              Expanded(
                child: _loadingInitial
                    ? const Center(child: CircularProgressIndicator())
                    : timeline.isEmpty
                        ? Center(
                            child: Padding(
                              padding: const EdgeInsets.all(WeiYiSpacing.xl),
                              child: Text(
                                conv.isGroup
                                    ? '群聊已就绪，发送第一条端到端加密消息'
                                    : '端到端加密会话已就绪，发送第一条消息',
                                textAlign: TextAlign.center,
                                style: Theme.of(context).textTheme.bodyMedium,
                              ),
                            ),
                          )
                        : ListView.builder(
                            key: const Key('chat_message_list'),
                            controller: _scrollController,
                            reverse: true,
                            padding: const EdgeInsets.symmetric(
                              vertical: WeiYiSpacing.md,
                            ),
                            itemCount: timeline.length + (_loadingMore ? 1 : 0),
                            itemBuilder: (context, index) {
                              if (_loadingMore && index == timeline.length) {
                                return const Padding(
                                  padding: EdgeInsets.all(WeiYiSpacing.md),
                                  child: Center(
                                    child: SizedBox(
                                      width: 20,
                                      height: 20,
                                      child: CircularProgressIndicator(
                                        strokeWidth: 2,
                                      ),
                                    ),
                                  ),
                                );
                              }
                              final entry = timeline[index];
                              if (entry.dateHeader != null) {
                                return Padding(
                                  padding: const EdgeInsets.symmetric(
                                    vertical: WeiYiSpacing.sm,
                                  ),
                                  child: Center(
                                    child: Text(
                                      entry.dateHeader!,
                                      style: TextStyle(
                                        fontSize: 13,
                                        color: colors.textSecondary,
                                      ),
                                    ),
                                  ),
                                );
                              }
                              final msg = entry.message!;
                              return MessageBubble(
                                key: ValueKey<String>(msg.messageId),
                                message: msg,
                                isGroup: conv.isGroup,
                                conversationTitle: conv.title,
                                highlighted:
                                    msg.messageId == _highlightedMessageId,
                                onTapStatus: () =>
                                    _openDeliveryDetail(msg, conv.isGroup),
                                onLongPress: () =>
                                    _openMessageActions(msg, conv.isGroup),
                              );
                            },
                          ),
              ),
              _buildInputBar(colors, disabledReason),
            ],
          ),
        );
      },
    );
  }

  Widget _buildInputBar(WeiYiColors colors, String? disabledReason) {
    if (disabledReason != null) {
      return SafeArea(
        top: false,
        child: Container(
          width: double.infinity,
          padding: const EdgeInsets.symmetric(
            horizontal: WeiYiSpacing.lg,
            vertical: WeiYiSpacing.md,
          ),
          decoration: BoxDecoration(
            color: colors.disabledSurface,
            border: Border(
              top: BorderSide(
                color: colors.divider,
                width: WeiYiSpacing.hairline,
              ),
            ),
          ),
          child: Text(
            disabledReason,
            textAlign: TextAlign.center,
            style: TextStyle(
              fontSize: 14,
              color: colors.textSecondary,
            ),
          ),
        ),
      );
    }

    return SafeArea(
      top: false,
      child: Container(
        padding: const EdgeInsets.fromLTRB(
          WeiYiSpacing.md,
          WeiYiSpacing.sm,
          WeiYiSpacing.md,
          WeiYiSpacing.sm,
        ),
        decoration: BoxDecoration(
          color: colors.surface,
          border: Border(
            top: BorderSide(
              color: colors.divider,
              width: WeiYiSpacing.hairline,
            ),
          ),
        ),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.end,
          children: <Widget>[
            // 严格仅文字/emoji/多行输入，不放置语音、红包、附件或通话按钮
            Expanded(
              child: TextField(
                key: const Key('chat_message_input'),
                controller: _inputController,
                onChanged: _onDraftChanged,
                minLines: 1,
                maxLines: 5,
                keyboardType: TextInputType.multiline,
                textInputAction: TextInputAction.newline,
                style: Theme.of(context).textTheme.bodyLarge,
                decoration: const InputDecoration(
                  hintText: '输入消息（支持文字与表情）',
                  isDense: false,
                ),
              ),
            ),
            const SizedBox(width: WeiYiSpacing.sm),
            Semantics(
              button: true,
              label: '发送消息',
              child: FilledButton(
                key: const Key('chat_send_button'),
                onPressed: _sending ? null : _handleSend,
                style: FilledButton.styleFrom(
                  minimumSize: const Size(64, WeiYiSpacing.minTouchTarget),
                  padding: const EdgeInsets.symmetric(
                    horizontal: WeiYiSpacing.lg,
                  ),
                ),
                child: const Text('发送'),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _TimelineEntry {
  const _TimelineEntry._({this.dateHeader, this.message});

  const _TimelineEntry.date(String header) : this._(dateHeader: header);

  const _TimelineEntry.message(ChatMessage msg) : this._(message: msg);

  final String? dateHeader;
  final ChatMessage? message;
}
