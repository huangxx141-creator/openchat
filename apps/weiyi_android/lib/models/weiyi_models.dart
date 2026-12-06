import 'package:flutter/foundation.dart';

/// 群聊成员数硬上限（含群主及待处理邀请预留名额）。
const int kWeiYiGroupMemberLimit = 20;

/// 驿站单条消息固定最长寄存天数（7 天）。
const int kWeiYiRelayRetentionDays = 7;

/// OpenChat 单次使用邀请口令规范前缀（对齐 `crates/weiyi-protocol` 的 `INVITE_CODE_PREFIX`）。
const String kWeiYiInviteCodePrefix = 'weiyi:v1:invite:';

/// 本机身份摘要（私钥绝不离开 Rust 核心层，UI 仅持有公开摘要与安全指纹）。
@immutable
class LocalIdentity {
  const LocalIdentity({
    required this.accountId,
    required this.deviceId,
    required this.nickname,
    required this.safetyFingerprint,
    required this.createdAtMs,
  });

  final String accountId;
  final String deviceId;
  final String nickname;

  /// 可供双方当面/语音核对的安全指纹字符串（如分组十六进制或数字串）。
  final String safetyFingerprint;
  final int createdAtMs;

  factory LocalIdentity.fromJson(Map<String, dynamic> json) {
    return LocalIdentity(
      accountId: (json['account_id'] ?? '') as String,
      deviceId: (json['device_id'] ?? '') as String,
      nickname: (json['nickname'] ?? '') as String,
      safetyFingerprint: (json['safety_fingerprint'] ?? '') as String,
      createdAtMs: (json['created_at_ms'] as num?)?.toInt() ?? 0,
    );
  }

  Map<String, dynamic> toJson() => <String, dynamic>{
        'account_id': accountId,
        'device_id': deviceId,
        'nickname': nickname,
        'safety_fingerprint': safetyFingerprint,
        'created_at_ms': createdAtMs,
      };
}

/// 驿站节点配置与健康/同步状态。
enum RelayHealthStatus {
  healthy,
  unreachable,
  clockUntrusted,
  quotaHighWatermark,
  rateLimited,
  unknown,
}

enum RelaySyncState {
  synced,
  syncing,
  retryPending,
  idle,
}

@immutable
class RelayNodeInfo {
  const RelayNodeInfo({
    required this.relayId,
    required this.baseUrl,
    required this.displayName,
    required this.isDefaultRecommended,
    required this.enabled,
    required this.healthStatus,
    required this.syncState,
    this.lastCheckedAtMs,
    this.backlogCount,
    this.errorDetail,
  });

  final String relayId;
  final String baseUrl;
  final String displayName;
  final bool isDefaultRecommended;
  final bool enabled;
  final RelayHealthStatus healthStatus;
  final RelaySyncState syncState;
  final int? lastCheckedAtMs;
  final int? backlogCount;
  final String? errorDetail;

  RelayNodeInfo copyWith({
    String? displayName,
    bool? enabled,
    RelayHealthStatus? healthStatus,
    RelaySyncState? syncState,
    int? lastCheckedAtMs,
    int? backlogCount,
    String? errorDetail,
  }) {
    return RelayNodeInfo(
      relayId: relayId,
      baseUrl: baseUrl,
      displayName: displayName ?? this.displayName,
      isDefaultRecommended: isDefaultRecommended,
      enabled: enabled ?? this.enabled,
      healthStatus: healthStatus ?? this.healthStatus,
      syncState: syncState ?? this.syncState,
      lastCheckedAtMs: lastCheckedAtMs ?? this.lastCheckedAtMs,
      backlogCount: backlogCount ?? this.backlogCount,
      errorDetail: errorDetail,
    );
  }

  factory RelayNodeInfo.fromJson(Map<String, dynamic> json) {
    return RelayNodeInfo(
      relayId: (json['relay_id'] ?? '') as String,
      baseUrl: (json['base_url'] ?? '') as String,
      displayName: (json['display_name'] ?? json['base_url'] ?? '') as String,
      isDefaultRecommended: (json['is_default_recommended'] as bool?) ?? false,
      enabled: (json['enabled'] as bool?) ?? true,
      healthStatus: _parseRelayHealth(json['health_status'] as String?),
      syncState: _parseRelaySync(json['sync_state'] as String?),
      lastCheckedAtMs: (json['last_checked_at_ms'] as num?)?.toInt(),
      backlogCount: (json['backlog_count'] as num?)?.toInt(),
      errorDetail: json['error_detail'] as String?,
    );
  }

  static RelayHealthStatus _parseRelayHealth(String? raw) {
    switch (raw) {
      case 'healthy':
        return RelayHealthStatus.healthy;
      case 'unreachable':
        return RelayHealthStatus.unreachable;
      case 'clock_untrusted':
        return RelayHealthStatus.clockUntrusted;
      case 'quota_exceeded':
      case 'quota_high_watermark':
        return RelayHealthStatus.quotaHighWatermark;
      case 'rate_limited':
        return RelayHealthStatus.rateLimited;
      default:
        return RelayHealthStatus.unknown;
    }
  }

  static RelaySyncState _parseRelaySync(String? raw) {
    switch (raw) {
      case 'synced':
        return RelaySyncState.synced;
      case 'syncing':
        return RelaySyncState.syncing;
      case 'retry_pending':
        return RelaySyncState.retryPending;
      default:
        return RelaySyncState.idle;
    }
  }
}

/// 联系人验证与关系状态。
enum ContactVerificationState {
  verified,
  waitingConnection,
  fingerprintChanged,
}

@immutable
class ContactItem {
  const ContactItem({
    required this.contactId,
    required this.nickname,
    required this.safetyFingerprint,
    required this.verificationState,
    required this.blocked,
    required this.relayEndpoints,
    this.conversationId,
    this.addedAtMs = 0,
  });

  final String contactId;
  final String nickname;
  final String safetyFingerprint;
  final ContactVerificationState verificationState;
  final bool blocked;
  final List<String> relayEndpoints;
  final String? conversationId;
  final int addedAtMs;

  ContactItem copyWith({
    String? nickname,
    String? safetyFingerprint,
    ContactVerificationState? verificationState,
    bool? blocked,
    List<String>? relayEndpoints,
    String? conversationId,
  }) {
    return ContactItem(
      contactId: contactId,
      nickname: nickname ?? this.nickname,
      safetyFingerprint: safetyFingerprint ?? this.safetyFingerprint,
      verificationState: verificationState ?? this.verificationState,
      blocked: blocked ?? this.blocked,
      relayEndpoints: relayEndpoints ?? this.relayEndpoints,
      conversationId: conversationId ?? this.conversationId,
      addedAtMs: addedAtMs,
    );
  }

  factory ContactItem.fromJson(Map<String, dynamic> json) {
    final trustRaw =
        (json['verification_state'] ?? json['trust_state']) as String?;
    final isBlocked = (json['blocked'] as bool?) ?? (trustRaw == 'blocked');
    return ContactItem(
      contactId: (json['contact_id'] ?? '') as String,
      nickname: (json['nickname'] ?? '') as String,
      safetyFingerprint: (json['safety_fingerprint'] ?? '') as String,
      verificationState: _parseVerificationState(trustRaw),
      blocked: isBlocked,
      relayEndpoints: ((json['relay_endpoints'] as List<dynamic>?) ?? const [])
          .map((e) => e.toString())
          .toList(),
      conversationId: json['conversation_id'] as String?,
      addedAtMs: (json['added_at_ms'] as num?)?.toInt() ?? 0,
    );
  }

  static ContactVerificationState _parseVerificationState(String? raw) {
    switch (raw) {
      case 'verified':
      case 'blocked':
        return ContactVerificationState.verified;
      case 'identity_changed':
      case 'fingerprint_changed':
        return ContactVerificationState.fingerprintChanged;
      default:
        return ContactVerificationState.waitingConnection;
    }
  }
}

/// 邀请解析结果（用于扫码/口令确认页，绝不打开外部 URL）。
enum InviteParseStatus {
  valid,
  expired,
  alreadyUsed,
  externalUrlBlocked,
  invalidFormat,
}

@immutable
class ParsedInviteCard {
  const ParsedInviteCard({
    required this.status,
    required this.rawToken,
    this.inviteId,
    this.peerNickname,
    this.peerFingerprint,
    this.localFingerprint,
    this.relaySummary = const <String>[],
    this.expiresAtMs,
    this.errorMessage,
  });

  final InviteParseStatus status;
  final String rawToken;
  final String? inviteId;
  final String? peerNickname;
  final String? peerFingerprint;
  final String? localFingerprint;
  final List<String> relaySummary;
  final int? expiresAtMs;
  final String? errorMessage;

  bool get isActionable => status == InviteParseStatus.valid;

  factory ParsedInviteCard.fromJson(
    Map<String, dynamic> json, {
    required String rawToken,
    String? fallbackLocalFingerprint,
  }) {
    return ParsedInviteCard(
      status: _parseStatus(json['status'] as String?),
      rawToken: rawToken,
      inviteId: json['invite_id'] as String?,
      peerNickname: json['peer_nickname'] as String?,
      peerFingerprint: json['peer_fingerprint'] as String?,
      localFingerprint:
          (json['local_fingerprint'] as String?) ?? fallbackLocalFingerprint,
      relaySummary: ((json['relay_summary'] as List<dynamic>?) ?? const [])
          .map((e) => e.toString())
          .toList(),
      expiresAtMs: (json['expires_at_ms'] as num?)?.toInt(),
      errorMessage: json['error_message'] as String?,
    );
  }

  static InviteParseStatus _parseStatus(String? raw) {
    switch (raw) {
      case 'valid':
        return InviteParseStatus.valid;
      case 'expired':
        return InviteParseStatus.expired;
      case 'already_used':
        return InviteParseStatus.alreadyUsed;
      case 'external_url_blocked':
        return InviteParseStatus.externalUrlBlocked;
      default:
        return InviteParseStatus.invalidFormat;
    }
  }
}

/// 本机生成的单次使用邀请卡片（离线可展示）。
@immutable
class GeneratedInvitePayload {
  const GeneratedInvitePayload({
    required this.inviteId,
    required this.token,
    required this.expiresAtMs,
    required this.safetyFingerprint,
    required this.relaySummary,
  });

  final String inviteId;
  final String token;
  final int expiresAtMs;
  final String safetyFingerprint;
  final List<String> relaySummary;

  factory GeneratedInvitePayload.fromJson(Map<String, dynamic> json) {
    return GeneratedInvitePayload(
      inviteId: (json['invite_id'] ?? '') as String,
      token: (json['token'] ?? '') as String,
      expiresAtMs: (json['expires_at_ms'] as num?)?.toInt() ?? 0,
      safetyFingerprint: (json['safety_fingerprint'] ?? '') as String,
      relaySummary: ((json['relay_summary'] as List<dynamic>?) ?? const [])
          .map((e) => e.toString())
          .toList(),
    );
  }
}

/// 联系人页待处理加友/群邀请项。
enum IncomingRequestKind {
  contactConfirmation,
  groupInvite,
}

@immutable
class IncomingRequest {
  const IncomingRequest({
    required this.requestId,
    required this.kind,
    required this.fromNickname,
    required this.fromFingerprint,
    required this.createdAtMs,
    this.groupId,
    this.groupName,
    this.expiresAtMs,
  });

  final String requestId;
  final IncomingRequestKind kind;
  final String fromNickname;
  final String fromFingerprint;
  final int createdAtMs;
  final String? groupId;
  final String? groupName;
  final int? expiresAtMs;

  factory IncomingRequest.fromJson(Map<String, dynamic> json) {
    final kindRaw = (json['kind'] ?? '') as String;
    return IncomingRequest(
      requestId: (json['request_id'] ?? '') as String,
      kind: kindRaw == 'group_invite'
          ? IncomingRequestKind.groupInvite
          : IncomingRequestKind.contactConfirmation,
      fromNickname: (json['from_nickname'] ?? '') as String,
      fromFingerprint: (json['from_fingerprint'] ?? '') as String,
      createdAtMs: (json['created_at_ms'] as num?)?.toInt() ?? 0,
      groupId: json['group_id'] as String?,
      groupName: json['group_name'] as String?,
      expiresAtMs: (json['expires_at_ms'] as num?)?.toInt(),
    );
  }
}

/// 会话类型（仅单聊与群聊，严禁朋友圈或其它扩展类型）。
enum ConversationType {
  direct,
  group,
}

/// 群聊中本机成员状态。
enum GroupMembershipState {
  active,
  leavingPending,
  left,
  removed,
  epochGapUnrecoverable,
}

/// 会话列表摘要项。
@immutable
class ConversationSummary {
  const ConversationSummary({
    required this.conversationId,
    required this.type,
    required this.title,
    required this.unreadCount,
    required this.updatedAtMs,
    this.lastMessagePreview = '',
    this.lastSenderName,
    this.draftText = '',
    this.memberCount = 2,
    this.pendingInviteCount = 0,
    this.isOwner = false,
    this.peerContactId,
    this.groupId,
    this.peerBlocked = false,
    this.fingerprintChanged = false,
    this.groupMembershipState = GroupMembershipState.active,
    this.memberVersion = 1,
    this.memberChangedSinceDraft = false,
  });

  final String conversationId;
  final ConversationType type;
  final String title;
  final int unreadCount;
  final int updatedAtMs;
  final String lastMessagePreview;
  final String? lastSenderName;
  final String draftText;
  final int memberCount;
  final int pendingInviteCount;
  final bool isOwner;
  final String? peerContactId;
  final String? groupId;
  final bool peerBlocked;
  final bool fingerprintChanged;
  final GroupMembershipState groupMembershipState;
  final int memberVersion;
  final bool memberChangedSinceDraft;

  bool get isGroup => type == ConversationType.group;
  bool get hasDraft => draftText.trim().isNotEmpty;

  /// 对齐 `weiyi-core` 中 `conversation_id` 与 `group_id` 分离字段，供群详情/群管理命令使用。
  String get effectiveGroupId =>
      (groupId != null && groupId!.isNotEmpty) ? groupId! : conversationId;

  ConversationSummary copyWith({
    String? title,
    int? unreadCount,
    int? updatedAtMs,
    String? lastMessagePreview,
    String? lastSenderName,
    String? draftText,
    int? memberCount,
    int? pendingInviteCount,
    bool? isOwner,
    bool? peerBlocked,
    bool? fingerprintChanged,
    GroupMembershipState? groupMembershipState,
    int? memberVersion,
    bool? memberChangedSinceDraft,
  }) {
    return ConversationSummary(
      conversationId: conversationId,
      type: type,
      title: title ?? this.title,
      unreadCount: unreadCount ?? this.unreadCount,
      updatedAtMs: updatedAtMs ?? this.updatedAtMs,
      lastMessagePreview: lastMessagePreview ?? this.lastMessagePreview,
      lastSenderName: lastSenderName ?? this.lastSenderName,
      draftText: draftText ?? this.draftText,
      memberCount: memberCount ?? this.memberCount,
      pendingInviteCount: pendingInviteCount ?? this.pendingInviteCount,
      isOwner: isOwner ?? this.isOwner,
      peerContactId: peerContactId,
      groupId: groupId,
      peerBlocked: peerBlocked ?? this.peerBlocked,
      fingerprintChanged: fingerprintChanged ?? this.fingerprintChanged,
      groupMembershipState: groupMembershipState ?? this.groupMembershipState,
      memberVersion: memberVersion ?? this.memberVersion,
      memberChangedSinceDraft:
          memberChangedSinceDraft ?? this.memberChangedSinceDraft,
    );
  }

  factory ConversationSummary.fromJson(Map<String, dynamic> json) {
    final typeRaw = (json['conversation_type'] ?? json['type'] ?? '') as String;
    return ConversationSummary(
      conversationId: (json['conversation_id'] ?? '') as String,
      type: typeRaw == 'group' ? ConversationType.group : ConversationType.direct,
      title: (json['title'] ?? '') as String,
      unreadCount: (json['unread_count'] as num?)?.toInt() ?? 0,
      updatedAtMs: (json['updated_at_ms'] as num?)?.toInt() ?? 0,
      lastMessagePreview: (json['last_message_preview'] ?? '') as String,
      lastSenderName: json['last_sender_name'] as String?,
      draftText: (json['draft_text'] ?? '') as String,
      memberCount: (json['member_count'] as num?)?.toInt() ?? 2,
      pendingInviteCount: (json['pending_invite_count'] as num?)?.toInt() ?? 0,
      isOwner: (json['is_owner'] as bool?) ?? false,
      peerContactId: json['peer_contact_id'] as String?,
      groupId: json['group_id'] as String?,
      peerBlocked: (json['peer_blocked'] as bool?) ?? false,
      fingerprintChanged: (json['fingerprint_changed'] as bool?) ?? false,
      groupMembershipState:
          _parseGroupState(json['group_membership_state'] as String?),
      memberVersion: (json['member_version'] as num?)?.toInt() ?? 1,
      memberChangedSinceDraft:
          (json['member_changed_since_draft'] as bool?) ?? false,
    );
  }

  static GroupMembershipState _parseGroupState(String? raw) {
    switch (raw) {
      case 'leave_pending':
      case 'leaving_pending':
        return GroupMembershipState.leavingPending;
      case 'left':
        return GroupMembershipState.left;
      case 'removed':
        return GroupMembershipState.removed;
      case 'epoch_gap_unrecoverable':
        return GroupMembershipState.epochGapUnrecoverable;
      default:
        return GroupMembershipState.active;
    }
  }
}

/// 消息类型（仅普通文本与群系统事件条，严禁图片/语音/红包/文件）。
enum MessageKind {
  text,
  systemEvent,
}

/// 单聊与群聊出站消息的投递状态（单调状态机）。
enum MessageDeliveryStatus {
  /// 本地队列中，尚未开始外投。
  pending,

  /// 至少一个有权驿站持久接纳。
  relayAccepted,

  /// 对端设备持久化落库并返回端到端已保存凭证（绝非已读）。
  deviceDelivered,

  /// 可恢复错误（如网络抖动、节点限流或两站暂不可达）。
  temporarilyFailed,

  /// 超过 7 天固定到期仍未收到对端设备持久化凭证。
  expiredUnconfirmed,

  /// 本地存储空间不足导致未能保存。
  storageFull,
}

/// 驿站单副本寄存状态（用于单聊详情展示双驿站副本）。
enum ReplicaAcceptanceState {
  pending,
  accepted,
  failed,
  expired,
}

@immutable
class ReplicaStatusItem {
  const ReplicaStatusItem({
    required this.relayId,
    required this.relayLabel,
    required this.state,
    this.acceptedAtMs,
    this.expiresAtMs,
    this.errorDetail,
  });

  final String relayId;
  final String relayLabel;
  final ReplicaAcceptanceState state;
  final int? acceptedAtMs;
  final int? expiresAtMs;
  final String? errorDetail;

  factory ReplicaStatusItem.fromJson(Map<String, dynamic> json) {
    return ReplicaStatusItem(
      relayId: (json['relay_id'] ?? '') as String,
      relayLabel: (json['relay_label'] ?? json['relay_id'] ?? '') as String,
      state: _parseReplicaState(json['state'] as String?),
      acceptedAtMs: (json['accepted_at_ms'] as num?)?.toInt(),
      expiresAtMs: (json['expires_at_ms'] as num?)?.toInt(),
      errorDetail: json['error_detail'] as String?,
    );
  }

  static ReplicaAcceptanceState _parseReplicaState(String? raw) {
    switch (raw) {
      case 'accepted':
        return ReplicaAcceptanceState.accepted;
      case 'failed':
        return ReplicaAcceptanceState.failed;
      case 'expired':
        return ReplicaAcceptanceState.expired;
      default:
        return ReplicaAcceptanceState.pending;
    }
  }
}

/// 群聊发送时冻结的单个接收者设备快照状态（对齐 `weiyi-protocol::ReplicaDeliveryState`，后续成员变更绝不回写）。
enum RecipientDeviceState {
  pendingRelay,
  relayAccepted,
  deviceReceived,
  retryableFailure,
  expiredUnconfirmed,
}

@immutable
class RecipientDeviceSnapshot {
  const RecipientDeviceSnapshot({
    required this.memberAccountId,
    required this.memberNickname,
    required this.deviceId,
    required this.state,
    this.updatedAtMs,
  });

  final String memberAccountId;
  final String memberNickname;
  final String deviceId;
  final RecipientDeviceState state;
  final int? updatedAtMs;

  factory RecipientDeviceSnapshot.fromJson(Map<String, dynamic> json) {
    return RecipientDeviceSnapshot(
      memberAccountId:
          (json['member_account_id'] ?? json['identity_id'] ?? '') as String,
      memberNickname: (json['member_nickname'] ??
          json['nickname'] ??
          json['identity_id'] ??
          '') as String,
      deviceId: (json['device_id'] ?? '') as String,
      state: _parseState(json['state'] as String?),
      updatedAtMs: (json['updated_at_ms'] as num?)?.toInt(),
    );
  }

  static RecipientDeviceState _parseState(String? raw) {
    switch (raw) {
      case 'relay_accepted':
        return RecipientDeviceState.relayAccepted;
      case 'device_delivered':
      case 'device_received':
        return RecipientDeviceState.deviceReceived;
      case 'retryable_failure':
      case 'temporarily_failed':
        return RecipientDeviceState.retryableFailure;
      case 'expired_unconfirmed':
        return RecipientDeviceState.expiredUnconfirmed;
      case 'pending':
      case 'pending_relay':
      default:
        return RecipientDeviceState.pendingRelay;
    }
  }
}

/// 单条会话消息。
@immutable
class ChatMessage {
  const ChatMessage({
    required this.messageId,
    required this.conversationId,
    required this.kind,
    required this.senderId,
    required this.senderName,
    required this.isOutgoing,
    required this.body,
    required this.createdAtMs,
    required this.deliveryStatus,
    this.canCancelBeforeSend = false,
    this.expiresAtMs,
    this.replicas = const <ReplicaStatusItem>[],
    this.recipientSnapshots = const <RecipientDeviceSnapshot>[],
    this.epoch,
    this.errorReason,
  });

  final String messageId;
  final String conversationId;
  final MessageKind kind;
  final String senderId;
  final String senderName;
  final bool isOutgoing;
  final String body;
  final int createdAtMs;
  final MessageDeliveryStatus deliveryStatus;

  /// 本地队列中且尚未外投前允许用户取消发送。
  final bool canCancelBeforeSend;

  /// 固定 7 天寄存截止时间戳（毫秒）。
  final int? expiresAtMs;
  final List<ReplicaStatusItem> replicas;

  /// 群聊消息发送时冻结的成员设备快照（排除发送者自身）。
  final List<RecipientDeviceSnapshot> recipientSnapshots;
  final int? epoch;
  final String? errorReason;

  int get deliveredDeviceCount => recipientSnapshots
      .where((e) => e.state == RecipientDeviceState.deviceReceived)
      .length;

  int get frozenRecipientCount => recipientSnapshots.length;

  ChatMessage copyWith({
    MessageDeliveryStatus? deliveryStatus,
    bool? canCancelBeforeSend,
    int? expiresAtMs,
    List<ReplicaStatusItem>? replicas,
    List<RecipientDeviceSnapshot>? recipientSnapshots,
    String? errorReason,
  }) {
    return ChatMessage(
      messageId: messageId,
      conversationId: conversationId,
      kind: kind,
      senderId: senderId,
      senderName: senderName,
      isOutgoing: isOutgoing,
      body: body,
      createdAtMs: createdAtMs,
      deliveryStatus: deliveryStatus ?? this.deliveryStatus,
      canCancelBeforeSend: canCancelBeforeSend ?? this.canCancelBeforeSend,
      expiresAtMs: expiresAtMs ?? this.expiresAtMs,
      replicas: replicas ?? this.replicas,
      recipientSnapshots: recipientSnapshots ?? this.recipientSnapshots,
      epoch: epoch,
      errorReason: errorReason ?? this.errorReason,
    );
  }

  factory ChatMessage.fromJson(Map<String, dynamic> json) {
    final kindRaw = (json['kind'] ?? 'text') as String;
    return ChatMessage(
      messageId: (json['message_id'] ?? '') as String,
      conversationId: (json['conversation_id'] ?? '') as String,
      kind: kindRaw == 'system_event'
          ? MessageKind.systemEvent
          : MessageKind.text,
      senderId: (json['sender_id'] ?? '') as String,
      senderName: (json['sender_name'] ?? '') as String,
      isOutgoing: (json['is_outgoing'] as bool?) ?? false,
      body: (json['body'] ?? '') as String,
      createdAtMs: (json['created_at_ms'] as num?)?.toInt() ?? 0,
      deliveryStatus:
          _parseDeliveryStatus(json['delivery_status'] as String?),
      canCancelBeforeSend: (json['can_cancel_before_send'] as bool?) ?? false,
      expiresAtMs: (json['expires_at_ms'] as num?)?.toInt(),
      replicas: ((json['replicas'] as List<dynamic>?) ?? const [])
          .whereType<Map<String, dynamic>>()
          .map(ReplicaStatusItem.fromJson)
          .toList(),
      recipientSnapshots:
          ((json['recipient_snapshots'] as List<dynamic>?) ?? const [])
              .whereType<Map<String, dynamic>>()
              .map(RecipientDeviceSnapshot.fromJson)
              .toList(),
      epoch: (json['epoch'] as num?)?.toInt(),
      errorReason: json['error_reason'] as String?,
    );
  }

  static MessageDeliveryStatus _parseDeliveryStatus(String? raw) {
    switch (raw) {
      case 'pending':
        return MessageDeliveryStatus.pending;
      case 'relay_accepted':
        return MessageDeliveryStatus.relayAccepted;
      case 'device_delivered':
        return MessageDeliveryStatus.deviceDelivered;
      case 'retryable_failure':
      case 'temporarily_failed':
      case 'relay_failed':
        return MessageDeliveryStatus.temporarilyFailed;
      case 'expired_unconfirmed':
        return MessageDeliveryStatus.expiredUnconfirmed;
      case 'storage_full':
        return MessageDeliveryStatus.storageFull;
      default:
        return MessageDeliveryStatus.pending;
    }
  }
}

/// 分页查询历史消息的结果。
@immutable
class MessagePageResult {
  const MessagePageResult({
    required this.messages,
    required this.hasMore,
    this.nextBeforeCursor,
  });

  final List<ChatMessage> messages;
  final bool hasMore;
  final String? nextBeforeCursor;

  factory MessagePageResult.fromJson(Map<String, dynamic> json) {
    return MessagePageResult(
      messages: ((json['messages'] as List<dynamic>?) ?? const [])
          .whereType<Map<String, dynamic>>()
          .map(ChatMessage.fromJson)
          .toList(),
      hasMore: (json['has_more'] as bool?) ?? false,
      nextBeforeCursor: json['next_before_cursor'] as String?,
    );
  }
}

/// 群成员信息。
@immutable
class GroupMemberItem {
  const GroupMemberItem({
    required this.accountId,
    required this.nickname,
    required this.safetyFingerprint,
    required this.isOwner,
    required this.isSelf,
    required this.joinedAtMs,
  });

  final String accountId;
  final String nickname;
  final String safetyFingerprint;
  final bool isOwner;
  final bool isSelf;
  final int joinedAtMs;

  factory GroupMemberItem.fromJson(Map<String, dynamic> json) {
    return GroupMemberItem(
      accountId: (json['account_id'] ?? '') as String,
      nickname: (json['nickname'] ?? '') as String,
      safetyFingerprint: (json['safety_fingerprint'] ?? '') as String,
      isOwner: (json['is_owner'] as bool?) ?? false,
      isSelf: (json['is_self'] as bool?) ?? false,
      joinedAtMs: (json['joined_at_ms'] as num?)?.toInt() ?? 0,
    );
  }
}

/// 群待处理邀请（仅群主可见）。
@immutable
class GroupPendingInvite {
  const GroupPendingInvite({
    required this.inviteId,
    required this.targetAccountId,
    required this.targetNickname,
    required this.createdAtMs,
    required this.expiresAtMs,
  });

  final String inviteId;
  final String targetAccountId;
  final String targetNickname;
  final int createdAtMs;
  final int expiresAtMs;

  factory GroupPendingInvite.fromJson(Map<String, dynamic> json) {
    return GroupPendingInvite(
      inviteId: (json['invite_id'] ?? '') as String,
      targetAccountId: (json['target_account_id'] ?? '') as String,
      targetNickname: (json['target_nickname'] ?? '') as String,
      createdAtMs: (json['created_at_ms'] as num?)?.toInt() ?? 0,
      expiresAtMs: (json['expires_at_ms'] as num?)?.toInt() ?? 0,
    );
  }
}

/// 群详情聚合视图。
@immutable
class GroupDetailInfo {
  const GroupDetailInfo({
    required this.groupId,
    required this.name,
    required this.ownerAccountId,
    required this.isSelfOwner,
    required this.membershipState,
    required this.epoch,
    required this.members,
    required this.pendingInvites,
  });

  final String groupId;
  final String name;
  final String ownerAccountId;
  final bool isSelfOwner;
  final GroupMembershipState membershipState;
  final int epoch;
  final List<GroupMemberItem> members;

  /// 仅当 [isSelfOwner] 为 true 时展示。
  final List<GroupPendingInvite> pendingInvites;

  /// 当前已占用的成员名额（含群主与待处理邀请预留）。
  int get reservedSlots => members.length + pendingInvites.length;

  /// 剩余可邀请名额。
  int get remainingSlots =>
      (kWeiYiGroupMemberLimit - reservedSlots).clamp(0, kWeiYiGroupMemberLimit);

  /// 群主尚有其他成员时禁止直接退群或转让。
  bool get canSelfLeave =>
      !isSelfOwner && membershipState == GroupMembershipState.active;

  factory GroupDetailInfo.fromJson(Map<String, dynamic> json) {
    return GroupDetailInfo(
      groupId: (json['group_id'] ?? '') as String,
      name: (json['name'] ?? '') as String,
      ownerAccountId: (json['owner_account_id'] ?? '') as String,
      isSelfOwner: (json['is_self_owner'] as bool?) ?? false,
      membershipState: ConversationSummary._parseGroupState(
        json['membership_state'] as String?,
      ),
      epoch: (json['epoch'] as num?)?.toInt() ?? 0,
      members: ((json['members'] as List<dynamic>?) ?? const [])
          .whereType<Map<String, dynamic>>()
          // 防御性过滤已离群/已移除的历史成员行，避免计入 20 人名额上限与成员列表
          .where((m) {
            final st = m['state'] as String?;
            return st != 'removed' && st != 'left';
          })
          .map(GroupMemberItem.fromJson)
          .toList(),
      pendingInvites: ((json['pending_invites'] as List<dynamic>?) ?? const [])
          .whereType<Map<String, dynamic>>()
          .map(GroupPendingInvite.fromJson)
          .toList(),
    );
  }
}

/// 本地加密库全文搜索命中结果（绝不经由驿站执行）。
@immutable
class LocalSearchHit {
  const LocalSearchHit({
    required this.conversationId,
    required this.conversationTitle,
    required this.isGroup,
    required this.messageId,
    required this.senderName,
    required this.snippet,
    required this.createdAtMs,
  });

  final String conversationId;
  final String conversationTitle;
  final bool isGroup;
  final String messageId;
  final String senderName;
  final String snippet;
  final int createdAtMs;

  factory LocalSearchHit.fromJson(Map<String, dynamic> json) {
    return LocalSearchHit(
      conversationId: (json['conversation_id'] ?? '') as String,
      conversationTitle: (json['conversation_title'] ?? '') as String,
      isGroup: (json['is_group'] as bool?) ?? false,
      messageId: (json['message_id'] ?? '') as String,
      senderName: (json['sender_name'] ?? '') as String,
      snippet: (json['snippet'] ?? '') as String,
      createdAtMs: (json['created_at_ms'] as num?)?.toInt() ?? 0,
    );
  }
}

/// 隐私设置（默认开启防截屏遮罩与通知隐藏正文）。
@immutable
class PrivacySettings {
  const PrivacySettings({
    this.flagSecureEnabled = true,
    this.hideNotificationBody = true,
    this.requireAuthForSensitiveViews = false,
  });

  final bool flagSecureEnabled;
  final bool hideNotificationBody;
  final bool requireAuthForSensitiveViews;

  PrivacySettings copyWith({
    bool? flagSecureEnabled,
    bool? hideNotificationBody,
    bool? requireAuthForSensitiveViews,
  }) {
    return PrivacySettings(
      flagSecureEnabled: flagSecureEnabled ?? this.flagSecureEnabled,
      hideNotificationBody: hideNotificationBody ?? this.hideNotificationBody,
      requireAuthForSensitiveViews:
          requireAuthForSensitiveViews ?? this.requireAuthForSensitiveViews,
    );
  }
}

/// Android Keystore 保护状态与真实硬件级别。
enum KeystoreHardwareLevel {
  strongBox,
  trustedEnvironment,
  software,
  unavailable,
}

@immutable
class KeystoreSecurityStatus {
  const KeystoreSecurityStatus({
    required this.isDeviceSecure,
    required this.hardwareLevel,
    required this.keyAlias,
    this.detail,
  });

  final bool isDeviceSecure;
  final KeystoreHardwareLevel hardwareLevel;
  final String keyAlias;
  final String? detail;

  factory KeystoreSecurityStatus.fromMap(Map<Object?, Object?> map) {
    return KeystoreSecurityStatus(
      isDeviceSecure: (map['is_device_secure'] as bool?) ?? false,
      hardwareLevel: _parseLevel(map['hardware_level'] as String?),
      keyAlias: (map['key_alias'] as String?) ?? '',
      detail: map['detail'] as String?,
    );
  }

  static KeystoreHardwareLevel _parseLevel(String? raw) {
    switch (raw) {
      case 'strong_box':
      case 'strongbox':
        return KeystoreHardwareLevel.strongBox;
      case 'tee':
      case 'trusted_environment':
        return KeystoreHardwareLevel.trustedEnvironment;
      case 'software':
        return KeystoreHardwareLevel.software;
      default:
        return KeystoreHardwareLevel.unavailable;
    }
  }

  /// 对齐 `crates/weiyi-ffi/include/weiyi_ffi.h` 中 `keystore_security_level` 约定值。
  String get ffiSecurityLevel {
    switch (hardwareLevel) {
      case KeystoreHardwareLevel.strongBox:
        return 'strong_box';
      case KeystoreHardwareLevel.trustedEnvironment:
        return 'tee';
      case KeystoreHardwareLevel.software:
        return 'software';
      case KeystoreHardwareLevel.unavailable:
        return 'unavailable';
    }
  }
}
