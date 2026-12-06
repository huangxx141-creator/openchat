import '../models/weiyi_models.dart';

/// Rust 核心 FFI 命令错误（携带结构化错误码，供 UI 精确映射到中文状态与操作）。
class WeiYiCoreException implements Exception {
  const WeiYiCoreException({
    required this.code,
    required this.message,
    this.retryAfterSecs,
  });

  final String code;
  final String message;
  final int? retryAfterSecs;

  bool get isStorageFull => code == 'storage_full';
  bool get isGroupLimitReached =>
      code == 'group_capacity_reached' ||
      code == 'group_member_limit_exceeded';
  bool get isMemberChanged =>
      code == 'group_membership_changed' || code == 'group_member_changed';
  bool get isInviteExpired =>
      code == 'invite_expired' ||
      code == 'expired' ||
      code == 'invalid_invite_or_route';
  bool get isInviteUsed => code == 'invite_already_used';
  bool get isFingerprintChanged =>
      code == 'identity_changed' || code == 'fingerprint_changed';
  bool get isDeviceNotSecure =>
      code == 'keystore_unavailable' || code == 'device_not_secure';

  @override
  String toString() => 'WeiYiCoreException($code): $message';
}

/// Rust 核心推送给 UI 的单条脱敏领域事件（绝不含私钥或通知明文正文）。
class WeiYiCoreEvent {
  const WeiYiCoreEvent({
    required this.eventType,
    required this.payload,
  });

  final String eventType;
  final Map<String, dynamic> payload;

  factory WeiYiCoreEvent.fromJson(Map<String, dynamic> json) {
    return WeiYiCoreEvent(
      eventType:
          (json['event'] ?? json['event_type'] ?? json['type'] ?? '') as String,
      payload: (json['payload'] as Map<String, dynamic>?) ??
          Map<String, dynamic>.from(json),
    );
  }
}

/// A single native session already unlocked by Android Keystore.
class WeiYiInitConfig {
  const WeiYiInitConfig({required this.nativeHandle});

  final int nativeHandle;
}

/// 发送消息结果（区分已进入本地队列与空间不足未保存等边界）。
class SendMessageResult {
  const SendMessageResult({
    required this.message,
    this.requiresMemberChangeConfirmation = false,
  });

  final ChatMessage message;
  final bool requiresMemberChangeConfirmation;
}

/// 面向 Flutter UI 的 OpenChat 核心抽象接口。
///
/// 生产构建默认且仅使用 [WeiYiFfiBridge]（直连真实 `libweiyi_ffi.so`）。
/// 测试代码可在 `test/` 中注入明确标记仅用于测试的驱动。
abstract class WeiYiCoreClient {
  Future<String> getFfiVersion();

  Future<void> initialize(WeiYiInitConfig config);

  Future<void> shutdown();

  Future<List<WeiYiCoreEvent>> pollEvents();

  // 身份与邀请
  Future<LocalIdentity?> getLocalIdentity();

  Future<LocalIdentity> createLocalIdentity({required String nickname});

  Future<GeneratedInvitePayload> createSingleUseInvite();

  Future<ParsedInviteCard> parseInviteToken(String rawToken);

  Future<ContactItem> confirmAddContact({
    required String rawToken,
    required bool isOnline,
  });

  // 联系人与待处理邀请
  Future<List<ContactItem>> listContacts();

  Future<List<IncomingRequest>> listIncomingRequests();

  Future<void> respondIncomingRequest({
    required String requestId,
    required IncomingRequestKind kind,
    required bool accept,
  });

  Future<void> confirmContactFingerprint(String contactId);

  Future<void> setContactBlocked({
    required String contactId,
    required bool blocked,
  });

  Future<void> deleteContact(String contactId);

  // 会话、草稿、消息与本地搜索
  Future<List<ConversationSummary>> listConversations();

  Future<ConversationSummary> openOrCreateDirectConversation(String contactId);

  Future<MessagePageResult> listMessages({
    required String conversationId,
    String? beforeCursor,
    int limit = 40,
  });

  Future<void> markConversationRead(String conversationId);

  Future<void> saveDraft({
    required String conversationId,
    required String draftText,
  });

  Future<SendMessageResult> sendTextMessage({
    required String conversationId,
    required String body,
    bool confirmMemberChange = false,
  });

  Future<void> cancelPendingMessage({
    required String conversationId,
    required String messageId,
  });

  Future<void> retryMessage({
    required String conversationId,
    required String messageId,
  });

  Future<ChatMessage> resendExpiredAsNewMessage({
    required String conversationId,
    required String originalMessageId,
  });

  Future<void> deleteLocalMessage({
    required String conversationId,
    required String messageId,
  });

  Future<List<LocalSearchHit>> searchLocalMessages(String query);

  // 群聊管理（20 人上限、群主控制、普通成员退群）
  Future<ConversationSummary> createGroup({
    required String name,
    required List<String> memberContactIds,
  });

  Future<GroupDetailInfo> getGroupDetail(String groupId);

  Future<void> inviteGroupMembers({
    required String groupId,
    required List<String> contactIds,
  });

  Future<void> cancelGroupPendingInvite({
    required String groupId,
    required String inviteId,
  });

  Future<void> removeGroupMember({
    required String groupId,
    required String targetAccountId,
  });

  Future<void> leaveGroup(String groupId);

  // 驿站管理、同步与隐私设置
  Future<List<RelayNodeInfo>> listRelays();

  Future<RelayNodeInfo> addRelay({
    required String baseUrl,
    required String displayName,
  });

  /// 导入节点 CLI 离线签发、绑定本机 device_id 的真实能力授权。
  /// 生产路径不得通过普通 URL 添加生成占位令牌。
  Future<RelayNodeInfo> importRelayProvisioningBundle({
    required String bundleJson,
  });

  Future<void> removeRelay(String relayId);

  Future<void> removeAllDefaultRelays();

  Future<void> setRelayEnabled({
    required String relayId,
    required bool enabled,
  });

  Future<RelayNodeInfo> checkRelayHealth(String relayId);

  Future<void> triggerSync();

  Future<void> setNetworkOnline(bool online);

  Future<void> updatePrivacySettings(PrivacySettings settings);
}
