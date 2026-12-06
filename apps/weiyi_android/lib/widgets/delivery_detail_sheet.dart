import 'package:flutter/material.dart';

import '../models/status_copy.dart';
import '../models/weiyi_models.dart';
import '../theme/weiyi_theme.dart';

/// 单聊与群聊消息投递详情底部抽屉。
///
/// - 单聊：展示 7 天寄存截止时间（不挂在气泡上）与双驿站副本状态，
///   并提供按状态精确匹配的动作（取消发送 / 重试 / 切换驿站 / 重新发送为新消息）。
/// - 群聊：展示发送时冻结的成员设备列表（逐台展示“待寄存 / 已寄存 / 设备已收到 / 到期未确认”）。
class DeliveryDetailSheet extends StatelessWidget {
  const DeliveryDetailSheet({
    super.key,
    required this.message,
    required this.isGroup,
    this.onCancelPending,
    this.onRetry,
    this.onSwitchRelay,
    this.onResendExpiredAsNew,
  });

  final ChatMessage message;
  final bool isGroup;
  final VoidCallback? onCancelPending;
  final VoidCallback? onRetry;
  final VoidCallback? onSwitchRelay;
  final VoidCallback? onResendExpiredAsNew;

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;
    final statusInfo = WeiYiCopy.describeMessageStatus(
      message,
      isGroup: isGroup,
    );

    return SafeArea(
      child: SingleChildScrollView(
        padding: const EdgeInsets.fromLTRB(
          WeiYiSpacing.lg,
          WeiYiSpacing.md,
          WeiYiSpacing.lg,
          WeiYiSpacing.xl,
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            Center(
              child: Container(
                width: 36,
                height: 4,
                decoration: BoxDecoration(
                  color: colors.divider,
                  borderRadius: BorderRadius.circular(2),
                ),
              ),
            ),
            const SizedBox(height: WeiYiSpacing.md),
            Row(
              children: <Widget>[
                Icon(statusInfo.icon, color: colors.primary, size: 22),
                const SizedBox(width: WeiYiSpacing.sm),
                Expanded(
                  child: Text(
                    isGroup ? '群消息投递详情' : '消息投递详情',
                    style: Theme.of(context).textTheme.titleLarge,
                  ),
                ),
              ],
            ),
            const SizedBox(height: WeiYiSpacing.sm),
            Text(
              '当前状态：${statusInfo.label}',
              style: TextStyle(
                fontSize: 16,
                fontWeight: FontWeight.w600,
                color: colors.textPrimary,
              ),
            ),
            if (message.expiresAtMs != null && message.expiresAtMs! > 0) ...<Widget>[
              const SizedBox(height: WeiYiSpacing.xs),
              Text(
                '驿站寄存期限（固定 $kWeiYiRelayRetentionDays 天）：截止至 ${WeiYiCopy.formatFullDateTime(message.expiresAtMs!)}',
                style: Theme.of(context).textTheme.bodyMedium,
              ),
            ],
            if (message.errorReason != null &&
                message.errorReason!.trim().isNotEmpty) ...<Widget>[
              const SizedBox(height: WeiYiSpacing.sm),
              Container(
                width: double.infinity,
                padding: const EdgeInsets.all(WeiYiSpacing.md),
                decoration: BoxDecoration(
                  color: colors.warningSurface,
                  borderRadius: BorderRadius.circular(8),
                ),
                child: Text(
                  message.errorReason!,
                  style: TextStyle(fontSize: 14, color: colors.warning),
                ),
              ),
            ],

            // 过期未确认时展示原文供用户核对后再确认重发为新消息
            if (message.deliveryStatus ==
                MessageDeliveryStatus.expiredUnconfirmed) ...<Widget>[
              const SizedBox(height: WeiYiSpacing.md),
              Text(
                '原消息内容',
                style: Theme.of(context).textTheme.labelMedium,
              ),
              const SizedBox(height: WeiYiSpacing.xs),
              Container(
                width: double.infinity,
                padding: const EdgeInsets.all(WeiYiSpacing.md),
                decoration: BoxDecoration(
                  color: colors.surfaceSubtle,
                  borderRadius: BorderRadius.circular(8),
                  border: Border.all(color: colors.divider),
                ),
                child: Text(
                  message.body,
                  style: Theme.of(context).textTheme.bodyLarge,
                ),
              ),
            ],

            // 群聊按发送时冻结成员设备列表展示
            if (isGroup && message.recipientSnapshots.isNotEmpty) ...<Widget>[
              const SizedBox(height: WeiYiSpacing.lg),
              Text(
                '成员设备状态（${WeiYiCopy.groupDeliveryRatioLabel(deliveredDevices: message.deliveredDeviceCount, totalFrozenDevices: message.frozenRecipientCount)}）',
                style: Theme.of(context).textTheme.titleMedium,
              ),
              const SizedBox(height: WeiYiSpacing.xs),
              Text(
                '按发送时的群成员版本冻结统计，后续进退群不会改写此记录。',
                style: Theme.of(context).textTheme.bodyMedium,
              ),
              const SizedBox(height: WeiYiSpacing.sm),
              ...message.recipientSnapshots.map(
                (snap) => _DeviceSnapshotRow(snapshot: snap),
              ),
            ],

            // 单聊双驿站副本状态
            if (!isGroup && message.replicas.isNotEmpty) ...<Widget>[
              const SizedBox(height: WeiYiSpacing.lg),
              Text(
                '驿站寄存副本状态',
                style: Theme.of(context).textTheme.titleMedium,
              ),
              const SizedBox(height: WeiYiSpacing.sm),
              ...message.replicas.map((r) => _ReplicaRow(replica: r)),
            ],

            if (message.deliveryStatus ==
                MessageDeliveryStatus.storageFull) ...<Widget>[
              const SizedBox(height: WeiYiSpacing.md),
              Container(
                width: double.infinity,
                padding: const EdgeInsets.all(WeiYiSpacing.md),
                decoration: BoxDecoration(
                  color: colors.dangerSurface,
                  borderRadius: BorderRadius.circular(8),
                ),
                child: Text(
                  '本机可用存储空间不足，消息尚未加密写入数据库。请清理手机存储空间后重新发送。',
                  style: TextStyle(fontSize: 14, color: colors.danger),
                ),
              ),
            ],

            const SizedBox(height: WeiYiSpacing.lg),
            _buildActionButtons(context),
          ],
        ),
      ),
    );
  }

  Widget _buildActionButtons(BuildContext context) {
    final actions = <Widget>[];

    if (message.deliveryStatus == MessageDeliveryStatus.pending &&
        message.canCancelBeforeSend &&
        onCancelPending != null) {
      actions.add(
        OutlinedButton(
          onPressed: () {
            Navigator.of(context).pop();
            onCancelPending!();
          },
          child: const Text('取消发送'),
        ),
      );
    }

    if (message.deliveryStatus == MessageDeliveryStatus.temporarilyFailed) {
      if (onRetry != null) {
        actions.add(
          FilledButton(
            onPressed: () {
              Navigator.of(context).pop();
              onRetry!();
            },
            child: const Text('重试发送'),
          ),
        );
      }
      if (onSwitchRelay != null) {
        actions.add(
          OutlinedButton(
            onPressed: () {
              Navigator.of(context).pop();
              onSwitchRelay!();
            },
            child: const Text('换站管理'),
          ),
        );
      }
    }

    if (message.deliveryStatus == MessageDeliveryStatus.expiredUnconfirmed &&
        onResendExpiredAsNew != null) {
      actions.add(
        FilledButton(
          onPressed: () {
            Navigator.of(context).pop();
            onResendExpiredAsNew!();
          },
          child: const Text('确认重新发送为新消息'),
        ),
      );
    }

    if (message.deliveryStatus == MessageDeliveryStatus.storageFull &&
        onRetry != null) {
      actions.add(
        FilledButton(
          onPressed: () {
            Navigator.of(context).pop();
            onRetry!();
          },
          child: const Text('已释放空间，重试'),
        ),
      );
    }

    if (actions.isEmpty) {
      return SizedBox(
        width: double.infinity,
        child: OutlinedButton(
          onPressed: () => Navigator.of(context).pop(),
          child: const Text('关闭'),
        ),
      );
    }

    return Wrap(
      spacing: WeiYiSpacing.sm,
      runSpacing: WeiYiSpacing.sm,
      children: actions,
    );
  }
}

class _ReplicaRow extends StatelessWidget {
  const _ReplicaRow({required this.replica});

  final ReplicaStatusItem replica;

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;
    final stateText = WeiYiCopy.replicaStateLabel(replica.state);
    final color = switch (replica.state) {
      ReplicaAcceptanceState.accepted => colors.primary,
      ReplicaAcceptanceState.failed => colors.warning,
      ReplicaAcceptanceState.expired => colors.danger,
      ReplicaAcceptanceState.pending => colors.textSecondary,
    };

    return Container(
      padding: const EdgeInsets.symmetric(vertical: WeiYiSpacing.sm),
      decoration: BoxDecoration(
        border: Border(
          bottom: BorderSide(color: colors.divider, width: WeiYiSpacing.hairline),
        ),
      ),
      child: Row(
        children: <Widget>[
          Expanded(
            child: Text(
              replica.relayLabel,
              style: Theme.of(context).textTheme.bodyLarge,
            ),
          ),
          const SizedBox(width: WeiYiSpacing.sm),
          Text(
            stateText,
            style: TextStyle(
              fontSize: 14,
              fontWeight: FontWeight.w600,
              color: color,
            ),
          ),
        ],
      ),
    );
  }
}

class _DeviceSnapshotRow extends StatelessWidget {
  const _DeviceSnapshotRow({required this.snapshot});

  final RecipientDeviceSnapshot snapshot;

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;
    final label = WeiYiCopy.recipientDeviceStateLabel(snapshot.state);
    final color = switch (snapshot.state) {
      RecipientDeviceState.deviceReceived => colors.primary,
      RecipientDeviceState.relayAccepted => colors.textPrimary,
      RecipientDeviceState.pendingRelay => colors.textSecondary,
      RecipientDeviceState.retryableFailure => colors.warning,
      RecipientDeviceState.expiredUnconfirmed => colors.danger,
    };
    final icon = switch (snapshot.state) {
      RecipientDeviceState.deviceReceived => Icons.check_circle_outline,
      RecipientDeviceState.relayAccepted => Icons.mark_email_read_outlined,
      RecipientDeviceState.pendingRelay => Icons.schedule_outlined,
      RecipientDeviceState.retryableFailure => Icons.warning_amber_rounded,
      RecipientDeviceState.expiredUnconfirmed => Icons.error_outline,
    };

    return Semantics(
      label: '${snapshot.memberNickname}：$label',
      child: Container(
        padding: const EdgeInsets.symmetric(vertical: WeiYiSpacing.sm),
        decoration: BoxDecoration(
          border: Border(
            bottom: BorderSide(
              color: colors.divider,
              width: WeiYiSpacing.hairline,
            ),
          ),
        ),
        child: Row(
          children: <Widget>[
            Expanded(
              child: Text(
                snapshot.memberNickname,
                softWrap: true,
                style: Theme.of(context).textTheme.bodyLarge,
              ),
            ),
            const SizedBox(width: WeiYiSpacing.sm),
            Icon(icon, size: 16, color: color),
            const SizedBox(width: 4),
            Text(
              label,
              style: TextStyle(
                fontSize: 14,
                fontWeight: FontWeight.w500,
                color: color,
              ),
            ),
          ],
        ),
      ),
    );
  }
}
