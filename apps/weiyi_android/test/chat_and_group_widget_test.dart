import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:weiyi_android/app.dart';
import 'package:weiyi_android/ffi/testing/in_memory_test_core.dart';
import 'package:weiyi_android/models/status_copy.dart';
import 'package:weiyi_android/models/weiyi_models.dart';
import 'package:weiyi_android/platform/security_channel.dart';
import 'package:weiyi_android/screens/chat_screen.dart';
import 'package:weiyi_android/screens/contact_detail_screen.dart';
import 'package:weiyi_android/screens/create_group_screen.dart';
import 'package:weiyi_android/screens/device_data_screen.dart';
import 'package:weiyi_android/screens/group_details_screen.dart';
import 'package:weiyi_android/screens/my_invite_code_screen.dart';
import 'package:weiyi_android/screens/relay_management_screen.dart';
import 'package:weiyi_android/screens/scan_invite_screen.dart';
import 'package:weiyi_android/state/app_controller.dart';
import 'package:weiyi_android/theme/weiyi_theme.dart';

import 'test_fakes.dart';

void main() {
  const selfIdentity = LocalIdentity(
    accountId: 'acct_self',
    deviceId: 'dev_self',
    nickname: '我方本机',
    safetyFingerprint: 'A1B2 C3D4 E5F6 0718',
    createdAtMs: 1733472000000,
  );

  AppController makeController({
    LocalIdentity? identity = selfIdentity,
    bool isDeviceSecure = true,
    List<ContactItem>? contacts,
    List<ConversationSummary>? conversations,
    Map<String, List<ChatMessage>>? messages,
    Map<String, GroupDetailInfo>? groupDetails,
    List<RelayNodeInfo>? relays,
    FakeKeystoreChannel? keystore,
    FakeSecurityChannel? security,
  }) {
    return AppController(
      core: InMemoryTestCore(
        identity: identity,
        initialContacts: contacts,
        initialConversations: conversations,
        initialMessages: messages,
        initialGroupDetails: groupDetails,
        initialRelays: relays,
      ),
      keystore: keystore ?? FakeKeystoreChannel(isDeviceSecure: isDeviceSecure),
      security: security ?? FakeSecurityChannel(),
      notifications: FakeNotificationChannel(),
      enableEventPolling: false,
    );
  }

  group('核心交互逻辑与安全边界 Widget 测试', () {
    testWidgets('设备无安全锁屏时阻止静默降级并提示前往系统安全设置', (tester) async {
      final ctrl = makeController(identity: null, isDeviceSecure: false);
      await ctrl.bootstrap();

      await tester.pumpWidget(WeiYiApp(controller: ctrl));
      await tester.pumpAndSettle();

      expect(find.text('需要先开启系统安全锁屏'), findsOneWidget);
      expect(find.text('前往系统安全设置'), findsOneWidget);
      expect(find.byKey(const Key('onboarding_create_button')), findsNothing);
    });

    testWidgets('单聊与群聊草稿严格隔离，互不覆盖', (tester) async {
      const dmConv = ConversationSummary(
        conversationId: 'dm_1',
        type: ConversationType.direct,
        title: '林青',
        unreadCount: 0,
        updatedAtMs: 1733472100000,
        peerContactId: 'c_1',
      );
      const grpConv = ConversationSummary(
        conversationId: 'grp_1',
        type: ConversationType.group,
        title: '周末徒步小队',
        unreadCount: 0,
        updatedAtMs: 1733472200000,
        memberCount: 3,
      );

      final ctrl = makeController(conversations: <ConversationSummary>[
        dmConv,
        grpConv,
      ]);
      await ctrl.bootstrap();

      await tester.pumpWidget(
        MaterialApp(
          theme: WeiYiTheme.light(),
          home: ChatScreen(controller: ctrl, conversationId: 'dm_1'),
        ),
      );
      await tester.pumpAndSettle();

      await tester.enterText(
        find.byKey(const Key('chat_message_input')),
        '给林青的私聊草稿',
      );
      await tester.pump();

      // 切换进入群聊，确认输入栏不包含单聊草稿
      await tester.pumpWidget(
        MaterialApp(
          theme: WeiYiTheme.light(),
          home: ChatScreen(controller: ctrl, conversationId: 'grp_1'),
        ),
      );
      await tester.pumpAndSettle();

      final groupInput = tester.widget<TextField>(
        find.byKey(const Key('chat_message_input')),
      );
      expect(groupInput.controller?.text, isEmpty);

      await tester.enterText(
        find.byKey(const Key('chat_message_input')),
        '群聊集合地点草稿',
      );
      await tester.pump();

      // 切回单聊，确认各自草稿完整保留且互不串味
      await tester.pumpWidget(
        MaterialApp(
          theme: WeiYiTheme.light(),
          home: ChatScreen(controller: ctrl, conversationId: 'dm_1'),
        ),
      );
      await tester.pumpAndSettle();

      final dmInput = tester.widget<TextField>(
        find.byKey(const Key('chat_message_input')),
      );
      expect(dmInput.controller?.text, '给林青的私聊草稿');
      expect(ctrl.findConversation('grp_1')?.draftText, '群聊集合地点草稿');
    });

    testWidgets('发起群聊严格执行 20 人上限（含群主），勾选第 21 人被阻止并明确提示',
        (tester) async {
      final twentyContacts = List<ContactItem>.generate(
        20,
        (i) => ContactItem(
          contactId: 'c_$i',
          nickname: '联系人$i',
          safetyFingerprint: 'FP $i',
          verificationState: ContactVerificationState.verified,
          blocked: false,
          relayEndpoints: const <String>['https://relay.example.test'],
        ),
      );

      final ctrl = makeController(contacts: twentyContacts);
      await ctrl.bootstrap();

      await tester.pumpWidget(
        MaterialApp(
          theme: WeiYiTheme.light(),
          home: CreateGroupScreen(controller: ctrl),
        ),
      );
      await tester.pumpAndSettle();

      final listScrollable = find.descendant(
        of: find.byKey(const Key('create_group_contacts_list')),
        matching: find.byType(Scrollable),
      );

      // 依次勾选 19 位联系人（含群主总计 20/20）
      for (var i = 0; i < 19; i++) {
        final itemFinder = find.byKey(Key('select_contact_c_$i'));
        await tester.scrollUntilVisible(
          itemFinder,
          120,
          scrollable: listScrollable,
        );
        await tester.tap(itemFinder);
        await tester.pump();
      }
      expect(find.textContaining('20/20'), findsOneWidget);

      // 尝试勾选第 20 位联系人（总计第 21 人），应被拦截并给出 20 人上限提示
      final twentiethFinder = find.byKey(const Key('select_contact_c_19'));
      await tester.scrollUntilVisible(
        twentiethFinder,
        120,
        scrollable: listScrollable,
      );
      await tester.tap(twentiethFinder);
      await tester.pump();

      expect(find.byKey(const Key('group_limit_warning_text')), findsOneWidget);
      expect(find.textContaining('20 人上限'), findsOneWidget);
    });

    testWidgets('群成员变化时发送草稿弹出“群成员已变化，请确认发送”确认窗', (tester) async {
      const grpConv = ConversationSummary(
        conversationId: 'grp_warn',
        type: ConversationType.group,
        title: '核心研发群',
        unreadCount: 0,
        updatedAtMs: 1733472200000,
        memberCount: 4,
        draftText: '发布计划已整理好',
        memberChangedSinceDraft: true,
      );

      final ctrl = makeController(conversations: <ConversationSummary>[grpConv]);
      await ctrl.bootstrap();

      await tester.pumpWidget(
        MaterialApp(
          theme: WeiYiTheme.light(),
          home: ChatScreen(controller: ctrl, conversationId: 'grp_warn'),
        ),
      );
      await tester.pumpAndSettle();

      await tester.tap(find.byKey(const Key('chat_send_button')));
      await tester.pumpAndSettle();

      expect(find.text(WeiYiCopy.groupMemberChangedTitle), findsOneWidget);
      await tester.tap(find.byKey(const Key('confirm_send_after_member_change')));
      await tester.pumpAndSettle();

      expect(find.text('发布计划已整理好'), findsOneWidget);
    });

    testWidgets('群主详情页可见待处理邀请且禁退群，普通成员退群后标“退群待生效”', (tester) async {
      final ownerGroup = GroupDetailInfo(
        groupId: 'grp_owner',
        name: '山野同行',
        ownerAccountId: selfIdentity.accountId,
        isSelfOwner: true,
        membershipState: GroupMembershipState.active,
        epoch: 2,
        members: const <GroupMemberItem>[
          GroupMemberItem(
            accountId: 'acct_self',
            nickname: '我方本机',
            safetyFingerprint: 'FP_SELF',
            isOwner: true,
            isSelf: true,
            joinedAtMs: 1000,
          ),
          GroupMemberItem(
            accountId: 'acct_b',
            nickname: '林青',
            safetyFingerprint: 'FP_B',
            isOwner: false,
            isSelf: false,
            joinedAtMs: 1001,
          ),
        ],
        pendingInvites: const <GroupPendingInvite>[
          GroupPendingInvite(
            inviteId: 'ginv_1',
            targetAccountId: 'acct_c',
            targetNickname: '周明',
            createdAtMs: 1002,
            expiresAtMs: 2000000000000,
          ),
        ],
      );

      const memberGroup = GroupDetailInfo(
        groupId: 'grp_member',
        name: '读书小组',
        ownerAccountId: 'acct_owner',
        isSelfOwner: false,
        membershipState: GroupMembershipState.active,
        epoch: 2,
        members: <GroupMemberItem>[
          GroupMemberItem(
            accountId: 'acct_owner',
            nickname: '群主甲',
            safetyFingerprint: 'FP_O',
            isOwner: true,
            isSelf: false,
            joinedAtMs: 1000,
          ),
          GroupMemberItem(
            accountId: 'acct_self',
            nickname: '我方本机',
            safetyFingerprint: 'FP_SELF',
            isOwner: false,
            isSelf: true,
            joinedAtMs: 1001,
          ),
        ],
        pendingInvites: <GroupPendingInvite>[
          GroupPendingInvite(
            inviteId: 'ginv_hidden',
            targetAccountId: 'acct_d',
            targetNickname: '隐藏受邀人',
            createdAtMs: 1002,
            expiresAtMs: 2000000000000,
          ),
        ],
      );

      final ctrl = makeController(
        conversations: const <ConversationSummary>[
          ConversationSummary(
            conversationId: 'grp_owner',
            type: ConversationType.group,
            title: '山野同行',
            unreadCount: 0,
            updatedAtMs: 1733472000000,
            memberCount: 2,
            isOwner: true,
          ),
          ConversationSummary(
            conversationId: 'grp_member',
            type: ConversationType.group,
            title: '读书小组',
            unreadCount: 0,
            updatedAtMs: 1733472000000,
            memberCount: 2,
            isOwner: false,
          ),
        ],
        groupDetails: <String, GroupDetailInfo>{
          'grp_owner': ownerGroup,
          'grp_member': memberGroup,
        },
      );
      await ctrl.bootstrap();

      // 1) 群主视角：可见待处理邀请、移除弹窗说明不可删对方手机记录、退出按钮禁用
      await tester.pumpWidget(
        MaterialApp(
          theme: WeiYiTheme.light(),
          home: GroupDetailsScreen(controller: ctrl, groupId: 'grp_owner'),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.byKey(const Key('owner_pending_invites_section')), findsOneWidget);
      expect(find.byKey(const Key('owner_leave_disabled_reason')), findsOneWidget);
      final ownerLeaveBtn = tester.widget<OutlinedButton>(
        find.byKey(const Key('leave_group_button')),
      );
      expect(ownerLeaveBtn.onPressed, isNull);

      await tester.tap(find.byKey(const Key('remove_member_btn_acct_b')));
      await tester.pumpAndSettle();
      expect(find.textContaining('无法删除对方手机已存记录'), findsOneWidget);
      await tester.tap(find.text('取消'));
      await tester.pumpAndSettle();

      // 2) 普通成员视角：看不到待处理邀请，点击退出后立即进入“退群待生效”
      await tester.pumpWidget(
        MaterialApp(
          theme: WeiYiTheme.light(),
          home: GroupDetailsScreen(controller: ctrl, groupId: 'grp_member'),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.byKey(const Key('owner_pending_invites_section')), findsNothing);
      expect(find.text('隐藏受邀人'), findsNothing);

      await tester.tap(find.byKey(const Key('leave_group_button')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const Key('confirm_leave_group_button')));
      await tester.pumpAndSettle();

      expect(find.textContaining(WeiYiCopy.groupLeavePending), findsWidgets);
    });

    testWidgets('扫码拒绝相机权限回退口令输入、拦截外部 URL，离线加友显示“等待连接”', (tester) async {
      final security = FakeSecurityChannel(
        cameraPermission: CameraPermissionState.denied,
      );
      final ctrl = makeController(security: security);
      await ctrl.bootstrap();
      await ctrl.setOnlineStatus(false);

      await tester.pumpWidget(
        MaterialApp(
          theme: WeiYiTheme.light(),
          home: ScanInviteScreen(controller: ctrl),
        ),
      );
      await tester.pumpAndSettle();

      expect(security.cameraRequestCount, 1);
      expect(find.byKey(const Key('manual_invite_token_field')), findsOneWidget);

      // 尝试输入外部 URL：必须直接拦截拒绝打开
      await tester.enterText(
        find.byKey(const Key('manual_invite_token_field')),
        'https://phishing.example.com/login',
      );
      await tester.tap(find.byKey(const Key('parse_invite_token_button')));
      await tester.pumpAndSettle();
      expect(find.text(WeiYiCopy.inviteExternalUrlRejected), findsOneWidget);

      // 输入合法 OpenChat 邀请口令，进入名片确认页，离线提交后显示“等待连接”而不标“已验证”
      await tester.enterText(
        find.byKey(const Key('manual_invite_token_field')),
        '${kWeiYiInviteCodePrefix}valid_token_001',
      );
      await tester.tap(find.byKey(const Key('parse_invite_token_button')));
      await tester.pumpAndSettle();

      expect(find.text('核对联系人名片'), findsOneWidget);
      await tester.tap(find.byKey(const Key('confirm_add_contact_button')));
      await tester.pumpAndSettle();

      expect(find.textContaining(WeiYiCopy.inviteWaitingConnection), findsWidgets);
      expect(
        ctrl.contacts.first.verificationState,
        ContactVerificationState.waitingConnection,
      );
    });

    testWidgets('拉黑弹窗写明不清除对方记录且不退共同群；驿站支持移除全部默认节点', (tester) async {
      const contact = ContactItem(
        contactId: 'c_1',
        nickname: '林青',
        safetyFingerprint: '1122 3344',
        verificationState: ContactVerificationState.verified,
        blocked: false,
        relayEndpoints: <String>['https://relay-self.example.test'],
      );
      final ctrl = makeController(contacts: const <ContactItem>[contact]);
      await ctrl.bootstrap();

      await tester.pumpWidget(
        MaterialApp(
          theme: WeiYiTheme.light(),
          home: ContactDetailScreen(controller: ctrl, contactId: 'c_1'),
        ),
      );
      await tester.pumpAndSettle();

      await tester.tap(find.byKey(const Key('block_contact_button')));
      await tester.pumpAndSettle();
      expect(find.text(WeiYiCopy.blockContactExplanation), findsWidgets);
      await tester.tap(find.byKey(const Key('confirm_block_contact_button')));
      await tester.pumpAndSettle();
      expect(ctrl.findContact('c_1')?.blocked, isTrue);

      // 驿站管理：支持移除全部默认推荐节点
      await tester.pumpWidget(
        MaterialApp(
          theme: WeiYiTheme.light(),
          home: RelayManagementScreen(controller: ctrl),
        ),
      );
      await tester.pumpAndSettle();

      expect(
        find.byKey(const Key('remove_all_default_relays_button')),
        findsOneWidget,
      );
      await tester.tap(find.byKey(const Key('remove_all_default_relays_button')));
      await tester.pumpAndSettle();
      await tester.tap(find.text('确认移除'));
      await tester.pumpAndSettle();
      expect(ctrl.relays, isEmpty);

      // 正式路径只允许导入节点离线签发的授权描述，不再通过地址创建占位凭据。
      expect(find.byKey(const Key('import_relay_bundle_button')), findsOneWidget);
      await tester.tap(find.byKey(const Key('import_relay_bundle_button')));
      await tester.pumpAndSettle();
      expect(
        find.byKey(const Key('relay_provisioning_bundle_field')),
        findsOneWidget,
      );
      await tester.enterText(
        find.byKey(const Key('relay_provisioning_bundle_field')),
        '{"version":1,"device_id":"dev_self","read_token":"wycap_private_canary"}',
      );
      await tester.tap(
        find.byKey(const Key('confirm_import_relay_bundle_button')),
      );
      await tester.pumpAndSettle();
      expect(ctrl.relays, isNotEmpty);
      expect(find.text('wycap_private_canary'), findsNothing);
    });

    testWidgets('开启敏感信息认证后，未通过认证时锁定邀请名片与设备数据页，认证通过后解锁',
        (tester) async {
      final fakeKeystore = FakeKeystoreChannel(
        isDeviceSecure: true,
        authResult: false,
      );
      final ctrl = makeController(keystore: fakeKeystore);
      await ctrl.bootstrap();
      ctrl.setRequireAuthForSensitiveViews(true);

      // 认证失败时，设备与数据页保持锁定，绝不露出设备标识或密钥状态
      await tester.pumpWidget(
        MaterialApp(
          theme: WeiYiTheme.light(),
          home: DeviceDataScreen(controller: ctrl),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.byKey(const Key('sensitive_auth_locked_title')), findsOneWidget);
      expect(find.text('本地存储加密与系统密钥库'), findsNothing);

      // 认证通过后，点击解锁按钮即可正常展示
      fakeKeystore.authResult = true;
      await tester.tap(find.byKey(const Key('sensitive_auth_unlock_button')));
      await tester.pumpAndSettle();
      expect(find.text('本地存储加密与系统密钥库'), findsOneWidget);

      // 同样验证我的邀请名片页在认证失败时保持锁定
      fakeKeystore.authResult = false;
      await tester.pumpWidget(
        MaterialApp(
          theme: WeiYiTheme.light(),
          home: MyInviteCodeScreen(controller: ctrl),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.byKey(const Key('sensitive_auth_locked_title')), findsOneWidget);
      expect(find.text('复制邀请口令'), findsNothing);
    });
  });
}
