import 'dart:async';
import 'dart:convert';
import 'dart:ffi';
import 'dart:io';
import 'dart:isolate';

import 'package:ffi/ffi.dart';

import '../models/status_copy.dart';
import '../models/weiyi_models.dart';
import 'weiyi_core_client.dart';

// 严格逐符号对齐 crates/weiyi-ffi/include/weiyi_ffi.h（全部 6 个 C-ABI 导出符号）：
// 1. const char* weiyi_ffi_version(void);
// 2. WeiYiClientHandle* weiyi_core_init(const char* config_json, char** error_out);
// 3. char* weiyi_core_dispatch_json(WeiYiClientHandle* handle, const char* command_json);
// 4. char* weiyi_core_poll_events_json(WeiYiClientHandle* handle, uint32_t max_events);
// 5. void weiyi_core_free_string(char* ptr);
// 6. void weiyi_core_shutdown(WeiYiClientHandle* handle);

typedef _WeiyiFfiVersionNative = Pointer<Utf8> Function();
typedef _WeiyiFfiVersionDart = Pointer<Utf8> Function();



typedef _WeiyiCoreDispatchJsonNative = Pointer<Utf8> Function(
  Pointer<Void> handle,
  Pointer<Utf8> commandJson,
);
typedef _WeiyiCoreDispatchJsonDart = Pointer<Utf8> Function(
  Pointer<Void> handle,
  Pointer<Utf8> commandJson,
);

typedef _WeiyiCorePollEventsJsonNative = Pointer<Utf8> Function(
  Pointer<Void> handle,
  Uint32 maxEvents,
);
typedef _WeiyiCorePollEventsJsonDart = Pointer<Utf8> Function(
  Pointer<Void> handle,
  int maxEvents,
);

typedef _WeiyiCoreFreeStringNative = Void Function(Pointer<Utf8> ptr);
typedef _WeiyiCoreFreeStringDart = void Function(Pointer<Utf8> ptr);

typedef _WeiyiCoreShutdownNative = Void Function(Pointer<Void> handle);
typedef _WeiyiCoreShutdownDart = void Function(Pointer<Void> handle);

/// OpenChat 生产环境真实 FFI 桥接（直连 `libweiyi_ffi.so`，绝不在生产代码里伪造消息收发）。
///
/// 请求信封严格遵循 `weiyi_ffi.h` 约定：`{"cmd": "<command_name>", "args": { ... }}`。
class WeiYiFfiBridge implements WeiYiCoreClient {
  WeiYiFfiBridge({String? libraryPath})
      : _libraryPath = libraryPath ?? _defaultLibraryName();

  final String _libraryPath;
  DynamicLibrary? _lib;
  Pointer<Void> _handle = nullptr;
  SendPort? _worker;
  Completer<void>? _ended;
  int _nextRequest = 0;
  final Map<int, Completer<dynamic>> _pending = {};

  late _WeiyiFfiVersionDart _versionFn;

  late _WeiyiCoreDispatchJsonDart _dispatchFn;
  late _WeiyiCorePollEventsJsonDart _pollEventsFn;
  late _WeiyiCoreFreeStringDart _freeStringFn;
  late _WeiyiCoreShutdownDart _shutdownFn;

  static String _defaultLibraryName() {
    if (Platform.isAndroid || Platform.isLinux) {
      return 'libweiyi_ffi.so';
    }
    if (Platform.isMacOS) {
      return 'libweiyi_ffi.dylib';
    }
    if (Platform.isWindows) {
      return 'weiyi_ffi.dll';
    }
    return 'libweiyi_ffi.so';
  }

  void _ensureLoaded() {
    if (_lib != null) {
      return;
    }
    final lib = DynamicLibrary.open(_libraryPath);
    _versionFn = lib
        .lookup<NativeFunction<_WeiyiFfiVersionNative>>('weiyi_ffi_version')
        .asFunction<_WeiyiFfiVersionDart>();

    _dispatchFn = lib
        .lookup<NativeFunction<_WeiyiCoreDispatchJsonNative>>(
          'weiyi_core_dispatch_json',
        )
        .asFunction<_WeiyiCoreDispatchJsonDart>();
    _pollEventsFn = lib
        .lookup<NativeFunction<_WeiyiCorePollEventsJsonNative>>(
          'weiyi_core_poll_events_json',
        )
        .asFunction<_WeiyiCorePollEventsJsonDart>();
    _freeStringFn = lib
        .lookup<NativeFunction<_WeiyiCoreFreeStringNative>>(
          'weiyi_core_free_string',
        )
        .asFunction<_WeiyiCoreFreeStringDart>();
    _shutdownFn = lib
        .lookup<NativeFunction<_WeiyiCoreShutdownNative>>('weiyi_core_shutdown')
        .asFunction<_WeiyiCoreShutdownDart>();
    _lib = lib;
  }

  Pointer<Void> _requireHandle() {
    if (_handle == nullptr) {
      throw const WeiYiCoreException(
        code: 'core_not_initialized',
        message: 'OpenChat 核心尚未初始化，无法执行操作。',
      );
    }
    return _handle;
  }

  @override
  Future<String> getFfiVersion() async {
    _ensureLoaded();
    // weiyi_ffi_version 返回静态只读内存，按头文件约定严禁调用 weiyi_core_free_string 释放
    final ptr = _versionFn();
    if (ptr == nullptr) {
      return 'unknown';
    }
    return ptr.toDartString();
  }

  @override
  Future<void> initialize(WeiYiInitConfig config) async {
    _ensureLoaded();
    if (_ended != null || config.nativeHandle == 0) {
      throw StateError('Invalid native database session');
    }
    final replies = ReceivePort();
    final ended = _ended = Completer<void>();
    final ready = Completer<void>();
    replies.listen((dynamic msg) {
      if (msg is SendPort) {
        _worker = msg;
        ready.complete();
      } else if (msg is List && msg.length == 3 && msg[0] is int) {
        final waiter = _pending.remove(msg[0]);
        if (msg[1] == true) {
          waiter?.complete(msg[2]);
        } else {
          waiter?.completeError(msg[2] as Object);
        }
      } else {
        final error = StateError('Native worker stopped');
        if (!ready.isCompleted) ready.completeError(error);
        for (final waiter in _pending.values) { waiter.completeError(error); }
        _pending.clear();
        _worker = null;
        _ended = null;
        if (!ended.isCompleted) ended.complete();
        replies.close();
      }
    });
    try {
      await Isolate.spawn(_serve, [replies.sendPort, _libraryPath, config.nativeHandle],
          onError: replies.sendPort, onExit: replies.sendPort);
      await ready.future;
    } catch (_) {
      replies.close();
      _ended = null;
      _shutdownFn(Pointer<Void>.fromAddress(config.nativeHandle));
      rethrow;
    }
  }

  static void _serve(List<Object> init) {
    final out = init[0] as SendPort;
    final native = WeiYiFfiBridge(libraryPath: init[1] as String);
    native._ensureLoaded();
    native._handle = Pointer<Void>.fromAddress(init[2] as int);
    final inbox = ReceivePort();
    out.send(inbox.sendPort);
    inbox.listen((dynamic frame) {
      final id = frame[0] as int;
      final op = frame[1] as String;
      try {
        if (op == '#close') {
          native._shutdownFn(native._handle);
          native._handle = nullptr;
          out.send([id, true, null]);
          inbox.close();
        } else if (op == '#poll') {
          out.send([id, true, native._pollEventsNative()]);
        } else {
          out.send([id, true, native._dispatchNative(op, frame[2] as Map<String,dynamic>)]);
        }
      } catch (e) {
        out.send([id, false, e is WeiYiCoreException ? e : StateError('Native command failed: $op')]);
      }
    });
  }

  Future<dynamic> _submit(String op, [Map<String,dynamic> args = const {}]) {
    final worker = _worker;
    if (worker == null) throw StateError('Native database session is closed');
    final id = ++_nextRequest;
    final waiter = Completer<dynamic>();
    _pending[id] = waiter;
    worker.send([id, op, args]);
    return waiter.future;
  }

  @override
  Future<void> shutdown() async {
    final ended = _ended;
    if (_worker != null) {
      final closing = _submit('#close');
      _worker = null;
      await closing;
    }
    await ended?.future;
  }

  Future<Map<String,dynamic>> _dispatch(String command, [Map<String,dynamic> args = const {}]) async =>
      (await _submit(command,args)) as Map<String,dynamic>;

  Map<String, dynamic> _dispatchNative(
    String command, [
    Map<String, dynamic> args = const <String, dynamic>{},
  ]) {
    final handle = _requireHandle();
    final payload = jsonEncode(<String, dynamic>{
      'cmd': command,
      'args': args,
    });
    final cmdPtr = payload.toNativeUtf8();
    Pointer<Utf8> respPtr = nullptr;
    try {
      respPtr = _dispatchFn(handle, cmdPtr);
      if (respPtr == nullptr) {
        throw WeiYiCoreException(
          code: 'ffi_null_response',
          message: '核心命令 $command 返回空指针',
        );
      }
      final rawJson = respPtr.toDartString();
      final decoded = jsonDecode(rawJson);
      if (decoded is! Map<String, dynamic>) {
        throw WeiYiCoreException(
          code: 'ffi_invalid_response',
          message: '核心命令 $command 返回了非对象 JSON',
        );
      }
      final ok = (decoded['ok'] as bool?) ?? false;
      if (!ok) {
        final errObj = decoded['error'] as Map<String, dynamic>?;
        final code = (errObj?['code'] ?? decoded['error_code'] ?? 'core_error')
            .toString();
        final message = (errObj?['message'] ?? decoded['message'] ?? '核心操作失败')
            .toString();
        final retryAfter = (errObj?['retry_after_secs'] as num?)?.toInt();
        throw WeiYiCoreException(
          code: code,
          message: message,
          retryAfterSecs: retryAfter,
        );
      }
      final data = decoded['data'];
      if (data is Map<String, dynamic>) {
        return data;
      }
      return <String, dynamic>{'value': data};
    } finally {
      calloc.free(cmdPtr);
      if (respPtr != nullptr) {
        _freeStringFn(respPtr);
      }
    }
  }

  @override
  Future<List<WeiYiCoreEvent>> pollEvents() async =>
      (await _submit('#poll')) as List<WeiYiCoreEvent>;

  List<WeiYiCoreEvent> _pollEventsNative() {
    final handle = _requireHandle();
    final ptr = _pollEventsFn(handle, 64);
    if (ptr == nullptr) {
      return const <WeiYiCoreEvent>[];
    }
    try {
      final raw = ptr.toDartString();
      if (raw.isEmpty) {
        return const <WeiYiCoreEvent>[];
      }
      final decoded = jsonDecode(raw);
      final List<dynamic> list;
      if (decoded is Map<String, dynamic> && decoded['events'] is List) {
        list = decoded['events'] as List<dynamic>;
      } else if (decoded is List<dynamic>) {
        list = decoded;
      } else {
        list = const <dynamic>[];
      }
      return list
          .whereType<Map<String, dynamic>>()
          .map(WeiYiCoreEvent.fromJson)
          .toList();
    } finally {
      _freeStringFn(ptr);
    }
  }

  @override
  Future<LocalIdentity?> getLocalIdentity() async {
    final data = await _dispatch('get_identity');
    final idMap = data['identity'] ?? (data['account_id'] != null ? data : null);
    if (idMap is Map<String, dynamic>) {
      return LocalIdentity.fromJson(idMap);
    }
    return null;
  }

  @override
  Future<LocalIdentity> createLocalIdentity({required String nickname}) async {
    final data = await _dispatch('create_identity', <String, dynamic>{
      'display_name': nickname.trim(),
      'nickname': nickname.trim(),
    });
    final idMap = (data['identity'] as Map<String, dynamic>?) ?? data;
    return LocalIdentity.fromJson(idMap);
  }

  @override
  Future<GeneratedInvitePayload> createSingleUseInvite() async {
    final data = await _dispatch('create_contact_invite');
    final inviteMap = (data['invite'] as Map<String, dynamic>?) ?? data;
    return GeneratedInvitePayload.fromJson(inviteMap);
  }

  @override
  Future<ParsedInviteCard> parseInviteToken(String rawToken) async {
    if (WeiYiCopy.isDisallowedExternalUrl(rawToken)) {
      return ParsedInviteCard(
        status: InviteParseStatus.externalUrlBlocked,
        rawToken: rawToken,
        errorMessage: WeiYiCopy.inviteExternalUrlRejected,
      );
    }
    final data = await _dispatch('preview_contact_invite', <String, dynamic>{
      'invite_code': rawToken.trim(),
    });
    return ParsedInviteCard.fromJson(data, rawToken: rawToken.trim());
  }

  @override
  Future<ContactItem> confirmAddContact({
    required String rawToken,
    required bool isOnline,
  }) async {
    final data = await _dispatch('send_contact_request', <String, dynamic>{
      'invite_code': rawToken.trim(),
      'is_online': isOnline,
    });
    final map = (data['contact'] as Map<String, dynamic>?) ?? data;
    return ContactItem.fromJson(map);
  }

  @override
  Future<List<ContactItem>> listContacts() async {
    final data = await _dispatch('list_contacts');
    final items = (data['contacts'] as List<dynamic>?) ??
        (data['value'] as List<dynamic>?) ??
        const <dynamic>[];
    return items
        .whereType<Map<String, dynamic>>()
        .map(ContactItem.fromJson)
        .toList();
  }

  @override
  Future<List<IncomingRequest>> listIncomingRequests() async {
    final data = await _dispatch('list_pending_invites');
    final items = (data['invites'] as List<dynamic>?) ??
        (data['requests'] as List<dynamic>?) ??
        (data['value'] as List<dynamic>?) ??
        const <dynamic>[];
    // 仅展示待本机“接受/拒绝”的入站加友或群邀请，过滤本机发出的出站待确认条目
    return items
        .whereType<Map<String, dynamic>>()
        .where((m) {
          final rawKind = m['raw_kind'] as String?;
          return rawKind == null ||
              rawKind == 'contact_incoming' ||
              rawKind == 'group_incoming';
        })
        .map(IncomingRequest.fromJson)
        .toList();
  }

  @override
  Future<void> respondIncomingRequest({
    required String requestId,
    required IncomingRequestKind kind,
    required bool accept,
  }) async {
    final cmd = switch ((kind, accept)) {
      (IncomingRequestKind.contactConfirmation, true) =>
        'accept_contact_request',
      (IncomingRequestKind.contactConfirmation, false) =>
        'reject_contact_request',
      (IncomingRequestKind.groupInvite, true) => 'accept_group_invite',
      (IncomingRequestKind.groupInvite, false) => 'reject_group_invite',
    };
    await _dispatch(cmd, <String, dynamic>{
      'request_id': requestId,
      'invite_id': requestId,
    });
  }

  @override
  Future<void> confirmContactFingerprint(String contactId) async {
    await _dispatch('verify_contact_fingerprint', <String, dynamic>{
      'contact_id': contactId,
    });
  }

  @override
  Future<void> setContactBlocked({
    required String contactId,
    required bool blocked,
  }) async {
    await _dispatch(
      blocked ? 'block_contact' : 'unblock_contact',
      <String, dynamic>{'contact_id': contactId},
    );
  }

  @override
  Future<void> deleteContact(String contactId) async {
    await _dispatch('delete_contact', <String, dynamic>{'contact_id': contactId});
  }

  @override
  Future<List<ConversationSummary>> listConversations() async {
    final data = await _dispatch('list_conversations');
    final items = (data['conversations'] as List<dynamic>?) ??
        (data['value'] as List<dynamic>?) ??
        const <dynamic>[];
    return items
        .whereType<Map<String, dynamic>>()
        .map(ConversationSummary.fromJson)
        .toList();
  }

  @override
  Future<ConversationSummary> openOrCreateDirectConversation(
    String contactId,
  ) async {
    final list = await listConversations();
    for (final c in list) {
      if (!c.isGroup && c.peerContactId == contactId) {
        return c;
      }
    }
    final contacts = await listContacts();
    final peer = contacts.firstWhere((c) => c.contactId == contactId);
    if (peer.conversationId != null && peer.conversationId!.isNotEmpty) {
      return ConversationSummary(
        conversationId: peer.conversationId!,
        type: ConversationType.direct,
        title: peer.nickname,
        unreadCount: 0,
        updatedAtMs: DateTime.now().millisecondsSinceEpoch,
        peerContactId: peer.contactId,
        peerBlocked: peer.blocked,
      );
    }
    throw const WeiYiCoreException(
      code: 'direct_conversation_not_ready',
      message: '单聊加密会话尚未建立，请先完成双方验证。',
    );
  }

  @override
  Future<MessagePageResult> listMessages({
    required String conversationId,
    String? beforeCursor,
    int limit = 40,
  }) async {
    final data = await _dispatch('get_messages', <String, dynamic>{
      'conversation_id': conversationId,
      if (beforeCursor != null) 'before_cursor': beforeCursor,
      'limit': limit,
    });
    return MessagePageResult.fromJson(data);
  }

  @override
  Future<void> markConversationRead(String conversationId) async {
    await _dispatch('mark_conversation_read', <String, dynamic>{
      'conversation_id': conversationId,
    });
  }

  @override
  Future<void> saveDraft({
    required String conversationId,
    required String draftText,
  }) async {
    await _dispatch('save_draft', <String, dynamic>{
      'conversation_id': conversationId,
      'draft_text': draftText,
    });
  }

  @override
  Future<SendMessageResult> sendTextMessage({
    required String conversationId,
    required String body,
    bool confirmMemberChange = false,
  }) async {
    final data = await _dispatch('send_text_message', <String, dynamic>{
      'conversation_id': conversationId,
      'body': body,
      'confirm_member_change': confirmMemberChange,
    });
    final requiresConfirm =
        (data['requires_member_change_confirmation'] as bool?) ?? false;
    final msgMap = (data['message'] as Map<String, dynamic>?) ?? data;
    return SendMessageResult(
      message: ChatMessage.fromJson(msgMap),
      requiresMemberChangeConfirmation: requiresConfirm,
    );
  }

  @override
  Future<void> cancelPendingMessage({
    required String conversationId,
    required String messageId,
  }) async {
    await _dispatch('cancel_pending_message', <String, dynamic>{
      'conversation_id': conversationId,
      'message_id': messageId,
    });
  }

  @override
  Future<void> retryMessage({
    required String conversationId,
    required String messageId,
  }) async {
    await _dispatch('sync_now', <String, dynamic>{
      'conversation_id': conversationId,
      'message_id': messageId,
    });
  }

  @override
  Future<ChatMessage> resendExpiredAsNewMessage({
    required String conversationId,
    required String originalMessageId,
  }) async {
    final data = await _dispatch('resend_expired_message', <String, dynamic>{
      'conversation_id': conversationId,
      'message_id': originalMessageId,
    });
    final msgMap = (data['message'] as Map<String, dynamic>?) ?? data;
    return ChatMessage.fromJson(msgMap);
  }

  @override
  Future<void> deleteLocalMessage({
    required String conversationId,
    required String messageId,
  }) async {
    await _dispatch('delete_local_message', <String, dynamic>{
      'conversation_id': conversationId,
      'message_id': messageId,
    });
  }

  @override
  Future<List<LocalSearchHit>> searchLocalMessages(String query) async {
    final data = await _dispatch('search_local_messages', <String, dynamic>{
      'query': query,
    });
    final items = (data['hits'] as List<dynamic>?) ??
        (data['value'] as List<dynamic>?) ??
        const <dynamic>[];
    return items
        .whereType<Map<String, dynamic>>()
        .map(LocalSearchHit.fromJson)
        .toList();
  }

  @override
  Future<ConversationSummary> createGroup({
    required String name,
    required List<String> memberContactIds,
  }) async {
    final data = await _dispatch('create_group', <String, dynamic>{
      'name': name.trim(),
      'member_contact_ids': memberContactIds,
    });
    final map = (data['conversation'] as Map<String, dynamic>?) ?? data;
    return ConversationSummary.fromJson(map);
  }

  @override
  Future<GroupDetailInfo> getGroupDetail(String groupId) async {
    final data = await _dispatch('get_group_detail', <String, dynamic>{
      'group_id': groupId,
    });
    final map = (data['group'] as Map<String, dynamic>?) ?? data;
    return GroupDetailInfo.fromJson(map);
  }

  @override
  Future<void> inviteGroupMembers({
    required String groupId,
    required List<String> contactIds,
  }) async {
    await _dispatch('invite_to_group', <String, dynamic>{
      'group_id': groupId,
      'contact_ids': contactIds,
    });
  }

  @override
  Future<void> cancelGroupPendingInvite({
    required String groupId,
    required String inviteId,
  }) async {
    await _dispatch('cancel_group_invite', <String, dynamic>{
      'group_id': groupId,
      'invite_id': inviteId,
    });
  }

  @override
  Future<void> removeGroupMember({
    required String groupId,
    required String targetAccountId,
  }) async {
    await _dispatch('remove_group_member', <String, dynamic>{
      'group_id': groupId,
      'target_account_id': targetAccountId,
    });
  }

  @override
  Future<void> leaveGroup(String groupId) async {
    await _dispatch('request_leave_group', <String, dynamic>{'group_id': groupId});
  }

  @override
  Future<List<RelayNodeInfo>> listRelays() async {
    final data = await _dispatch('list_relays');
    final items = (data['relays'] as List<dynamic>?) ??
        (data['value'] as List<dynamic>?) ??
        const <dynamic>[];
    return items
        .whereType<Map<String, dynamic>>()
        .map(RelayNodeInfo.fromJson)
        .toList();
  }

  @override
  Future<RelayNodeInfo> addRelay({
    required String baseUrl,
    required String displayName,
  }) async {
    final data = await _dispatch('upsert_relay', <String, dynamic>{
      'base_url': baseUrl.trim(),
      'display_name': displayName.trim(),
      'enabled': true,
      'is_default_recommended': false,
    });
    await _dispatch('publish_relay_route_update');
    final map = (data['relay'] as Map<String, dynamic>?) ?? data;
    return RelayNodeInfo.fromJson(map);
  }

  @override
  Future<RelayNodeInfo> importRelayProvisioningBundle({
    required String bundleJson,
  }) async {
    final parsed = jsonDecode(bundleJson);
    if (parsed is! Map<String, dynamic>) {
      throw const WeiYiCoreException(
        code: 'invalid_provisioning_bundle',
        message: '驿站授权必须是 JSON 对象',
      );
    }
    final data = await _dispatch('upsert_relay', <String, dynamic>{
      'bundle': parsed,
    });
    await _dispatch('publish_relay_route_update');
    final map = (data['relay'] as Map<String, dynamic>?) ?? data;
    return RelayNodeInfo.fromJson(map);
  }

  @override
  Future<void> removeRelay(String relayId) async {
    await _dispatch('remove_relay', <String, dynamic>{'relay_id': relayId});
    await _dispatch('publish_relay_route_update');
  }

  @override
  Future<void> removeAllDefaultRelays() async {
    final relays = await listRelays();
    for (final relay in relays) {
      if (relay.isDefaultRecommended) {
        await _dispatch('remove_relay', <String, dynamic>{'relay_id': relay.relayId});
      }
    }
    await _dispatch('publish_relay_route_update');
  }

  @override
  Future<void> setRelayEnabled({
    required String relayId,
    required bool enabled,
  }) async {
    await _dispatch('set_relay_enabled', <String, dynamic>{
      'relay_id': relayId,
      'enabled': enabled,
    });
    await _dispatch('publish_relay_route_update');
  }

  @override
  Future<RelayNodeInfo> checkRelayHealth(String relayId) async {
    final data = await _dispatch('check_relay_health', <String, dynamic>{
      'relay_id': relayId,
    });
    final map = (data['relay'] as Map<String, dynamic>?) ?? data;
    return RelayNodeInfo.fromJson(map);
  }

  @override
  Future<void> triggerSync() async {
    await _dispatch('sync_now');
  }

  @override
  Future<void> setNetworkOnline(bool online) async {
    await _dispatch('set_offline_mode', <String, dynamic>{'offline': !online});
  }

  @override
  Future<void> updatePrivacySettings(PrivacySettings settings) async {
    await _dispatch('update_privacy_settings', <String, dynamic>{
      'flag_secure_enabled': settings.flagSecureEnabled,
      'hide_notification_body': settings.hideNotificationBody,
      'require_auth_for_sensitive_views': settings.requireAuthForSensitiveViews,
    });
  }
}
