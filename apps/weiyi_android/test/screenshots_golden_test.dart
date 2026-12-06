import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:weiyi_android/app.dart';
import 'package:weiyi_android/ffi/testing/in_memory_test_core.dart';
import 'package:weiyi_android/models/weiyi_models.dart';
import 'package:weiyi_android/screens/chat_screen.dart';
import 'package:weiyi_android/screens/group_details_screen.dart';
import 'package:weiyi_android/state/app_controller.dart';
import 'package:weiyi_android/theme/weiyi_theme.dart';

import 'test_fakes.dart';

/// 尝试在本地测试环境中加载系统真实中文字体与 Flutter MaterialIcons 字体，
/// 以便导出清晰可读的高清中英文 UI 截图（无系统字体时静默回退，不影响 CI 测试通过）。
Future<void> _loadRealFontsIfAvailable() async {
  // 1. 加载 MaterialIcons（支持 FLUTTER_ROOT 与从 dart 可执行路径自动反推），确保图标不渲染成方块
  final flutterRoot = Platform.environment['FLUTTER_ROOT'];
  final dartExe = File(Platform.resolvedExecutable);
  final inferredCacheDir = dartExe.parent.parent.parent;
  final iconCandidates = <String>[
    if (flutterRoot != null && flutterRoot.isNotEmpty) ...<String>[
      '$flutterRoot/bin/cache/artifacts/material_fonts/MaterialIcons-Regular.otf',
      '$flutterRoot\\bin\\cache\\artifacts\\material_fonts\\MaterialIcons-Regular.otf',
    ],
    '${inferredCacheDir.path}${Platform.pathSeparator}artifacts${Platform.pathSeparator}material_fonts${Platform.pathSeparator}MaterialIcons-Regular.otf',
  ];
  for (final path in iconCandidates) {
    final file = File(path);
    if (file.existsSync()) {
      final bytes = await file.readAsBytes();
      final loader = FontLoader('MaterialIcons')
        ..addFont(Future<ByteData>.value(ByteData.sublistView(bytes)));
      await loader.load();
      break;
    }
  }

  // 2. 加载清晰的无衬线中文字体（常规+粗体）注册为 Roboto 与 FlutterTest，确保 AppBar/按钮/正文零方块
  final cjkCandidates = <(String, String?)>[
    (r'C:\Windows\Fonts\Deng.ttf', r'C:\Windows\Fonts\Dengb.ttf'),
    (r'C:\Windows\Fonts\simhei.ttf', null),
    (r'C:\Windows\Fonts\msyh.ttc', null),
    ('/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc', null),
    ('/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc', null),
    ('/System/Library/Fonts/STHeiti Light.ttc', null),
  ];
  for (final (regularPath, boldPath) in cjkCandidates) {
    final regularFile = File(regularPath);
    if (regularFile.existsSync()) {
      final regBytes = await regularFile.readAsBytes();
      final boldFile = boldPath != null ? File(boldPath) : null;
      final boldBytes =
          (boldFile != null && boldFile.existsSync()) ? await boldFile.readAsBytes() : null;
      for (final family in const <String>['Roboto', 'FlutterTest', 'monospace']) {
        final loader = FontLoader(family)
          ..addFont(Future<ByteData>.value(ByteData.sublistView(regBytes)));
        if (boldBytes != null) {
          loader.addFont(Future<ByteData>.value(ByteData.sublistView(boldBytes)));
        }
        await loader.load();
      }
      break;
    }
  }
}

Future<void> _captureBoundaryToFile(
  WidgetTester tester,
  GlobalKey boundaryKey,
  String filename,
) async {
  // 仅在传入 `flutter test --update-goldens` 或 `WEIYI_GENERATE_SCREENSHOTS=1` 时写出 PNG，
  // 普通 `flutter test`（含 Linux CI）仍完整执行渲染与防溢出校验，避免跨 OS 字体像素差异误报。
  if (!autoUpdateGoldenFiles &&
      Platform.environment['WEIYI_GENERATE_SCREENSHOTS'] != '1') {
    return;
  }
  await tester.runAsync(() async {
    final renderObj = boundaryKey.currentContext?.findRenderObject();
    if (renderObj is! RenderRepaintBoundary) {
      throw StateError('未找到截图边界 RenderRepaintBoundary: $filename');
    }
    final image = await renderObj.toImage(pixelRatio: 2.0);
    final byteData = await image.toByteData(format: ui.ImageByteFormat.png);
    image.dispose();
    if (byteData == null) {
      throw StateError('PNG 编码返回空数据: $filename');
    }
    final outDir = Directory('screenshots');
    if (!outDir.existsSync()) {
      outDir.createSync(recursive: true);
    }
    final outFile = File('${outDir.path}${Platform.pathSeparator}$filename');
    await outFile.writeAsBytes(
      byteData.buffer.asUint8List(
        byteData.offsetInBytes,
        byteData.lengthInBytes,
      ),
      flush: true,
    );
  });
}

void main() {
  setUpAll(() async {
    await _loadRealFontsIfAvailable();
  });

  final now = DateTime.now();
  final baseTime = DateTime(now.year, now.month, now.day, 10, 20);
  int minOffset(int minutes) =>
      baseTime.add(Duration(minutes: minutes)).millisecondsSinceEpoch;

  final selfIdentity = LocalIdentity(
    accountId: 'acct_self',
    deviceId: 'dev_self_android',
    nickname: '陈默',
    safetyFingerprint: 'A4F2 9C10 77E1 3B8D 502A 61E4 8F09 C312',
    createdAtMs: minOffset(-120),
  );

  final sampleContacts = <ContactItem>[
    const ContactItem(
      contactId: 'acct_lin',
      nickname: '林青',
      safetyFingerprint: '91B4 22E8 4D07 F19C 6A31 0E77 5C42 8B10',
      verificationState: ContactVerificationState.verified,
      blocked: false,
      relayEndpoints: <String>[
        'https://relay-n1.example.org',
        'https://relay-n2.example.org',
      ],
    ),
    const ContactItem(
      contactId: 'acct_zhou',
      nickname: '周明',
      safetyFingerprint: '3E8A 55C1 9012 4B7D E209 7A11 4C63 9F02',
      verificationState: ContactVerificationState.verified,
      blocked: false,
      relayEndpoints: <String>['https://relay-n1.example.org'],
    ),
  ];

  final sampleConversations = <ConversationSummary>[
    ConversationSummary(
      conversationId: 'dm_lin',
      type: ConversationType.direct,
      title: '林青',
      unreadCount: 1,
      updatedAtMs: minOffset(12),
      lastMessagePreview: '自托管驿站已经部署好了，晚上测试一下离线补收。',
      peerContactId: 'acct_lin',
    ),
    ConversationSummary(
      conversationId: 'conv_grp_hike',
      groupId: 'grp_hike',
      type: ConversationType.group,
      title: '周末徒步小队',
      unreadCount: 2,
      updatedAtMs: minOffset(18),
      lastMessagePreview: '路线图与明早集合时间已确认',
      lastSenderName: '周明',
      memberCount: 3,
      pendingInviteCount: 1,
      isOwner: true,
    ),
  ];

  final sampleMessages = <String, List<ChatMessage>>{
    'dm_lin': <ChatMessage>[
      ChatMessage(
        messageId: 'dm_m1',
        conversationId: 'dm_lin',
        kind: MessageKind.text,
        senderId: 'acct_lin',
        senderName: '林青',
        isOutgoing: false,
        body: '嗨，我已经把你发的邀请口令验证好了，安全指纹完全一致。',
        createdAtMs: minOffset(0),
        deliveryStatus: MessageDeliveryStatus.deviceDelivered,
      ),
      ChatMessage(
        messageId: 'dm_m2',
        conversationId: 'dm_lin',
        kind: MessageKind.text,
        senderId: 'acct_self',
        senderName: '陈默',
        isOutgoing: true,
        body: '太好了！这条消息已通过 OpenMLS 端到端加密。',
        createdAtMs: minOffset(4),
        deliveryStatus: MessageDeliveryStatus.deviceDelivered,
      ),
      ChatMessage(
        messageId: 'dm_m3',
        conversationId: 'dm_lin',
        kind: MessageKind.text,
        senderId: 'acct_self',
        senderName: '陈默',
        isOutgoing: true,
        body: '如果等会进地铁断网，驿站会自动帮我们寄存 7 天。',
        createdAtMs: minOffset(9),
        deliveryStatus: MessageDeliveryStatus.relayAccepted,
        expiresAtMs: minOffset(9) + 7 * 86400 * 1000,
      ),
      ChatMessage(
        messageId: 'dm_m4',
        conversationId: 'dm_lin',
        kind: MessageKind.text,
        senderId: 'acct_self',
        senderName: '陈默',
        isOutgoing: true,
        body: '待发送队列中的下一条测试消息。',
        createdAtMs: minOffset(12),
        deliveryStatus: MessageDeliveryStatus.pending,
        canCancelBeforeSend: true,
      ),
    ],
    'conv_grp_hike': <ChatMessage>[
      ChatMessage(
        messageId: 'grp_sys1',
        conversationId: 'conv_grp_hike',
        kind: MessageKind.systemEvent,
        senderId: 'system',
        senderName: '系统',
        isOutgoing: false,
        body: '周明加入了群聊',
        createdAtMs: minOffset(13),
        deliveryStatus: MessageDeliveryStatus.deviceDelivered,
      ),
      ChatMessage(
        messageId: 'grp_m1',
        conversationId: 'conv_grp_hike',
        kind: MessageKind.text,
        senderId: 'acct_zhou',
        senderName: '周明',
        isOutgoing: false,
        body: '明早 7:30 北门集合，记得带水与冲锋衣。',
        createdAtMs: minOffset(15),
        deliveryStatus: MessageDeliveryStatus.deviceDelivered,
      ),
      ChatMessage(
        messageId: 'grp_m2',
        conversationId: 'conv_grp_hike',
        kind: MessageKind.text,
        senderId: 'acct_self',
        senderName: '陈默',
        isOutgoing: true,
        body: '收到！我带了备用急救包和头灯。',
        createdAtMs: minOffset(18),
        deliveryStatus: MessageDeliveryStatus.relayAccepted,
        recipientSnapshots: const <RecipientDeviceSnapshot>[
          RecipientDeviceSnapshot(
            memberAccountId: 'acct_lin',
            memberNickname: '林青',
            deviceId: 'dev_lin',
            state: RecipientDeviceState.deviceReceived,
          ),
          RecipientDeviceSnapshot(
            memberAccountId: 'acct_zhou',
            memberNickname: '周明',
            deviceId: 'dev_zhou',
            state: RecipientDeviceState.relayAccepted,
          ),
        ],
      ),
    ],
  };

  final sampleGroupDetails = <String, GroupDetailInfo>{
    'grp_hike': GroupDetailInfo(
      groupId: 'grp_hike',
      name: '周末徒步小队',
      ownerAccountId: 'acct_self',
      isSelfOwner: true,
      membershipState: GroupMembershipState.active,
      epoch: 3,
      members: const <GroupMemberItem>[
        GroupMemberItem(
          accountId: 'acct_self',
          nickname: '陈默',
          safetyFingerprint: 'A4F2 9C10 77E1 3B8D',
          isOwner: true,
          isSelf: true,
          joinedAtMs: 1,
        ),
        GroupMemberItem(
          accountId: 'acct_lin',
          nickname: '林青',
          safetyFingerprint: '91B4 22E8 4D07 F19C',
          isOwner: false,
          isSelf: false,
          joinedAtMs: 2,
        ),
        GroupMemberItem(
          accountId: 'acct_zhou',
          nickname: '周明',
          safetyFingerprint: '3E8A 55C1 9012 4B7D',
          isOwner: false,
          isSelf: false,
          joinedAtMs: 3,
        ),
      ],
      pendingInvites: <GroupPendingInvite>[
        GroupPendingInvite(
          inviteId: 'ginv_1',
          targetAccountId: 'acct_su',
          targetNickname: '苏晴',
          createdAtMs: minOffset(-10),
          expiresAtMs: minOffset(-10) + 7 * 86400 * 1000,
        ),
      ],
    ),
  };

  Future<AppController> makeBooted({
    bool withIdentity = true,
    ThemeMode themeMode = ThemeMode.light,
  }) async {
    final ctrl = AppController(
      core: InMemoryTestCore(
        identity: withIdentity ? selfIdentity : null,
        initialContacts: sampleContacts,
        initialConversations: sampleConversations,
        initialMessages: sampleMessages,
        initialGroupDetails: sampleGroupDetails,
      ),
      keystore: FakeKeystoreChannel(),
      security: FakeSecurityChannel(),
      notifications: FakeNotificationChannel(),
      enableEventPolling: false,
      themeMode: themeMode,
    );
    await ctrl.bootstrap();
    return ctrl;
  }

  Future<void> renderAndCapture(
    WidgetTester tester, {
    required Size viewport,
    required double textScale,
    required Widget child,
    required String filename,
  }) async {
    tester.view.physicalSize = viewport;
    tester.view.devicePixelRatio = 1.0;
    tester.platformDispatcher.textScaleFactorTestValue = textScale;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);

    final boundaryKey = GlobalKey();
    await tester.pumpWidget(
      RepaintBoundary(
        key: boundaryKey,
        child: child,
      ),
    );
    await tester.pumpAndSettle();
    expect(
      tester.takeException(),
      isNull,
      reason: '截图场景 $filename 出现渲染或布局溢出异常',
    );
    await _captureBoundaryToFile(tester, boundaryKey, filename);
  }

  group('OpenChat 核心 4 屏亮暗主题与 360/412dp + 200% 字号截图渲染测试', () {
    for (final mode in const <ThemeMode>[ThemeMode.light, ThemeMode.dark]) {
      final suffix = mode == ThemeMode.dark ? 'dark' : 'light';
      final theme =
          mode == ThemeMode.dark ? WeiYiTheme.dark() : WeiYiTheme.light();

      testWidgets('屏幕 1｜首次建号页 ($suffix, 412dp)', (tester) async {
        final ctrl = await makeBooted(withIdentity: false, themeMode: mode);
        await renderAndCapture(
          tester,
          viewport: const Size(412, 860),
          textScale: 1.0,
          child: WeiYiApp(controller: ctrl),
          filename: '01_onboarding_$suffix.png',
        );
        expect(find.text('创建本机身份'), findsWidgets);
        expect(find.textContaining('OpenChat'), findsOneWidget);
        expect(find.bySemanticsLabel('OpenChat 信封折角标识'), findsOneWidget);
        expect(
          tester.widget<MaterialApp>(find.byType(MaterialApp)).title,
          'OpenChat',
        );
      });

      testWidgets('屏幕 2｜消息列表页 ($suffix, 412dp)', (tester) async {
        final ctrl = await makeBooted(themeMode: mode);
        await renderAndCapture(
          tester,
          viewport: const Size(412, 860),
          textScale: 1.0,
          child: WeiYiApp(controller: ctrl),
          filename: '02_messages_$suffix.png',
        );
        expect(find.text('林青'), findsOneWidget);
        expect(find.textContaining('周末徒步小队'), findsOneWidget);
      });

      testWidgets('屏幕 3｜单聊会话页 ($suffix, 412dp)', (tester) async {
        final ctrl = await makeBooted(themeMode: mode);
        await renderAndCapture(
          tester,
          viewport: const Size(412, 860),
          textScale: 1.0,
          child: MaterialApp(
            debugShowCheckedModeBanner: false,
            theme: theme,
            home: ChatScreen(controller: ctrl, conversationId: 'dm_lin'),
          ),
          filename: '03_direct_chat_$suffix.png',
        );
        expect(find.text('对方设备已收到'), findsOneWidget);
        expect(find.text('已寄存'), findsOneWidget);
        expect(find.text('待发送'), findsOneWidget);
      });

      testWidgets('屏幕 4a｜群聊会话页 ($suffix, 412dp)', (tester) async {
        final ctrl = await makeBooted(themeMode: mode);
        await renderAndCapture(
          tester,
          viewport: const Size(412, 860),
          textScale: 1.0,
          child: MaterialApp(
            debugShowCheckedModeBanner: false,
            theme: theme,
            home: ChatScreen(
              controller: ctrl,
              conversationId: 'conv_grp_hike',
            ),
          ),
          filename: '04_group_chat_$suffix.png',
        );
        expect(find.text('1/2 台成员设备已收到'), findsOneWidget);
      });

      testWidgets('屏幕 4b｜群详情页 ($suffix, 412dp)', (tester) async {
        final ctrl = await makeBooted(themeMode: mode);
        await renderAndCapture(
          tester,
          viewport: const Size(412, 860),
          textScale: 1.0,
          child: MaterialApp(
            debugShowCheckedModeBanner: false,
            theme: theme,
            home: GroupDetailsScreen(
              controller: ctrl,
              groupId: 'grp_hike',
            ),
          ),
          filename: '05_group_details_$suffix.png',
        );
        expect(find.text('周末徒步小队'), findsOneWidget);
        expect(
          find.byKey(const Key('owner_pending_invites_section')),
          findsOneWidget,
        );
      });
    }

    testWidgets('极限无障碍场景｜360dp 宽 + 200% 系统字体缩放（亮色群聊）',
        (tester) async {
      final ctrl = await makeBooted(themeMode: ThemeMode.light);
      await renderAndCapture(
        tester,
        viewport: const Size(360, 800),
        textScale: 2.0,
        child: MaterialApp(
          debugShowCheckedModeBanner: false,
          theme: WeiYiTheme.light(),
          home: ChatScreen(
            controller: ctrl,
            conversationId: 'conv_grp_hike',
          ),
        ),
        filename: '06_group_chat_360dp_200pct_light.png',
      );
      expect(find.text('1/2 台成员设备已收到'), findsOneWidget);
    });
  });
}
