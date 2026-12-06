import 'package:flutter_test/flutter_test.dart';
import 'package:weiyi_android/ffi/weiyi_core_client.dart';
import 'package:weiyi_android/models/status_copy.dart';
import 'package:weiyi_android/models/weiyi_models.dart';

void main() {
  ChatMessage makeMsg(
    MessageDeliveryStatus status, {
    List<RecipientDeviceSnapshot> snapshots = const <RecipientDeviceSnapshot>[],
  }) {
    return ChatMessage(
      messageId: 'm1',
      conversationId: 'c1',
      kind: MessageKind.text,
      senderId: 'self',
      senderName: '我',
      isOutgoing: true,
      body: '今晚八点碰面',
      createdAtMs: 1733472000000,
      deliveryStatus: status,
      recipientSnapshots: snapshots,
    );
  }

  group('单聊与群聊精确中文状态文案校验', () {
    test('单聊六态逐字匹配且绝不出现“已读”', () {
      final expected = <MessageDeliveryStatus, String>{
        MessageDeliveryStatus.pending: '待发送',
        MessageDeliveryStatus.relayAccepted: '已寄存',
        MessageDeliveryStatus.deviceDelivered: '对方设备已收到',
        MessageDeliveryStatus.temporarilyFailed: '暂未寄存',
        MessageDeliveryStatus.expiredUnconfirmed: '未确认送达',
        MessageDeliveryStatus.storageFull: '空间不足，尚未保存',
      };

      for (final entry in expected.entries) {
        final info = WeiYiCopy.describeMessageStatus(
          makeMsg(entry.key),
          isGroup: false,
        );
        expect(info.label, entry.value);
        expect(info.label.contains('已读'), isFalse);
      }
    });

    test('群聊摘要精确显示 X/Y 台成员设备已收到，绝不出现“全员已送达”或“已读”', () {
      const snaps = <RecipientDeviceSnapshot>[
        RecipientDeviceSnapshot(
          memberAccountId: 'u2',
          memberNickname: '林青',
          deviceId: 'd2',
          state: RecipientDeviceState.deviceReceived,
        ),
        RecipientDeviceSnapshot(
          memberAccountId: 'u3',
          memberNickname: '周明',
          deviceId: 'd3',
          state: RecipientDeviceState.relayAccepted,
        ),
      ];

      final partial = WeiYiCopy.describeMessageStatus(
        makeMsg(MessageDeliveryStatus.relayAccepted, snapshots: snaps),
        isGroup: true,
      );
      expect(partial.label, '1/2 台成员设备已收到');
      expect(partial.label.contains('已读'), isFalse);
      expect(partial.label.contains('全员已送达'), isFalse);

      const allReceived = <RecipientDeviceSnapshot>[
        RecipientDeviceSnapshot(
          memberAccountId: 'u2',
          memberNickname: '林青',
          deviceId: 'd2',
          state: RecipientDeviceState.deviceReceived,
        ),
        RecipientDeviceSnapshot(
          memberAccountId: 'u3',
          memberNickname: '周明',
          deviceId: 'd3',
          state: RecipientDeviceState.deviceReceived,
        ),
      ];
      final full = WeiYiCopy.describeMessageStatus(
        makeMsg(MessageDeliveryStatus.deviceDelivered, snapshots: allReceived),
        isGroup: true,
      );
      expect(full.label, '2/2 台成员设备已收到');
      expect(full.label.contains('全员已送达'), isFalse);
      expect(full.label.contains('已读'), isFalse);
    });

    test('群成员设备详情五态文案逐字匹配（兼容 weiyi-protocol ReplicaDeliveryState）', () {
      expect(
        WeiYiCopy.recipientDeviceStateLabel(RecipientDeviceState.pendingRelay),
        '待寄存',
      );
      expect(
        WeiYiCopy.recipientDeviceStateLabel(RecipientDeviceState.relayAccepted),
        '已寄存',
      );
      expect(
        WeiYiCopy.recipientDeviceStateLabel(RecipientDeviceState.deviceReceived),
        '设备已收到',
      );
      expect(
        WeiYiCopy.recipientDeviceStateLabel(
          RecipientDeviceState.retryableFailure,
        ),
        '暂未寄存',
      );
      expect(
        WeiYiCopy.recipientDeviceStateLabel(
          RecipientDeviceState.expiredUnconfirmed,
        ),
        '到期未确认',
      );
    });

    test('完整兼容 weiyi-protocol snake_case 枚举 JSON 反序列化', () {
      final retryMsg = ChatMessage.fromJson(const <String, dynamic>{
        'message_id': 'm_retry',
        'conversation_id': 'c1',
        'kind': 'text',
        'sender_id': 'self',
        'sender_name': '我',
        'is_outgoing': true,
        'body': '测试重试',
        'created_at_ms': 1000,
        'delivery_status': 'retryable_failure',
      });
      expect(retryMsg.deliveryStatus, MessageDeliveryStatus.temporarilyFailed);

      final snapDelivered =
          RecipientDeviceSnapshot.fromJson(const <String, dynamic>{
        'identity_id': 'u2',
        'device_id': 'd2',
        'state': 'device_delivered',
      });
      expect(snapDelivered.memberAccountId, 'u2');
      expect(snapDelivered.state, RecipientDeviceState.deviceReceived);

      final snapRetry =
          RecipientDeviceSnapshot.fromJson(const <String, dynamic>{
        'identity_id': 'u3',
        'device_id': 'd3',
        'state': 'retryable_failure',
      });
      expect(snapRetry.state, RecipientDeviceState.retryableFailure);

      final leavingConv =
          ConversationSummary.fromJson(const <String, dynamic>{
        'conversation_id': 'grp_1',
        'conversation_type': 'group',
        'title': '测试群',
        'group_membership_state': 'leave_pending',
      });
      expect(
        leavingConv.groupMembershipState,
        GroupMembershipState.leavingPending,
      );

      final changedContact = ContactItem.fromJson(const <String, dynamic>{
        'contact_id': 'c_changed',
        'nickname': '林青',
        'safety_fingerprint': 'AA BB',
        'trust_state': 'identity_changed',
      });
      expect(
        changedContact.verificationState,
        ContactVerificationState.fingerprintChanged,
      );

      final blockedContact = ContactItem.fromJson(const <String, dynamic>{
        'contact_id': 'c_blocked',
        'nickname': '周明',
        'safety_fingerprint': 'CC DD',
        'trust_state': 'blocked',
      });
      expect(blockedContact.blocked, isTrue);

      // 校验 weiyi-ffi CoreEvent `"event"` 标签与 CoreError 稳定错误码映射
      final ev = WeiYiCoreEvent.fromJson(const <String, dynamic>{
        'event': 'message_received',
        'conversation_id': 'conv_1',
        'message_id': 'm_1',
        'notification_body': '收到新消息',
      });
      expect(ev.eventType, 'message_received');

      expect(
        const WeiYiCoreException(
          code: 'group_membership_changed',
          message: '群成员已变化，请确认发送',
        ).isMemberChanged,
        isTrue,
      );
      expect(
        const WeiYiCoreException(
          code: 'group_capacity_reached',
          message: '已达 20 人上限',
        ).isGroupLimitReached,
        isTrue,
      );
      expect(
        const WeiYiCoreException(
          code: 'identity_changed',
          message: '指纹变更',
        ).isFingerprintChanged,
        isTrue,
      );
      expect(
        const WeiYiCoreException(
          code: 'keystore_unavailable',
          message: '无锁屏',
        ).isDeviceNotSecure,
        isTrue,
      );

      final separatedGroupConv =
          ConversationSummary.fromJson(const <String, dynamic>{
        'conversation_id': 'conv_grp_1',
        'group_id': 'grp_real_1',
        'conversation_type': 'group',
        'title': '徒步群',
      });
      expect(separatedGroupConv.effectiveGroupId, 'grp_real_1');

      // 防御性过滤 removed/left 历史群成员，避免污染 20 人名额统计
      final groupDetail = GroupDetailInfo.fromJson(const <String, dynamic>{
        'group_id': 'grp_real_1',
        'name': '徒步群',
        'owner_account_id': 'u1',
        'is_self_owner': true,
        'membership_state': 'active',
        'epoch': 3,
        'members': <Map<String, dynamic>>[
          <String, dynamic>{
            'account_id': 'u1',
            'nickname': '群主',
            'safety_fingerprint': 'FP1',
            'is_owner': true,
            'is_self': true,
            'state': 'active',
            'joined_at_ms': 1,
          },
          <String, dynamic>{
            'account_id': 'u2',
            'nickname': '待退成员',
            'safety_fingerprint': 'FP2',
            'is_owner': false,
            'is_self': false,
            'state': 'leave_pending',
            'joined_at_ms': 1,
          },
          <String, dynamic>{
            'account_id': 'u3',
            'nickname': '已移除成员',
            'safety_fingerprint': 'FP3',
            'is_owner': false,
            'is_self': false,
            'state': 'removed',
            'joined_at_ms': 1,
          },
          <String, dynamic>{
            'account_id': 'u4',
            'nickname': '已退出成员',
            'safety_fingerprint': 'FP4',
            'is_owner': false,
            'is_self': false,
            'state': 'left',
            'joined_at_ms': 1,
          },
        ],
        'pending_invites': <Map<String, dynamic>>[],
      });
      expect(groupDetail.members.length, 2);
      expect(groupDetail.reservedSlots, 2);
    });

    test('禁止打开外部 URL，允许 OpenChat 规范邀请前缀', () {
      expect(WeiYiCopy.isDisallowedExternalUrl('https://evil.example/a'), isTrue);
      expect(WeiYiCopy.isDisallowedExternalUrl('http://127.0.0.1/x'), isTrue);
      expect(WeiYiCopy.isDisallowedExternalUrl('javascript:alert(1)'), isTrue);
      expect(WeiYiCopy.isDisallowedExternalUrl('intent://open'), isTrue);
      expect(
        WeiYiCopy.isDisallowedExternalUrl('${kWeiYiInviteCodePrefix}abc123'),
        isFalse,
      );
    });

    test('TalkBack 语义清晰区分群名、发言人与各种投递状态', () {
      final msg = makeMsg(MessageDeliveryStatus.expiredUnconfirmed);
      final sem = WeiYiCopy.buildMessageSemantics(
        message: msg,
        isGroup: true,
        conversationTitle: '周末徒步小队',
        timeText: '10:30',
      );
      expect(sem, contains('群聊 周末徒步小队'));
      expect(sem, contains('发言人 我'));
      expect(sem, contains('未确认送达'));
    });

    test('本地删除与核心提示文案严禁写成“为所有人撤回”', () {
      expect(WeiYiCopy.deleteLocalRecord, '删除本机记录');
      expect(WeiYiCopy.deleteLocalRecord.contains('撤回'), isFalse);
      expect(WeiYiCopy.offlineBanner, '离线，消息会在联网后发送');
      expect(WeiYiCopy.groupMemberChangedTitle, '群成员已变化，请确认发送');
    });
  });
}
