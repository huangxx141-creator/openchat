import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:weiyi_android/ffi/testing/in_memory_test_core.dart';
import 'package:weiyi_android/ffi/weiyi_core_client.dart';
import 'package:weiyi_android/models/weiyi_models.dart';
import 'package:weiyi_android/screens/chat_screen.dart';
import 'package:weiyi_android/screens/me_tab.dart';
import 'package:weiyi_android/state/app_controller.dart';
import 'package:weiyi_android/theme/weiyi_theme.dart';

import 'test_fakes.dart';

const _identity = LocalIdentity(
  accountId: 'acct_self',
  deviceId: 'dev_self',
  nickname: '我方本机',
  safetyFingerprint: 'A1B2 C3D4 E5F6 0718',
  createdAtMs: 1733472000000,
);

AppController _controller(InMemoryTestCore core) {
  return AppController(
    core: core,
    keystore: FakeKeystoreChannel(),
    security: FakeSecurityChannel(),
    notifications: FakeNotificationChannel(),
    enableEventPolling: false,
  );
}

void main() {
  test('前台同步请求共享同一个 Future，避免轮询重入', () async {
    final core = InMemoryTestCore(identity: _identity);
    final syncGate = Completer<void>();
    core.onSyncForTest = () => syncGate.future;
    final controller = _controller(core);
    await controller.bootstrap();

    final first = controller.triggerSync();
    final second = controller.triggerSync();
    expect(identical(first, second), isTrue);
    expect(core.syncCallCount, 1);

    syncGate.complete();
    await first;
    controller.dispose();
  });

  test('后台挂起时不发起同步，恢复前台后自动补同步', () async {
    final core = InMemoryTestCore(identity: _identity);
    final controller = _controller(core);
    await controller.bootstrap();

    controller.didChangeAppLifecycleState(AppLifecycleState.paused);
    await controller.triggerSync();
    expect(core.syncCallCount, 0);

    controller.didChangeAppLifecycleState(AppLifecycleState.resumed);
    await Future<void>.delayed(Duration.zero);
    expect(core.syncCallCount, 1);
    controller.dispose();
  });

  test('处理加友或群邀请后立即安排一次前台同步', () async {
    final core = InMemoryTestCore(
      identity: _identity,
      initialRequests: const <IncomingRequest>[
        IncomingRequest(
          requestId: 'req_group_1',
          kind: IncomingRequestKind.groupInvite,
          fromNickname: '林青',
          fromFingerprint: 'FP_PEER',
          createdAtMs: 1733472100000,
          groupId: 'grp_1',
          groupName: '周末小队',
        ),
      ],
    );
    final controller = _controller(core);
    await controller.bootstrap();

    await controller.respondIncomingRequest(
      requestId: 'req_group_1',
      kind: IncomingRequestKind.groupInvite,
      accept: true,
    );
    await Future<void>.delayed(Duration.zero);

    expect(core.syncCallCount, 1);
    controller.dispose();
  });

  testWidgets('前台收到新消息时当前会话直接更新，不需要退出页面', (tester) async {
    const conversation = ConversationSummary(
      conversationId: 'dm_1',
      type: ConversationType.direct,
      title: '林青',
      unreadCount: 1,
      updatedAtMs: 1733472100000,
      peerContactId: 'c_1',
    );
    final core = InMemoryTestCore(
      identity: _identity,
      initialConversations: const <ConversationSummary>[conversation],
    );
    final controller = _controller(core);
    await controller.bootstrap();

    await tester.pumpWidget(
      MaterialApp(
        theme: WeiYiTheme.light(),
        home: ChatScreen(controller: controller, conversationId: 'dm_1'),
      ),
    );
    await tester.pumpAndSettle();

    core.addMessageForTest(
      'dm_1',
      const ChatMessage(
        messageId: 'msg_incoming_1',
        conversationId: 'dm_1',
        kind: MessageKind.text,
        senderId: 'acct_peer',
        senderName: '林青',
        isOutgoing: false,
        body: '前台收到的消息',
        createdAtMs: 1733472200000,
        deliveryStatus: MessageDeliveryStatus.deviceDelivered,
      ),
    );
    await controller.refreshAll();
    await tester.pumpAndSettle();

    expect(find.text('前台收到的消息'), findsOneWidget);
    expect(find.byType(ChatScreen), findsOneWidget);
    controller.dispose();
  });

  testWidgets('收件轮询在已打开会话中读回新消息，不需要退出页面', (tester) async {
    const conversation = ConversationSummary(
      conversationId: 'dm_poll',
      type: ConversationType.direct,
      title: '林青',
      unreadCount: 0,
      updatedAtMs: 1733472100000,
      peerContactId: 'c_1',
    );
    final core = InMemoryTestCore(
      identity: _identity,
      initialConversations: const <ConversationSummary>[conversation],
    );
    final controller = AppController(
      core: core,
      keystore: FakeKeystoreChannel(),
      security: FakeSecurityChannel(),
      notifications: FakeNotificationChannel(),
      enableEventPolling: true,
    );
    await controller.bootstrap();

    await tester.pumpWidget(
      MaterialApp(
        theme: WeiYiTheme.light(),
        home: ChatScreen(controller: controller, conversationId: 'dm_poll'),
      ),
    );
    await tester.pumpAndSettle();

    core.addMessageForTest(
      'dm_poll',
      const ChatMessage(
        messageId: 'msg_polled_1',
        conversationId: 'dm_poll',
        kind: MessageKind.text,
        senderId: 'acct_peer',
        senderName: '林青',
        isOutgoing: false,
        body: '轮询收到的消息',
        createdAtMs: 1733472200000,
        deliveryStatus: MessageDeliveryStatus.deviceDelivered,
      ),
    );
    core.emitEventForTest(
      const WeiYiCoreEvent(
        eventType: 'message_received',
        payload: <String, dynamic>{},
      ),
    );

    // Event polling runs every two seconds in production; this advances the
    // fake clock without leaving the conversation screen.
    await tester.pump(const Duration(seconds: 2));
    // Stop the periodic timer before settling the widget tree; otherwise the
    // fake clock can keep advancing into the next polling tick indefinitely.
    controller.didChangeAppLifecycleState(AppLifecycleState.paused);
    await tester.pumpAndSettle();

    expect(find.text('轮询收到的消息'), findsOneWidget);
    expect(find.byType(ChatScreen), findsOneWidget);
    controller.dispose();
  });

  testWidgets('我页可以复制本机设备 ID', (tester) async {
    final core = InMemoryTestCore(identity: _identity);
    final controller = _controller(core);
    String? copiedText;
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(SystemChannels.platform, (call) async {
      if (call.method == 'Clipboard.setData') {
        copiedText = (call.arguments as Map<Object?, Object?>)['text'] as String;
      }
      return null;
    });
    addTearDown(() {
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(SystemChannels.platform, null);
    });
    await controller.bootstrap();

    await tester.pumpWidget(
      MaterialApp(
        theme: WeiYiTheme.light(),
        home: MeTab(controller: controller),
      ),
    );
    await tester.pump();

    await tester.tap(find.byKey(const Key('copy_device_id_button')));
    await tester.pump();

    expect(copiedText, _identity.deviceId);
    expect(find.text('已复制设备 ID'), findsOneWidget);
    controller.dispose();
  });
}
