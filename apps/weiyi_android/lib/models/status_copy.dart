import 'package:flutter/material.dart';

import 'weiyi_models.dart';

/// 视觉语义严重级别（确保状态同时配文字与图标，绝不单靠颜色区分）。
enum StatusTone {
  neutral,
  positive,
  warning,
  danger,
}

/// 单聊/群聊状态展示描述符。
@immutable
class MessageStatusPresentation {
  const MessageStatusPresentation({
    required this.label,
    required this.semanticsLabel,
    required this.icon,
    required this.tone,
    this.tappableForDetail = false,
  });

  final String label;
  final String semanticsLabel;
  final IconData icon;
  final StatusTone tone;
  final bool tappableForDetail;
}

/// OpenChat 全部精确中文状态文案、交互提示与校验规则（集中维护并支持单元测试逐字校验）。
abstract final class WeiYiCopy {
  // 底部三固定导航标签
  static const String tabMessages = '消息';
  static const String tabContacts = '联系人';
  static const String tabMe = '我';

  // 消息页右上角“＋”菜单（严格仅此 3 项）
  static const String menuNewDirectChat = '新建单聊';
  static const String menuCreateGroup = '发起群聊';
  static const String menuScanQr = '扫一扫';

  // 离线顶部单行状态条
  static const String offlineBanner = '离线，消息会在联网后发送';

  // 单聊六态精确文案
  static const String statusPending = '待发送';
  static const String statusRelayAccepted = '已寄存';
  static const String statusDeviceDelivered = '对方设备已收到';
  static const String statusTemporarilyFailed = '暂未寄存';
  static const String statusExpiredUnconfirmed = '未确认送达';
  static const String statusStorageFull = '空间不足，尚未保存';

  // 群聊单设备详情四态文案
  static const String deviceStatePendingRelay = '待寄存';
  static const String deviceStateRelayAccepted = '已寄存';
  static const String deviceStateReceived = '设备已收到';
  static const String deviceStateExpired = '到期未确认';

  // 群成员变化草稿保护文案
  static const String groupMemberChangedTitle = '群成员已变化，请确认发送';

  // 本地删除文案（严禁写成“为所有人撤回”）
  static const String deleteLocalRecord = '删除本机记录';
  static const String deleteLocalRecordHint =
      '仅删除本机保存的记录，无法删除对方或群成员设备上的记录。';

  // 通知隐藏正文时的固定展示文本
  static const String notificationHiddenBody = '收到新消息';

  // 离线加友等待状态（严禁在离线时提前标“已验证”）
  static const String inviteWaitingConnection = '等待连接';

  // 邀请过期/已使用建议
  static const String inviteExpiredSuggestion =
      '该邀请已过期或已使用，请让对方刷新邀请二维码或口令后再试。';

  // 禁止打开外部 URL 提示
  static const String inviteExternalUrlRejected =
      '这不是有效的 OpenChat 邀请，出于安全原因不会打开外部链接。';

  // 拉黑确认说明（明确不清除对方记录且不退共同群）
  static const String blockContactExplanation =
      '拉黑后将阻止对方发起新私聊，但不会清除对方设备已保存的历史记录，也不会退出你们共同所在的群聊。';

  // 移除群成员说明
  static String removeMemberExplanation(String nickname) =>
      '确定将「$nickname」移出群聊吗？移除后对方无法读取新消息，但无法删除对方手机已存记录。';

  // 退群待生效与群主限制文案
  static const String groupLeavePending = '退群待生效';
  static const String groupOwnerCannotLeave =
      '群内尚有其他成员，首版不支持群主退群或转让群主。';

  // 单设备无换机找回声明
  static const String singleDeviceDataNotice =
      '测试数据仅加密保存在本机，不提供云端备份或跨设备找回。卸载应用或更换设备后，本地聊天记录与密钥将无法恢复。';

  // 无安全锁屏拦截说明
  static const String deviceNotSecureBlockingMessage =
      '检测到当前设备未设置系统锁屏（密码、图案或生物识别）。OpenChat 不会静默降级为弱保护，请先在系统设置中开启安全锁屏后再继续。';

  /// 20 人群聊名额提示文案。
  static String groupQuotaLabel({
    required int selectedOrJoinedCount,
    int pendingInviteCount = 0,
  }) {
    final total = selectedOrJoinedCount + pendingInviteCount;
    if (pendingInviteCount > 0) {
      return '成员名额 $total/$kWeiYiGroupMemberLimit 人（含群主及 $pendingInviteCount 位待处理邀请预留）';
    }
    return '成员名额 $total/$kWeiYiGroupMemberLimit 人（含群主）';
  }

  /// 群聊气泡简洁投递摘要（绝不写“全员已送达”或“已读”）。
  static String groupDeliveryRatioLabel({
    required int deliveredDevices,
    required int totalFrozenDevices,
  }) {
    return '$deliveredDevices/$totalFrozenDevices 台成员设备已收到';
  }

  /// 群聊会话页顶栏标题：`群名（已加入人数）`。
  static String groupAppBarTitle(String groupName, int joinedMemberCount) {
    return '$groupName（$joinedMemberCount）';
  }

  /// 消息列表摘要：群消息补上发言者名字，有草稿时优先标草稿。
  static String conversationListPreview(ConversationSummary summary) {
    if (summary.hasDraft) {
      return '[草稿] ${summary.draftText.trim()}';
    }
    final preview = summary.lastMessagePreview.trim();
    if (preview.isEmpty) {
      return summary.isGroup ? '群聊已建立' : '开始对话';
    }
    if (summary.isGroup &&
        summary.lastSenderName != null &&
        summary.lastSenderName!.trim().isNotEmpty) {
      return '${summary.lastSenderName}：$preview';
    }
    return preview;
  }

  /// 根据单聊/群聊消息状态返回精确展示文案、图标、语义与详情可点击性。
  static MessageStatusPresentation describeMessageStatus(
    ChatMessage message, {
    required bool isGroup,
  }) {
    if (isGroup &&
        message.recipientSnapshots.isNotEmpty &&
        (message.deliveryStatus == MessageDeliveryStatus.deviceDelivered ||
            (message.deliveryStatus == MessageDeliveryStatus.relayAccepted &&
                message.deliveredDeviceCount > 0))) {
      final ratioText = groupDeliveryRatioLabel(
        deliveredDevices: message.deliveredDeviceCount,
        totalFrozenDevices: message.frozenRecipientCount,
      );
      return MessageStatusPresentation(
        label: ratioText,
        semanticsLabel: '群消息投递进度：$ratioText，点击查看每台成员设备状态',
        icon: Icons.devices_outlined,
        tone: message.deliveredDeviceCount > 0
            ? StatusTone.positive
            : StatusTone.neutral,
        tappableForDetail: true,
      );
    }

    switch (message.deliveryStatus) {
      case MessageDeliveryStatus.pending:
        return const MessageStatusPresentation(
          label: statusPending,
          semanticsLabel: '消息状态：待发送',
          icon: Icons.schedule_outlined,
          tone: StatusTone.neutral,
          tappableForDetail: true,
        );
      case MessageDeliveryStatus.relayAccepted:
        return MessageStatusPresentation(
          label: statusRelayAccepted,
          semanticsLabel: isGroup
              ? '群消息状态：已寄存，点击查看成员设备寄存详情'
              : '消息状态：已寄存，点击查看 7 天寄存期限与双驿站状态',
          icon: Icons.mark_email_read_outlined,
          tone: StatusTone.neutral,
          tappableForDetail: true,
        );
      case MessageDeliveryStatus.deviceDelivered:
        if (isGroup && message.recipientSnapshots.isNotEmpty) {
          final ratioText = groupDeliveryRatioLabel(
            deliveredDevices: message.deliveredDeviceCount,
            totalFrozenDevices: message.frozenRecipientCount,
          );
          return MessageStatusPresentation(
            label: ratioText,
            semanticsLabel: '群消息状态：$ratioText',
            icon: Icons.check_circle_outline,
            tone: StatusTone.positive,
            tappableForDetail: true,
          );
        }
        return const MessageStatusPresentation(
          label: statusDeviceDelivered,
          semanticsLabel: '消息状态：对方设备已收到',
          icon: Icons.check_circle_outline,
          tone: StatusTone.positive,
          tappableForDetail: true,
        );
      case MessageDeliveryStatus.temporarilyFailed:
        return const MessageStatusPresentation(
          label: statusTemporarilyFailed,
          semanticsLabel: '消息状态：暂未寄存，可重试或切换驿站',
          icon: Icons.warning_amber_rounded,
          tone: StatusTone.warning,
          tappableForDetail: true,
        );
      case MessageDeliveryStatus.expiredUnconfirmed:
        return const MessageStatusPresentation(
          label: statusExpiredUnconfirmed,
          semanticsLabel: '消息状态：未确认送达，点击查看原文并确认重发',
          icon: Icons.error_outline,
          tone: StatusTone.danger,
          tappableForDetail: true,
        );
      case MessageDeliveryStatus.storageFull:
        return const MessageStatusPresentation(
          label: statusStorageFull,
          semanticsLabel: '消息状态：空间不足，尚未保存，请释放空间后重试',
          icon: Icons.sd_storage_outlined,
          tone: StatusTone.danger,
          tappableForDetail: true,
        );
    }
  }

  /// 群成员设备单行状态文案（对齐 `weiyi-protocol::ReplicaDeliveryState`）。
  static String recipientDeviceStateLabel(RecipientDeviceState state) {
    switch (state) {
      case RecipientDeviceState.pendingRelay:
        return deviceStatePendingRelay;
      case RecipientDeviceState.relayAccepted:
        return deviceStateRelayAccepted;
      case RecipientDeviceState.deviceReceived:
        return deviceStateReceived;
      case RecipientDeviceState.retryableFailure:
        return statusTemporarilyFailed;
      case RecipientDeviceState.expiredUnconfirmed:
        return deviceStateExpired;
    }
  }

  /// 驿站单副本状态文案。
  static String replicaStateLabel(ReplicaAcceptanceState state) {
    switch (state) {
      case ReplicaAcceptanceState.pending:
        return '待寄存';
      case ReplicaAcceptanceState.accepted:
        return '已寄存';
      case ReplicaAcceptanceState.failed:
        return '暂未寄存';
      case ReplicaAcceptanceState.expired:
        return '已到期';
    }
  }

  /// 驿站健康状态文案。
  static String relayHealthLabel(RelayHealthStatus status) {
    switch (status) {
      case RelayHealthStatus.healthy:
        return '正常';
      case RelayHealthStatus.unreachable:
        return '不可达';
      case RelayHealthStatus.clockUntrusted:
        return '时钟异常';
      case RelayHealthStatus.quotaHighWatermark:
        return '容量高水位';
      case RelayHealthStatus.rateLimited:
        return '限流中';
      case RelayHealthStatus.unknown:
        return '未检测';
    }
  }

  /// 驿站同步状态文案。
  static String relaySyncLabel(RelaySyncState state) {
    switch (state) {
      case RelaySyncState.synced:
        return '已同步';
      case RelaySyncState.syncing:
        return '同步中';
      case RelaySyncState.retryPending:
        return '待重试';
      case RelaySyncState.idle:
        return '空闲';
    }
  }

  /// Android Keystore 保护级别说明。
  static String keystoreHardwareLevelLabel(KeystoreHardwareLevel level) {
    switch (level) {
      case KeystoreHardwareLevel.strongBox:
        return 'StrongBox 独立安全芯片';
      case KeystoreHardwareLevel.trustedEnvironment:
        return 'TEE 硬件可信执行环境';
      case KeystoreHardwareLevel.software:
        return '软件级 Keystore（设备无硬件安全模块）';
      case KeystoreHardwareLevel.unavailable:
        return '不可用（需开启设备安全锁屏）';
    }
  }

  /// 校验扫码/输入字符串是否为外部 URL（严禁打开外部链接）。
  static bool isDisallowedExternalUrl(String input) {
    final normalized = input.trim().toLowerCase();
    if (normalized.isEmpty) {
      return false;
    }
    return normalized.startsWith('http://') ||
        normalized.startsWith('https://') ||
        normalized.startsWith('ftp://') ||
        normalized.startsWith('mailto:') ||
        normalized.startsWith('tel:') ||
        normalized.startsWith('javascript:') ||
        normalized.startsWith('intent:');
  }

  /// 构造 TalkBack 无障碍消息朗读标签，确保清晰区分群名、发言人、正文与投递状态。
  static String buildMessageSemantics({
    required ChatMessage message,
    required bool isGroup,
    required String conversationTitle,
    required String timeText,
  }) {
    if (message.kind == MessageKind.systemEvent) {
      return isGroup
          ? '群聊 $conversationTitle 系统提示：${message.body}，$timeText'
          : '系统提示：${message.body}，$timeText';
    }
    final speaker = message.isOutgoing ? '我' : message.senderName;
    final prefix = isGroup ? '群聊 $conversationTitle，发言人 $speaker' : '发言人 $speaker';
    if (message.isOutgoing) {
      final status = describeMessageStatus(message, isGroup: isGroup);
      return '$prefix，内容：${message.body}，$timeText，${status.label}';
    }
    return '$prefix，内容：${message.body}，$timeText';
  }

  /// 格式化时间戳（列表项紧凑时间）。
  static String formatCompactTime(int epochMs, {DateTime? now}) {
    if (epochMs <= 0) {
      return '';
    }
    final current = now ?? DateTime.now();
    final dt = DateTime.fromMillisecondsSinceEpoch(epochMs);
    final today = DateTime(current.year, current.month, current.day);
    final date = DateTime(dt.year, dt.month, dt.day);
    final diffDays = today.difference(date).inDays;
    final hh = dt.hour.toString().padLeft(2, '0');
    final mm = dt.minute.toString().padLeft(2, '0');
    if (diffDays == 0) {
      return '$hh:$mm';
    }
    if (diffDays == 1) {
      return '昨天';
    }
    if (dt.year == current.year) {
      return '${dt.month}月${dt.day}日';
    }
    return '${dt.year}/${dt.month}/${dt.day}';
  }

  /// 格式化聊天页日期分组头。
  static String formatDateDivider(int epochMs, {DateTime? now}) {
    final current = now ?? DateTime.now();
    final dt = DateTime.fromMillisecondsSinceEpoch(epochMs);
    final today = DateTime(current.year, current.month, current.day);
    final date = DateTime(dt.year, dt.month, dt.day);
    final diffDays = today.difference(date).inDays;
    if (diffDays == 0) {
      return '今天';
    }
    if (diffDays == 1) {
      return '昨天';
    }
    return '${dt.year}年${dt.month}月${dt.day}日';
  }

  /// 格式化完整到期日期时间（仅用于点击“已寄存”详情页，绝不挂在每条气泡上）。
  static String formatFullDateTime(int epochMs) {
    final dt = DateTime.fromMillisecondsSinceEpoch(epochMs);
    final y = dt.year.toString();
    final m = dt.month.toString().padLeft(2, '0');
    final d = dt.day.toString().padLeft(2, '0');
    final hh = dt.hour.toString().padLeft(2, '0');
    final mm = dt.minute.toString().padLeft(2, '0');
    return '$y-$m-$d $hh:$mm';
  }
}
