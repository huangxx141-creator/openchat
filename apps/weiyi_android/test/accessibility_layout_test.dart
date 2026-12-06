import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:weiyi_android/app.dart';
import 'package:weiyi_android/ffi/testing/in_memory_test_core.dart';
import 'package:weiyi_android/models/status_copy.dart';
import 'package:weiyi_android/models/weiyi_models.dart';
import 'package:weiyi_android/screens/chat_screen.dart';
import 'package:weiyi_android/state/app_controller.dart';
import 'package:weiyi_android/theme/weiyi_theme.dart';

import 'test_fakes.dart';

void main() {
  const selfIdentity = LocalIdentity(
    accountId: 'acct_self',
    deviceId: 'dev_self',
    nickname: '测试本机昵称很长也没关系自然换行',
    safetyFingerprint: 'A4F2 9C10 77E1 3B8D 502A 61E4 8F09 C312',
    createdAtMs: 1733472000000,
  );

  final sampleConversations = <ConversationSummary>[
    const ConversationSummary(
      conversationId: 'dm_1',
      type: ConversationType.direct,
      title: '林青',
      unreadCount: 2,
      updatedAtMs: 1733472100000,
      lastMessagePreview: '我们晚上八点在地铁口见，记得带伞。',
      peerContactId: 'c_1',
    ),
    const ConversationSummary(
      conversationId: 'grp_1',
      type: ConversationType.group,
      title: '周末徒步小队',
      unreadCount: 1,
      updatedAtMs: 1733472200000,
      lastMessagePreview: '路线已经发给大家了',
      lastSenderName: '周明',
      memberCount: 5,
    ),
  ];

  final sampleMessages = <String, List<ChatMessage>>{
    'grp_1': const <ChatMessage>[
      ChatMessage(
        messageId: 'm_peer',
        conversationId: 'grp_1',
        kind: MessageKind.text,
        senderId: 'u_zhou',
        senderName: '周明',
        isOutgoing: false,
        body: '明天早上七点在北门集合，多行中文与超长字符串测试 https://example.invalid/very/long/path/without/spaces/1234567890',
        createdAtMs: 1733472000000,
        deliveryStatus: MessageDeliveryStatus.deviceDelivered,
      ),
      ChatMessage(
        messageId: 'm_pending',
        conversationId: 'grp_1',
        kind: MessageKind.text,
        senderId: 'acct_self',
        senderName: '我',
        isOutgoing: true,
        body: '收到，我在整理装备',
        createdAtMs: 1733472100000,
        deliveryStatus: MessageDeliveryStatus.pending,
        canCancelBeforeSend: true,
      ),
      ChatMessage(
        messageId: 'm_relay',
        conversationId: 'grp_1',
        kind: MessageKind.text,
        senderId: 'acct_self',
        senderName: '我',
        isOutgoing: true,
        body: '已发车前提醒',
        createdAtMs: 1733472200000,
        deliveryStatus: MessageDeliveryStatus.relayAccepted,
      ),
      ChatMessage(
        messageId: 'm_expired',
        conversationId: 'grp_1',
        kind: MessageKind.text,
        senderId: 'acct_self',
        senderName: '我',
        isOutgoing: true,
        body: '超过七天那条通知',
        createdAtMs: 1733472300000,
        deliveryStatus: MessageDeliveryStatus.expiredUnconfirmed,
      ),
    ],
    'dm_1': const <ChatMessage>[
      ChatMessage(
        messageId: 'dm_delivered',
        conversationId: 'dm_1',
        kind: MessageKind.text,
        senderId: 'acct_self',
        senderName: '我',
        isOutgoing: true,
        body: '到了告诉我一声',
        createdAtMs: 1733472400000,
        deliveryStatus: MessageDeliveryStatus.deviceDelivered,
      ),
    ],
  };

  Future<AppController> createBootedController() async {
    final ctrl = AppController(
      core: InMemoryTestCore(
        identity: selfIdentity,
        initialConversations: sampleConversations,
        initialMessages: sampleMessages,
      ),
      keystore: FakeKeystoreChannel(),
      security: FakeSecurityChannel(),
      notifications: FakeNotificationChannel(),
      enableEventPolling: false,
    );
    await ctrl.bootstrap();
    return ctrl;
  }

  group('范围红线、360/412dp 布局、200% 字体缩放与无障碍语义测试', () {
    testWidgets('固定三底栏与右上角“＋”仅 3 项，严格不存在朋友圈/语音/红包/附件/通话/小程序',
        (tester) async {
      final ctrl = await createBootedController();
      await tester.pumpWidget(WeiYiApp(controller: ctrl));
      await tester.pumpAndSettle();

      // 三底栏固定标签
      final navBar = tester.widget<NavigationBar>(
        find.byKey(const Key('main_bottom_navigation')),
      );
      expect(navBar.destinations.length, 3);
      expect(find.text('消息'), findsWidgets);
      expect(find.text('联系人'), findsWidgets);
      expect(find.text('我'), findsWidgets);

      // 严禁范围越界入口
      for (final forbidden in const <String>[
        '朋友圈',
        '语音',
        '红包',
        '附件',
        '视频通话',
        '语音通话',
        '小程序',
        '排行榜',
      ]) {
        expect(
          find.textContaining(forbidden),
          findsNothing,
          reason: '首页绝不允许出现范围外功能：$forbidden',
        );
      }

      // 打开右上角“＋”菜单，严格仅 3 项
      await tester.tap(find.byKey(const Key('messages_plus_menu_button')));
      await tester.pumpAndSettle();
      expect(find.text(WeiYiCopy.menuNewDirectChat), findsOneWidget);
      expect(find.text(WeiYiCopy.menuCreateGroup), findsOneWidget);
      expect(find.text(WeiYiCopy.menuScanQr), findsOneWidget);
      expect(find.textContaining('朋友圈'), findsNothing);
    });

    for (final width in const <double>[360.0, 412.0]) {
      for (final brightness in const <Brightness>[
        Brightness.light,
        Brightness.dark,
      ]) {
        testWidgets(
          '宽度 ${width.toInt()}dp + 200% 字体缩放 (${brightness.name}) 无布局溢出且满足 48dp 触控区',
          (tester) async {
            tester.view.physicalSize = Size(width, 800);
            tester.view.devicePixelRatio = 1.0;
            tester.platformDispatcher.textScaleFactorTestValue = 2.0;
            tester.platformDispatcher.accessibilityFeaturesTestValue =
                const FakeAccessibilityFeatures(disableAnimations: true);
            addTearDown(tester.view.resetPhysicalSize);
            addTearDown(tester.view.resetDevicePixelRatio);
            addTearDown(
              tester.platformDispatcher.clearTextScaleFactorTestValue,
            );
            addTearDown(
              tester.platformDispatcher.clearAccessibilityFeaturesTestValue,
            );

            final ctrl = await createBootedController();
            ctrl.setThemeMode(
              brightness == Brightness.dark ? ThemeMode.dark : ThemeMode.light,
            );

            // 1) 主框架三底栏切换检查
            await tester.pumpWidget(WeiYiApp(controller: ctrl));
            await tester.pumpAndSettle();
            expect(tester.takeException(), isNull);

            final plusSize = tester.getSize(
              find.byKey(const Key('messages_plus_menu_button')),
            );
            expect(plusSize.width, greaterThanOrEqualTo(48));
            expect(plusSize.height, greaterThanOrEqualTo(48));

            // 切换到“联系人”与“我”
            await tester.tap(find.text('联系人').last);
            await tester.pumpAndSettle();
            expect(tester.takeException(), isNull);

            await tester.tap(find.text('我').last);
            await tester.pumpAndSettle();
            expect(tester.takeException(), isNull);

            // 2) 群聊会话页在 200% 缩放下无溢出，且发送/更多按钮 >= 48dp
            await tester.pumpWidget(
              MaterialApp(
                theme: brightness == Brightness.dark
                    ? WeiYiTheme.dark()
                    : WeiYiTheme.light(),
                home: ChatScreen(controller: ctrl, conversationId: 'grp_1'),
              ),
            );
            await tester.pumpAndSettle();
            expect(tester.takeException(), isNull);

            final sendSize = tester.getSize(
              find.byKey(const Key('chat_send_button')),
            );
            expect(sendSize.height, greaterThanOrEqualTo(48));
            expect(sendSize.width, greaterThanOrEqualTo(48));

            final moreSize = tester.getSize(
              find.byKey(const Key('chat_more_button')),
            );
            expect(moreSize.height, greaterThanOrEqualTo(48));
            expect(moreSize.width, greaterThanOrEqualTo(48));
          },
        );
      }
    }

    testWidgets('TalkBack 语义树可区分群名、发言人、待发送、已寄存、对方设备已收到、未确认送达',
        (tester) async {
      final handle = tester.ensureSemantics();
      try {
        final ctrl = await createBootedController();

        // 群聊语义验证
        await tester.pumpWidget(
          MaterialApp(
            theme: WeiYiTheme.light(),
            home: ChatScreen(controller: ctrl, conversationId: 'grp_1'),
          ),
        );
        await tester.pumpAndSettle();

        expect(
          find.bySemanticsLabel(RegExp('群聊 周末徒步小队.*发言人 周明')),
          findsOneWidget,
        );
        expect(find.bySemanticsLabel(RegExp('待发送')), findsWidgets);
        expect(find.bySemanticsLabel(RegExp('已寄存')), findsWidgets);
        expect(find.bySemanticsLabel(RegExp('未确认送达')), findsWidgets);

        // 单聊“对方设备已收到”语义验证
        await tester.pumpWidget(
          MaterialApp(
            theme: WeiYiTheme.light(),
            home: ChatScreen(controller: ctrl, conversationId: 'dm_1'),
          ),
        );
        await tester.pumpAndSettle();

        expect(find.bySemanticsLabel(RegExp('对方设备已收到')), findsWidgets);
      } finally {
        handle.dispose();
      }
    });
  });
}
