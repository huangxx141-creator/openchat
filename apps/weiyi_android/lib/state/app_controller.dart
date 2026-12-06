import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../ffi/weiyi_core_client.dart';
import '../models/status_copy.dart';
import '../models/weiyi_models.dart';
import '../platform/keystore_channel.dart';
import '../platform/notification_channel.dart';
import '../platform/security_channel.dart';

/// OpenChat 应用全局状态控制器。
///
/// 协调 Rust 核心（`WeiYiCoreClient`）与 Android 原生安全通道（Keystore / FLAG_SECURE / 隐私通知）。
class AppController extends ChangeNotifier with WidgetsBindingObserver {
  AppController({
    required this.core,
    required this.keystore,
    required this.security,
    required this.notifications,
    this.enableEventPolling = true,
    this.themeMode = ThemeMode.system,
  }) {
    WidgetsBinding.instance.addObserver(this);
  }

  final WeiYiCoreClient core;
  final KeystoreChannelClient keystore;
  final SecurityChannelClient security;
  final NotificationChannelClient notifications;
  final bool enableEventPolling;

  ThemeMode themeMode;

  bool _initializing = false;
  bool _initialized = false;
  bool _deviceNotSecureBlocked = false;
  String? _bootError;
  bool _isOnline = true;
  bool _isInForeground = true;
  bool _disposed = false;

  LocalIdentity? _identity;
  KeystoreSecurityStatus _keystoreStatus = const KeystoreSecurityStatus(
    isDeviceSecure: false,
    hardwareLevel: KeystoreHardwareLevel.unavailable,
    keyAlias: '',
  );
  PrivacySettings _privacySettings = const PrivacySettings();

  List<ConversationSummary> _conversations = const <ConversationSummary>[];
  List<ContactItem> _contacts = const <ContactItem>[];
  List<IncomingRequest> _incomingRequests = const <IncomingRequest>[];
  List<RelayNodeInfo> _relays = const <RelayNodeInfo>[];
  String _storageDir = '';

  Timer? _eventPollTimer;
  Timer? _syncTimer;
  Future<void>? _syncInFlight;

  bool get initializing => _initializing;
  bool get initialized => _initialized;
  bool get deviceNotSecureBlocked => _deviceNotSecureBlocked;
  String? get bootError => _bootError;
  bool get isOnline => _isOnline;
  LocalIdentity? get identity => _identity;
  bool get hasIdentity => _identity != null;
  KeystoreSecurityStatus get keystoreStatus => _keystoreStatus;
  PrivacySettings get privacySettings => _privacySettings;
  List<ConversationSummary> get conversations => _conversations;
  List<ContactItem> get contacts => _contacts;
  List<IncomingRequest> get incomingRequests => _incomingRequests;
  List<RelayNodeInfo> get relays => _relays;
  String get storageDir => _storageDir;

  int get totalUnreadCount =>
      _conversations.fold<int>(0, (sum, c) => sum + c.unreadCount);

  int get pendingRequestCount => _incomingRequests.length;

  /// 已验证且未被拉黑的联系人（用于发起群聊选人）。
  List<ContactItem> get verifiedContacts => _contacts
      .where(
        (c) =>
            c.verificationState == ContactVerificationState.verified &&
            !c.blocked,
      )
      .toList();

  /// 当前已启用驿站的健康摘要：只要至少有一座驿站健康就不弹全屏警报。
  int get enabledRelayCount => _relays.where((r) => r.enabled).length;
  int get healthyEnabledRelayCount => _relays
      .where((r) => r.enabled && r.healthStatus == RelayHealthStatus.healthy)
      .length;
  bool get allEnabledRelaysUnavailable =>
      enabledRelayCount > 0 && healthyEnabledRelayCount == 0;

  void _safeNotify() {
    if (!_disposed) {
      notifyListeners();
    }
  }

  /// 启动初始化：校验设备安全锁屏 -> 从 AndroidKeyStore 获取包裹密钥 -> 启动 Rust SQLCipher 核心。
  Future<void> bootstrap() async {
    if (_initializing || _initialized) {
      return;
    }
    _initializing = true;
    _bootError = null;
    _deviceNotSecureBlocked = false;
    _safeNotify();

    try {
      final status = await keystore.checkSecurityStatus();
      _keystoreStatus = status;
      if (!status.isDeviceSecure) {
        // 严禁在无安全锁屏时静默降级为弱保护
        _deviceNotSecureBlocked = true;
        _bootError = WeiYiCopy.deviceNotSecureBlockingMessage;
        _initializing = false;
        _safeNotify();
        return;
      }

      _storageDir = await security.getNoBackupStorageDir();

      final flagSecure = await security.getFlagSecure();
      _privacySettings = _privacySettings.copyWith(
        flagSecureEnabled: flagSecure,
      );

      final session = await keystore.openDatabaseSession();
      _keystoreStatus = session.securityStatus;
      await core.initialize(WeiYiInitConfig(nativeHandle: session.handle));

      await refreshAll();
      _initialized = true;
      if (enableEventPolling && _isInForeground) {
        _startForegroundTimers();
      }
    } on PlatformException catch (e) {
      await core.shutdown();
      if (e.code == 'DEVICE_NOT_SECURE') {
        _deviceNotSecureBlocked = true;
        _bootError = WeiYiCopy.deviceNotSecureBlockingMessage;
      } else {
        _bootError = e.message ?? '系统密钥库初始化失败（${e.code}）';
      }
    } on WeiYiCoreException catch (e) {
      await core.shutdown();
      _bootError = e.message;
    } catch (e) {
      await core.shutdown();
      _bootError = '核心启动失败：$e';
    } finally {
      _initializing = false;
      _safeNotify();
    }
  }

  void _startEventPolling() {
    _eventPollTimer?.cancel();
    _eventPollTimer = Timer.periodic(
      const Duration(seconds: 2),
      (_) => _pollOnce(),
    );
  }

  void _startForegroundTimers() {
    if (!enableEventPolling || !_isInForeground || _disposed) {
      return;
    }
    _startEventPolling();
    _startSyncTimer();
  }

  void _stopForegroundTimers() {
    _eventPollTimer?.cancel();
    _eventPollTimer = null;
    _syncTimer?.cancel();
    _syncTimer = null;
  }

  void _startSyncTimer() {
    _syncTimer?.cancel();
    _syncTimer = Timer.periodic(
      const Duration(seconds: 15),
      (_) => _scheduleSync(),
    );
  }

  void _scheduleSync() {
    // Lifecycle and timer callbacks cannot surface a Future error to a caller.
    // Keep the shared in-flight guard, but consume a failed background attempt.
    unawaited(triggerSync().catchError((Object _, StackTrace __) {}));
  }

  Future<void> _pollOnce() async {
    if (!_initialized || _disposed || !_isInForeground) {
      return;
    }
    try {
      final events = await core.pollEvents();
      if (events.isEmpty) {
        return;
      }
      var hasIncomingMessage = false;
      for (final ev in events) {
        if (ev.eventType == 'message_received') {
          hasIncomingMessage = true;
        }
      }
      await refreshAll();
      if (hasIncomingMessage) {
        await notifications.showNewMessageNotification(
          hideBody: _privacySettings.hideNotificationBody,
        );
      }
    } catch (_) {
      // 轮询偶发失败不阻塞主界面，下次周期自动恢复
    }
  }

  /// 刷新身份、会话、联系人、待处理邀请与驿站状态。
  Future<void> refreshAll() async {
    _identity = await core.getLocalIdentity();
    if (_identity != null) {
      _conversations = await core.listConversations();
      _contacts = await core.listContacts();
      _incomingRequests = await core.listIncomingRequests();
      _relays = await core.listRelays();
    }
    _safeNotify();
  }

  Future<void> createLocalIdentity(String nickname) async {
    final trimmed = nickname.trim();
    if (trimmed.isEmpty) {
      throw const WeiYiCoreException(
        code: 'invalid_nickname',
        message: '请输入昵称后再创建本机身份',
      );
    }
    _identity = await core.createLocalIdentity(nickname: trimmed);
    await refreshAll();
  }

  Future<void> setOnlineStatus(bool online) async {
    if (_isOnline == online) {
      return;
    }
    _isOnline = online;
    await core.setNetworkOnline(online);
    if (online) {
      // 重连只允许一个同步在飞；重复的网络回调共享同一个 Future。
      _scheduleSync();
    }
    await refreshAll();
  }

  /// 前台恢复时补收离线消息。同步在核心侧串行化，避免生命周期回调重入。
  void onAppResumed() {
    if (_initialized && _isOnline) {
      _scheduleSync();
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    _isInForeground = state == AppLifecycleState.resumed;
    if (state == AppLifecycleState.resumed) {
      _startForegroundTimers();
      onAppResumed();
    } else {
      // Android may keep the Dart isolate alive while the Activity is hidden.
      // Stop periodic work rather than waking the process and merely returning
      // from each callback; a resumed lifecycle starts fresh timers again.
      _stopForegroundTimers();
    }
  }

  ConversationSummary? findConversation(String conversationId) {
    for (final c in _conversations) {
      if (c.conversationId == conversationId) {
        return c;
      }
    }
    return null;
  }

  ContactItem? findContact(String contactId) {
    for (final c in _contacts) {
      if (c.contactId == contactId) {
        return c;
      }
    }
    return null;
  }

  Future<ConversationSummary> openDirectChat(String contactId) async {
    final conv = await core.openOrCreateDirectConversation(contactId);
    await refreshAll();
    return conv;
  }

  Future<void> markConversationRead(String conversationId) async {
    await core.markConversationRead(conversationId);
    _conversations = _conversations
        .map(
          (c) =>
              c.conversationId == conversationId ? c.copyWith(unreadCount: 0) : c,
        )
        .toList();
    _safeNotify();
  }

  /// 按会话 ID 独立保存草稿，确保单聊与群聊草稿严格隔离。
  Future<void> saveDraft({
    required String conversationId,
    required String draftText,
  }) async {
    _conversations = _conversations
        .map(
          (c) => c.conversationId == conversationId
              ? c.copyWith(draftText: draftText)
              : c,
        )
        .toList();
    _safeNotify();
    await core.saveDraft(conversationId: conversationId, draftText: draftText);
  }

  Future<SendMessageResult> sendTextMessage({
    required String conversationId,
    required String body,
    bool confirmMemberChange = false,
  }) async {
    final result = await core.sendTextMessage(
      conversationId: conversationId,
      body: body,
      confirmMemberChange: confirmMemberChange,
    );
    await refreshAll();
    // 发件成功进入本地队列后立即尝试寄存，但不让发送按钮等待网络。
    _scheduleSync();
    return result;
  }

  Future<void> cancelPendingMessage({
    required String conversationId,
    required String messageId,
  }) async {
    await core.cancelPendingMessage(
      conversationId: conversationId,
      messageId: messageId,
    );
    await refreshAll();
    // Accept/decline only appends the signed response to Outbox. Try delivery
    // now while foreground instead of waiting for the 15-second tick.
    _scheduleSync();
  }

  Future<void> retryMessage({
    required String conversationId,
    required String messageId,
  }) async {
    await core.retryMessage(
      conversationId: conversationId,
      messageId: messageId,
    );
    await refreshAll();
  }

  Future<ChatMessage> resendExpiredAsNewMessage({
    required String conversationId,
    required String originalMessageId,
  }) async {
    final msg = await core.resendExpiredAsNewMessage(
      conversationId: conversationId,
      originalMessageId: originalMessageId,
    );
    await refreshAll();
    return msg;
  }

  Future<void> deleteLocalMessage({
    required String conversationId,
    required String messageId,
  }) async {
    await core.deleteLocalMessage(
      conversationId: conversationId,
      messageId: messageId,
    );
    await refreshAll();
  }

  Future<List<LocalSearchHit>> searchLocalMessages(String query) {
    return core.searchLocalMessages(query);
  }

  Future<GeneratedInvitePayload> createSingleUseInvite() {
    return core.createSingleUseInvite();
  }

  Future<ParsedInviteCard> parseInviteToken(String rawToken) async {
    final card = await core.parseInviteToken(rawToken);
    if (card.localFingerprint == null && _identity != null) {
      return ParsedInviteCard(
        status: card.status,
        rawToken: card.rawToken,
        inviteId: card.inviteId,
        peerNickname: card.peerNickname,
        peerFingerprint: card.peerFingerprint,
        localFingerprint: _identity!.safetyFingerprint,
        relaySummary: card.relaySummary,
        expiresAtMs: card.expiresAtMs,
        errorMessage: card.errorMessage,
      );
    }
    return card;
  }

  Future<ContactItem> confirmAddContact(String rawToken) async {
    final contact = await core.confirmAddContact(
      rawToken: rawToken,
      isOnline: _isOnline,
    );
    await refreshAll();
    return contact;
  }

  Future<void> respondIncomingRequest({
    required String requestId,
    required IncomingRequestKind kind,
    required bool accept,
  }) async {
    await core.respondIncomingRequest(
      requestId: requestId,
      kind: kind,
      accept: accept,
    );
    await refreshAll();
    // Accept/decline only appends the signed response to Outbox. Try delivery
    // now while foreground instead of waiting for the 15-second tick.
    _scheduleSync();
  }

  Future<void> confirmContactFingerprint(String contactId) async {
    await core.confirmContactFingerprint(contactId);
    await refreshAll();
  }

  Future<void> setContactBlocked({
    required String contactId,
    required bool blocked,
  }) async {
    await core.setContactBlocked(contactId: contactId, blocked: blocked);
    await refreshAll();
  }

  Future<void> deleteContact(String contactId) async {
    await core.deleteContact(contactId);
    await refreshAll();
  }

  Future<ConversationSummary> createGroup({
    required String name,
    required List<String> memberContactIds,
  }) async {
    final conv = await core.createGroup(
      name: name,
      memberContactIds: memberContactIds,
    );
    await refreshAll();
    return conv;
  }

  Future<GroupDetailInfo> getGroupDetail(String groupId) {
    return core.getGroupDetail(groupId);
  }

  Future<void> inviteGroupMembers({
    required String groupId,
    required List<String> contactIds,
  }) async {
    await core.inviteGroupMembers(groupId: groupId, contactIds: contactIds);
    await refreshAll();
  }

  Future<void> cancelGroupPendingInvite({
    required String groupId,
    required String inviteId,
  }) async {
    await core.cancelGroupPendingInvite(groupId: groupId, inviteId: inviteId);
    await refreshAll();
  }

  Future<void> removeGroupMember({
    required String groupId,
    required String targetAccountId,
  }) async {
    await core.removeGroupMember(
      groupId: groupId,
      targetAccountId: targetAccountId,
    );
    await refreshAll();
  }

  Future<void> leaveGroup(String groupId) async {
    await core.leaveGroup(groupId);
    await refreshAll();
  }

  Future<void> addRelay({
    required String baseUrl,
    required String displayName,
  }) async {
    await core.addRelay(baseUrl: baseUrl, displayName: displayName);
    await refreshAll();
  }

  Future<RelayNodeInfo> importRelayProvisioningBundle({
    required String bundleJson,
  }) async {
    final relay = await core.importRelayProvisioningBundle(
      bundleJson: bundleJson,
    );
    await refreshAll();
    return relay;
  }

  Future<void> removeRelay(String relayId) async {
    await core.removeRelay(relayId);
    await refreshAll();
  }

  Future<void> removeAllDefaultRelays() async {
    await core.removeAllDefaultRelays();
    await refreshAll();
  }

  Future<void> setRelayEnabled({
    required String relayId,
    required bool enabled,
  }) async {
    await core.setRelayEnabled(relayId: relayId, enabled: enabled);
    await refreshAll();
  }

  Future<RelayNodeInfo> checkRelayHealth(String relayId) async {
    final updated = await core.checkRelayHealth(relayId);
    await refreshAll();
    return updated;
  }

  Future<void> triggerSync() {
    final active = _syncInFlight;
    if (active != null) {
      return active;
    }
    final future = _runSync();
    _syncInFlight = future;
    unawaited(future.then(
      (_) {
        if (identical(_syncInFlight, future)) {
          _syncInFlight = null;
        }
      },
      onError: (Object _, StackTrace __) {
        if (identical(_syncInFlight, future)) {
          _syncInFlight = null;
        }
      },
    ));
    return future;
  }

  Future<void> _runSync() async {
    if (!_initialized || _disposed || !_isOnline || !_isInForeground) {
      return;
    }
    await core.triggerSync();
    await refreshAll();
  }

  Future<void> setFlagSecure(bool enabled) async {
    final applied = await security.setFlagSecure(enabled);
    _privacySettings = _privacySettings.copyWith(flagSecureEnabled: applied);
    _safeNotify();
    if (_initialized) {
      await core.updatePrivacySettings(_privacySettings);
    }
  }

  void setHideNotificationBody(bool hide) {
    _privacySettings = _privacySettings.copyWith(hideNotificationBody: hide);
    _safeNotify();
    if (_initialized) {
      unawaited(core.updatePrivacySettings(_privacySettings));
    }
  }

  void setRequireAuthForSensitiveViews(bool requireAuth) {
    _privacySettings = _privacySettings.copyWith(
      requireAuthForSensitiveViews: requireAuth,
    );
    _safeNotify();
    if (_initialized) {
      unawaited(core.updatePrivacySettings(_privacySettings));
    }
  }

  Future<bool> authenticateSensitiveAction(String reason) {
    return keystore.authenticateUser(reason: reason);
  }

  void setThemeMode(ThemeMode mode) {
    themeMode = mode;
    _safeNotify();
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _disposed = true;
    _stopForegroundTimers();
    unawaited(core.shutdown());
    super.dispose();
  }
}
