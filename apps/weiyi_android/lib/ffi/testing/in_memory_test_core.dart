import 'package:flutter/foundation.dart';

import '../../models/status_copy.dart';
import '../../models/weiyi_models.dart';
import '../weiyi_core_client.dart';

/// 仅限 `flutter test` Widget/单元测试使用的内存驱动。
///
/// 生产构建（Release 模式）禁止实例化此驱动；应用默认入口 `main.dart`
/// 始终直连真实 `WeiYiFfiBridge`（`libweiyi_ffi.so`）。
@visibleForTesting
class InMemoryTestCore implements WeiYiCoreClient {
  InMemoryTestCore({
    this.identity,
    List<ContactItem>? initialContacts,
    List<IncomingRequest>? initialRequests,
    List<ConversationSummary>? initialConversations,
    Map<String, List<ChatMessage>>? initialMessages,
    Map<String, GroupDetailInfo>? initialGroupDetails,
    List<RelayNodeInfo>? initialRelays,
    this.simulateStorageFull = false,
  })  : _contacts = List<ContactItem>.from(initialContacts ?? const []),
        _requests = List<IncomingRequest>.from(initialRequests ?? const []),
        _conversations =
            List<ConversationSummary>.from(initialConversations ?? const []),
        _messages = <String, List<ChatMessage>>{
          for (final entry in (initialMessages ?? const {}).entries)
            entry.key: List<ChatMessage>.from(entry.value),
        },
        _groupDetails =
            Map<String, GroupDetailInfo>.from(initialGroupDetails ?? const {}),
        _relays = List<RelayNodeInfo>.from(initialRelays ?? _defaultTestRelays) {
    if (kReleaseMode) {
      throw StateError(
        'InMemoryTestCore 仅用于 flutter test，严禁在生产 Release 构建中实例化。',
      );
    }
  }

  static final List<RelayNodeInfo> _defaultTestRelays = <RelayNodeInfo>[
    const RelayNodeInfo(
      relayId: 'relay-n1',
      baseUrl: 'https://relay-n1.example.test',
      displayName: '默认驿站 N1',
      isDefaultRecommended: true,
      enabled: true,
      healthStatus: RelayHealthStatus.healthy,
      syncState: RelaySyncState.synced,
    ),
    const RelayNodeInfo(
      relayId: 'relay-n2',
      baseUrl: 'https://relay-n2.example.test',
      displayName: '默认驿站 N2',
      isDefaultRecommended: true,
      enabled: true,
      healthStatus: RelayHealthStatus.healthy,
      syncState: RelaySyncState.synced,
    ),
  ];

  LocalIdentity? identity;
  bool simulateStorageFull;
  int syncCallCount = 0;
  Future<void> Function()? onSyncForTest;
  bool isOnline = true;
  int _idSeq = 1000;

  final List<ContactItem> _contacts;
  final List<IncomingRequest> _requests;
  final List<ConversationSummary> _conversations;
  final Map<String, List<ChatMessage>> _messages;
  final Map<String, GroupDetailInfo> _groupDetails;
  final List<RelayNodeInfo> _relays;
  final List<WeiYiCoreEvent> _pendingEvents = <WeiYiCoreEvent>[];

  @visibleForTesting
  void addMessageForTest(String conversationId, ChatMessage message) {
    _messages.putIfAbsent(conversationId, () => <ChatMessage>[]).add(message);
  }

  @visibleForTesting
  void emitEventForTest(WeiYiCoreEvent event) {
    _pendingEvents.add(event);
  }

  String _nextId(String prefix) => '${prefix}_${++_idSeq}';

  @override
  Future<String> getFfiVersion() async => 'weiyi-ffi-test-memory/1.0.0';

  @override
  Future<void> initialize(WeiYiInitConfig config) async {}

  @override
  Future<void> shutdown() async {}

  @override
  Future<List<WeiYiCoreEvent>> pollEvents() async {
    final drained = List<WeiYiCoreEvent>.from(_pendingEvents);
    _pendingEvents.clear();
    return drained;
  }

  @override
  Future<LocalIdentity?> getLocalIdentity() async => identity;

  @override
  Future<LocalIdentity> createLocalIdentity({required String nickname}) async {
    final trimmed = nickname.trim();
    if (trimmed.isEmpty) {
      throw const WeiYiCoreException(
        code: 'invalid_nickname',
        message: '请输入昵称',
      );
    }
    identity = LocalIdentity(
      accountId: _nextId('acct'),
      deviceId: _nextId('dev'),
      nickname: trimmed,
      safetyFingerprint: 'A4F2 9C10 77E1 3B8D 502A 61E4 8F09 C312',
      createdAtMs: DateTime.now().millisecondsSinceEpoch,
    );
    return identity!;
  }

  @override
  Future<GeneratedInvitePayload> createSingleUseInvite() async {
    final id = identity ?? await createLocalIdentity(nickname: '测试本机');
    final inviteId = _nextId('inv');
    final expiresAt = DateTime.now()
        .add(const Duration(minutes: 15))
        .millisecondsSinceEpoch;
    return GeneratedInvitePayload(
      inviteId: inviteId,
      token: '$kWeiYiInviteCodePrefix$inviteId.${id.accountId}',
      expiresAtMs: expiresAt,
      safetyFingerprint: id.safetyFingerprint,
      relaySummary: _relays.where((r) => r.enabled).map((r) => r.baseUrl).toList(),
    );
  }

  @override
  Future<ParsedInviteCard> parseInviteToken(String rawToken) async {
    final trimmed = rawToken.trim();
    if (WeiYiCopy.isDisallowedExternalUrl(trimmed)) {
      return ParsedInviteCard(
        status: InviteParseStatus.externalUrlBlocked,
        rawToken: trimmed,
        errorMessage: WeiYiCopy.inviteExternalUrlRejected,
      );
    }
    if (trimmed.contains('expired')) {
      return ParsedInviteCard(
        status: InviteParseStatus.expired,
        rawToken: trimmed,
        errorMessage: WeiYiCopy.inviteExpiredSuggestion,
      );
    }
    if (trimmed.contains('used')) {
      return ParsedInviteCard(
        status: InviteParseStatus.alreadyUsed,
        rawToken: trimmed,
        errorMessage: WeiYiCopy.inviteExpiredSuggestion,
      );
    }
    if (!trimmed.startsWith(kWeiYiInviteCodePrefix) &&
        !trimmed.startsWith('weiyi://invite/')) {
      return ParsedInviteCard(
        status: InviteParseStatus.invalidFormat,
        rawToken: trimmed,
        errorMessage: '无法识别该邀请口令，请检查是否完整复制。',
      );
    }
    return ParsedInviteCard(
      status: InviteParseStatus.valid,
      rawToken: trimmed,
      inviteId: 'inv_parsed_1',
      peerNickname: '林青',
      peerFingerprint: '91B4 22E8 4D07 F19C 6A31 0E77 5C42 8B10',
      localFingerprint:
          identity?.safetyFingerprint ?? 'A4F2 9C10 77E1 3B8D 502A 61E4 8F09 C312',
      relaySummary: const <String>[
        'https://relay-self-1.example.test',
        'https://relay-self-2.example.test',
      ],
      expiresAtMs: DateTime.now()
          .add(const Duration(minutes: 10))
          .millisecondsSinceEpoch,
    );
  }

  @override
  Future<ContactItem> confirmAddContact({
    required String rawToken,
    required bool isOnline,
  }) async {
    final parsed = await parseInviteToken(rawToken);
    if (!parsed.isActionable) {
      throw WeiYiCoreException(
        code: 'invite_expired',
        message: parsed.errorMessage ?? WeiYiCopy.inviteExpiredSuggestion,
      );
    }
    final contact = ContactItem(
      contactId: _nextId('contact'),
      nickname: parsed.peerNickname ?? '新联系人',
      safetyFingerprint: parsed.peerFingerprint ?? '',
      // 离线绝不能提前标记为“已验证”，必须显示“等待连接”
      verificationState: isOnline
          ? ContactVerificationState.verified
          : ContactVerificationState.waitingConnection,
      blocked: false,
      relayEndpoints: parsed.relaySummary,
      addedAtMs: DateTime.now().millisecondsSinceEpoch,
    );
    _contacts.add(contact);
    return contact;
  }

  @override
  Future<List<ContactItem>> listContacts() async =>
      List<ContactItem>.unmodifiable(_contacts);

  @override
  Future<List<IncomingRequest>> listIncomingRequests() async =>
      List<IncomingRequest>.unmodifiable(_requests);

  @override
  Future<void> respondIncomingRequest({
    required String requestId,
    required IncomingRequestKind kind,
    required bool accept,
  }) async {
    final idx = _requests.indexWhere((r) => r.requestId == requestId);
    if (idx < 0) {
      return;
    }
    final req = _requests.removeAt(idx);
    if (!accept) {
      return;
    }
    if (req.kind == IncomingRequestKind.contactConfirmation) {
      _contacts.add(
        ContactItem(
          contactId: _nextId('contact'),
          nickname: req.fromNickname,
          safetyFingerprint: req.fromFingerprint,
          verificationState: ContactVerificationState.verified,
          blocked: false,
          relayEndpoints: const <String>['https://relay-n1.example.test'],
          addedAtMs: DateTime.now().millisecondsSinceEpoch,
        ),
      );
    } else if (req.groupId != null) {
      _conversations.insert(
        0,
        ConversationSummary(
          conversationId: req.groupId!,
          type: ConversationType.group,
          title: req.groupName ?? '未命名群聊',
          unreadCount: 0,
          updatedAtMs: DateTime.now().millisecondsSinceEpoch,
          memberCount: 3,
          isOwner: false,
        ),
      );
    }
  }

  @override
  Future<void> confirmContactFingerprint(String contactId) async {
    final idx = _contacts.indexWhere((c) => c.contactId == contactId);
    if (idx >= 0) {
      _contacts[idx] = _contacts[idx].copyWith(
        verificationState: ContactVerificationState.verified,
      );
    }
    for (var i = 0; i < _conversations.length; i++) {
      if (_conversations[i].peerContactId == contactId) {
        _conversations[i] =
            _conversations[i].copyWith(fingerprintChanged: false);
      }
    }
  }

  @override
  Future<void> setContactBlocked({
    required String contactId,
    required bool blocked,
  }) async {
    final idx = _contacts.indexWhere((c) => c.contactId == contactId);
    if (idx >= 0) {
      _contacts[idx] = _contacts[idx].copyWith(blocked: blocked);
    }
    // 仅影响单聊，绝不退出共同群
    for (var i = 0; i < _conversations.length; i++) {
      final conv = _conversations[i];
      if (!conv.isGroup && conv.peerContactId == contactId) {
        _conversations[i] = conv.copyWith(peerBlocked: blocked);
      }
    }
  }

  @override
  Future<void> deleteContact(String contactId) async {
    _contacts.removeWhere((c) => c.contactId == contactId);
  }

  @override
  Future<List<ConversationSummary>> listConversations() async =>
      List<ConversationSummary>.unmodifiable(_conversations);

  @override
  Future<ConversationSummary> openOrCreateDirectConversation(
    String contactId,
  ) async {
    final existingIdx = _conversations.indexWhere(
      (c) => !c.isGroup && c.peerContactId == contactId,
    );
    if (existingIdx >= 0) {
      return _conversations[existingIdx];
    }
    final contact = _contacts.firstWhere((c) => c.contactId == contactId);
    final conv = ConversationSummary(
      conversationId: _nextId('dm'),
      type: ConversationType.direct,
      title: contact.nickname,
      unreadCount: 0,
      updatedAtMs: DateTime.now().millisecondsSinceEpoch,
      peerContactId: contact.contactId,
      peerBlocked: contact.blocked,
    );
    _conversations.insert(0, conv);
    _messages.putIfAbsent(conv.conversationId, () => <ChatMessage>[]);
    return conv;
  }

  @override
  Future<MessagePageResult> listMessages({
    required String conversationId,
    String? beforeCursor,
    int limit = 40,
  }) async {
    final list = _messages[conversationId] ?? const <ChatMessage>[];
    var end = list.length;
    if (beforeCursor != null) {
      final idx = list.indexWhere((m) => m.messageId == beforeCursor);
      if (idx >= 0) {
        end = idx;
      }
    }
    final start = (end - limit).clamp(0, end);
    final slice = list.sublist(start, end);
    return MessagePageResult(
      messages: slice,
      hasMore: start > 0,
      nextBeforeCursor: start > 0 ? slice.first.messageId : null,
    );
  }

  @override
  Future<void> markConversationRead(String conversationId) async {
    final idx =
        _conversations.indexWhere((c) => c.conversationId == conversationId);
    if (idx >= 0) {
      _conversations[idx] = _conversations[idx].copyWith(unreadCount: 0);
    }
  }

  @override
  Future<void> saveDraft({
    required String conversationId,
    required String draftText,
  }) async {
    final idx =
        _conversations.indexWhere((c) => c.conversationId == conversationId);
    if (idx >= 0) {
      _conversations[idx] = _conversations[idx].copyWith(draftText: draftText);
    }
  }

  @override
  Future<SendMessageResult> sendTextMessage({
    required String conversationId,
    required String body,
    bool confirmMemberChange = false,
  }) async {
    final convIdx =
        _conversations.indexWhere((c) => c.conversationId == conversationId);
    if (convIdx < 0) {
      throw const WeiYiCoreException(
        code: 'conversation_not_found',
        message: '会话不存在',
      );
    }
    final conv = _conversations[convIdx];
    if (conv.isGroup && conv.memberChangedSinceDraft && !confirmMemberChange) {
      throw const WeiYiCoreException(
        code: 'group_member_changed',
        message: WeiYiCopy.groupMemberChangedTitle,
      );
    }

    final nowMs = DateTime.now().millisecondsSinceEpoch;
    final expiresAtMs = nowMs + kWeiYiRelayRetentionDays * 86400 * 1000;
    final self = identity ??
        const LocalIdentity(
          accountId: 'self',
          deviceId: 'self_dev',
          nickname: '我',
          safetyFingerprint: '',
          createdAtMs: 0,
        );

    final status = simulateStorageFull
        ? MessageDeliveryStatus.storageFull
        : (isOnline
            ? MessageDeliveryStatus.relayAccepted
            : MessageDeliveryStatus.pending);

    final msg = ChatMessage(
      messageId: _nextId('msg'),
      conversationId: conversationId,
      kind: MessageKind.text,
      senderId: self.accountId,
      senderName: self.nickname,
      isOutgoing: true,
      body: body,
      createdAtMs: nowMs,
      deliveryStatus: status,
      canCancelBeforeSend: status == MessageDeliveryStatus.pending,
      expiresAtMs: expiresAtMs,
      replicas: status == MessageDeliveryStatus.relayAccepted
          ? _relays
              .where((r) => r.enabled)
              .map(
                (r) => ReplicaStatusItem(
                  relayId: r.relayId,
                  relayLabel: r.displayName,
                  state: r.healthStatus == RelayHealthStatus.healthy
                      ? ReplicaAcceptanceState.accepted
                      : ReplicaAcceptanceState.failed,
                  acceptedAtMs: nowMs,
                  expiresAtMs: expiresAtMs,
                ),
              )
              .toList()
          : const <ReplicaStatusItem>[],
    );

    if (!simulateStorageFull) {
      _messages.putIfAbsent(conversationId, () => <ChatMessage>[]).add(msg);
      _conversations[convIdx] = conv.copyWith(
        lastMessagePreview: body,
        lastSenderName: self.nickname,
        updatedAtMs: nowMs,
        draftText: '',
        memberChangedSinceDraft: false,
      );
    }

    return SendMessageResult(message: msg);
  }

  @override
  Future<void> cancelPendingMessage({
    required String conversationId,
    required String messageId,
  }) async {
    _messages[conversationId]?.removeWhere(
      (m) =>
          m.messageId == messageId &&
          m.deliveryStatus == MessageDeliveryStatus.pending &&
          m.canCancelBeforeSend,
    );
  }

  @override
  Future<void> retryMessage({
    required String conversationId,
    required String messageId,
  }) async {
    final list = _messages[conversationId];
    if (list == null) {
      return;
    }
    final idx = list.indexWhere((m) => m.messageId == messageId);
    if (idx >= 0) {
      list[idx] = list[idx].copyWith(
        deliveryStatus: isOnline
            ? MessageDeliveryStatus.relayAccepted
            : MessageDeliveryStatus.pending,
        canCancelBeforeSend: !isOnline,
      );
    }
  }

  @override
  Future<ChatMessage> resendExpiredAsNewMessage({
    required String conversationId,
    required String originalMessageId,
  }) async {
    final list = _messages[conversationId] ?? const <ChatMessage>[];
    final original = list.firstWhere((m) => m.messageId == originalMessageId);
    final res = await sendTextMessage(
      conversationId: conversationId,
      body: original.body,
      confirmMemberChange: true,
    );
    return res.message;
  }

  @override
  Future<void> deleteLocalMessage({
    required String conversationId,
    required String messageId,
  }) async {
    _messages[conversationId]?.removeWhere((m) => m.messageId == messageId);
  }

  @override
  Future<List<LocalSearchHit>> searchLocalMessages(String query) async {
    final q = query.trim().toLowerCase();
    if (q.isEmpty) {
      return const <LocalSearchHit>[];
    }
    final hits = <LocalSearchHit>[];
    for (final conv in _conversations) {
      final list = _messages[conv.conversationId] ?? const <ChatMessage>[];
      for (final msg in list) {
        if (msg.body.toLowerCase().contains(q)) {
          hits.add(
            LocalSearchHit(
              conversationId: conv.conversationId,
              conversationTitle: conv.title,
              isGroup: conv.isGroup,
              messageId: msg.messageId,
              senderName: msg.isOutgoing ? '我' : msg.senderName,
              snippet: msg.body,
              createdAtMs: msg.createdAtMs,
            ),
          );
        }
      }
    }
    return hits;
  }

  @override
  Future<ConversationSummary> createGroup({
    required String name,
    required List<String> memberContactIds,
  }) async {
    // 含群主在内不得超过 20 人
    if (memberContactIds.length + 1 > kWeiYiGroupMemberLimit) {
      throw const WeiYiCoreException(
        code: 'group_member_limit_exceeded',
        message: '群人数已达 20 人上限（含群主与待处理邀请预留名额）',
      );
    }
    final groupId = _nextId('grp');
    final nowMs = DateTime.now().millisecondsSinceEpoch;
    final self = identity ??
        const LocalIdentity(
          accountId: 'self',
          deviceId: 'self_dev',
          nickname: '我',
          safetyFingerprint: 'SELF FP',
          createdAtMs: 0,
        );
    final pendingInvites = memberContactIds.map((cid) {
      final c = _contacts.firstWhere((e) => e.contactId == cid);
      return GroupPendingInvite(
        inviteId: _nextId('ginv'),
        targetAccountId: c.contactId,
        targetNickname: c.nickname,
        createdAtMs: nowMs,
        expiresAtMs: nowMs + kWeiYiRelayRetentionDays * 86400 * 1000,
      );
    }).toList();

    _groupDetails[groupId] = GroupDetailInfo(
      groupId: groupId,
      name: name.trim(),
      ownerAccountId: self.accountId,
      isSelfOwner: true,
      membershipState: GroupMembershipState.active,
      epoch: 1,
      members: <GroupMemberItem>[
        GroupMemberItem(
          accountId: self.accountId,
          nickname: self.nickname,
          safetyFingerprint: self.safetyFingerprint,
          isOwner: true,
          isSelf: true,
          joinedAtMs: nowMs,
        ),
      ],
      pendingInvites: pendingInvites,
    );

    final conv = ConversationSummary(
      conversationId: groupId,
      type: ConversationType.group,
      title: name.trim(),
      unreadCount: 0,
      updatedAtMs: nowMs,
      memberCount: 1,
      pendingInviteCount: pendingInvites.length,
      isOwner: true,
    );
    _conversations.insert(0, conv);
    _messages[groupId] = <ChatMessage>[
      ChatMessage(
        messageId: _nextId('sys'),
        conversationId: groupId,
        kind: MessageKind.systemEvent,
        senderId: 'system',
        senderName: '系统',
        isOutgoing: false,
        body: '你创建了群聊「${name.trim()}」，已发出 ${pendingInvites.length} 份待处理邀请',
        createdAtMs: nowMs,
        deliveryStatus: MessageDeliveryStatus.deviceDelivered,
      ),
    ];
    return conv;
  }

  @override
  Future<GroupDetailInfo> getGroupDetail(String groupId) async {
    final existing = _groupDetails[groupId];
    if (existing != null) {
      return existing;
    }
    throw const WeiYiCoreException(
      code: 'group_not_found',
      message: '未找到群聊信息',
    );
  }

  @override
  Future<void> inviteGroupMembers({
    required String groupId,
    required List<String> contactIds,
  }) async {
    final detail = await getGroupDetail(groupId);
    if (!detail.isSelfOwner) {
      throw const WeiYiCoreException(
        code: 'forbidden',
        message: '仅群主可邀请新成员',
      );
    }
    if (detail.reservedSlots + contactIds.length > kWeiYiGroupMemberLimit) {
      throw const WeiYiCoreException(
        code: 'group_member_limit_exceeded',
        message: '超出 20 人上限（含群主及待处理邀请名额）',
      );
    }
    final nowMs = DateTime.now().millisecondsSinceEpoch;
    final added = contactIds.map((cid) {
      final c = _contacts.firstWhere((e) => e.contactId == cid);
      return GroupPendingInvite(
        inviteId: _nextId('ginv'),
        targetAccountId: c.contactId,
        targetNickname: c.nickname,
        createdAtMs: nowMs,
        expiresAtMs: nowMs + kWeiYiRelayRetentionDays * 86400 * 1000,
      );
    }).toList();
    _groupDetails[groupId] = GroupDetailInfo(
      groupId: detail.groupId,
      name: detail.name,
      ownerAccountId: detail.ownerAccountId,
      isSelfOwner: detail.isSelfOwner,
      membershipState: detail.membershipState,
      epoch: detail.epoch,
      members: detail.members,
      pendingInvites: <GroupPendingInvite>[...detail.pendingInvites, ...added],
    );
  }

  @override
  Future<void> cancelGroupPendingInvite({
    required String groupId,
    required String inviteId,
  }) async {
    final detail = await getGroupDetail(groupId);
    _groupDetails[groupId] = GroupDetailInfo(
      groupId: detail.groupId,
      name: detail.name,
      ownerAccountId: detail.ownerAccountId,
      isSelfOwner: detail.isSelfOwner,
      membershipState: detail.membershipState,
      epoch: detail.epoch,
      members: detail.members,
      pendingInvites:
          detail.pendingInvites.where((i) => i.inviteId != inviteId).toList(),
    );
  }

  @override
  Future<void> removeGroupMember({
    required String groupId,
    required String targetAccountId,
  }) async {
    final detail = await getGroupDetail(groupId);
    if (!detail.isSelfOwner) {
      throw const WeiYiCoreException(
        code: 'forbidden',
        message: '仅群主可移除成员',
      );
    }
    final remaining =
        detail.members.where((m) => m.accountId != targetAccountId).toList();
    _groupDetails[groupId] = GroupDetailInfo(
      groupId: detail.groupId,
      name: detail.name,
      ownerAccountId: detail.ownerAccountId,
      isSelfOwner: detail.isSelfOwner,
      membershipState: detail.membershipState,
      epoch: detail.epoch + 1,
      members: remaining,
      pendingInvites: detail.pendingInvites,
    );
    final idx = _conversations.indexWhere((c) => c.conversationId == groupId);
    if (idx >= 0) {
      _conversations[idx] = _conversations[idx].copyWith(
        memberCount: remaining.length,
        memberVersion: _conversations[idx].memberVersion + 1,
      );
    }
  }

  @override
  Future<void> leaveGroup(String groupId) async {
    final detail = await getGroupDetail(groupId);
    if (detail.isSelfOwner && detail.members.length > 1) {
      throw const WeiYiCoreException(
        code: 'owner_cannot_leave',
        message: WeiYiCopy.groupOwnerCannotLeave,
      );
    }
    _groupDetails[groupId] = GroupDetailInfo(
      groupId: detail.groupId,
      name: detail.name,
      ownerAccountId: detail.ownerAccountId,
      isSelfOwner: detail.isSelfOwner,
      membershipState: GroupMembershipState.leavingPending,
      epoch: detail.epoch,
      members: detail.members,
      pendingInvites: detail.pendingInvites,
    );
    final idx = _conversations.indexWhere((c) => c.conversationId == groupId);
    if (idx >= 0) {
      _conversations[idx] = _conversations[idx].copyWith(
        groupMembershipState: GroupMembershipState.leavingPending,
      );
    }
  }

  @override
  Future<List<RelayNodeInfo>> listRelays() async =>
      List<RelayNodeInfo>.unmodifiable(_relays);

  @override
  Future<RelayNodeInfo> addRelay({
    required String baseUrl,
    required String displayName,
  }) async {
    final relay = RelayNodeInfo(
      relayId: _nextId('relay'),
      baseUrl: baseUrl.trim(),
      displayName: displayName.trim().isEmpty ? baseUrl.trim() : displayName.trim(),
      isDefaultRecommended: false,
      enabled: true,
      healthStatus: RelayHealthStatus.healthy,
      syncState: RelaySyncState.synced,
      lastCheckedAtMs: DateTime.now().millisecondsSinceEpoch,
    );
    _relays.add(relay);
    return relay;
  }

  @override
  Future<RelayNodeInfo> importRelayProvisioningBundle({
    required String bundleJson,
  }) async {
    // Widget 测试驱动不验签；保留真实驱动的 API 形状并使用固定测试节点。
    final relay = await addRelay(
      baseUrl: 'https://imported-relay.example.test',
      displayName: '已导入驿站',
    );
    return relay;
  }

  @override
  Future<void> removeRelay(String relayId) async {
    _relays.removeWhere((r) => r.relayId == relayId);
  }

  @override
  Future<void> removeAllDefaultRelays() async {
    _relays.removeWhere((r) => r.isDefaultRecommended);
  }

  @override
  Future<void> setRelayEnabled({
    required String relayId,
    required bool enabled,
  }) async {
    final idx = _relays.indexWhere((r) => r.relayId == relayId);
    if (idx >= 0) {
      _relays[idx] = _relays[idx].copyWith(enabled: enabled);
    }
  }

  @override
  Future<RelayNodeInfo> checkRelayHealth(String relayId) async {
    final idx = _relays.indexWhere((r) => r.relayId == relayId);
    final updated = _relays[idx].copyWith(
      healthStatus:
          isOnline ? RelayHealthStatus.healthy : RelayHealthStatus.unreachable,
      lastCheckedAtMs: DateTime.now().millisecondsSinceEpoch,
    );
    _relays[idx] = updated;
    return updated;
  }

  @override
  Future<void> triggerSync() async {
    syncCallCount += 1;
    await onSyncForTest?.call();
  }

  @override
  Future<void> setNetworkOnline(bool online) async {
    isOnline = online;
  }

  @override
  Future<void> updatePrivacySettings(PrivacySettings settings) async {}
}
