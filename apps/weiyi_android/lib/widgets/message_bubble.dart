import 'package:flutter/material.dart';

import '../models/status_copy.dart';
import '../models/weiyi_models.dart';
import '../theme/weiyi_theme.dart';

/// 单聊与群聊气泡组件：
/// - 气泡最大宽度严格不超过可用宽度的 76%
/// - 群聊仅在他人消息上方显示发言人昵称，自己气泡不重复标名
/// - 状态同时配图标与精确中文文案，不单靠颜色，且不挂倒计时
/// - 自然换行长链接、长昵称与多行中文
class MessageBubble extends StatelessWidget {
  const MessageBubble({
    super.key,
    required this.message,
    required this.isGroup,
    required this.conversationTitle,
    this.highlighted = false,
    this.onTapStatus,
    this.onLongPress,
  });

  final ChatMessage message;
  final bool isGroup;
  final String conversationTitle;
  final bool highlighted;
  final VoidCallback? onTapStatus;
  final VoidCallback? onLongPress;

  Color _toneColor(WeiYiColors colors, StatusTone tone) {
    switch (tone) {
      case StatusTone.positive:
        return colors.primary;
      case StatusTone.warning:
        return colors.warning;
      case StatusTone.danger:
        return colors.danger;
      case StatusTone.neutral:
        return colors.textSecondary;
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;
    final timeText = WeiYiCopy.formatCompactTime(message.createdAtMs);

    if (message.kind == MessageKind.systemEvent) {
      return Semantics(
        label: WeiYiCopy.buildMessageSemantics(
          message: message,
          isGroup: isGroup,
          conversationTitle: conversationTitle,
          timeText: timeText,
        ),
        child: Padding(
          padding: const EdgeInsets.symmetric(
            horizontal: WeiYiSpacing.lg,
            vertical: WeiYiSpacing.sm,
          ),
          child: Center(
            child: Container(
              padding: const EdgeInsets.symmetric(
                horizontal: WeiYiSpacing.md,
                vertical: 6,
              ),
              decoration: BoxDecoration(
                color: colors.systemPillBackground,
                borderRadius: BorderRadius.circular(12),
              ),
              child: Text(
                message.body,
                textAlign: TextAlign.center,
                softWrap: true,
                style: TextStyle(
                  fontSize: 13,
                  color: colors.textSecondary,
                  height: 1.35,
                ),
              ),
            ),
          ),
        ),
      );
    }

    final isOutgoing = message.isOutgoing;
    final statusInfo = isOutgoing
        ? WeiYiCopy.describeMessageStatus(message, isGroup: isGroup)
        : null;

    final semanticsLabel = WeiYiCopy.buildMessageSemantics(
      message: message,
      isGroup: isGroup,
      conversationTitle: conversationTitle,
      timeText: timeText,
    );

    return LayoutBuilder(
      builder: (context, constraints) {
        final maxBubbleWidth =
            constraints.maxWidth * WeiYiSpacing.bubbleMaxWidthFactor;
        final bubbleBg = isOutgoing ? colors.selfBubble : colors.peerBubble;
        final bubbleBorder = highlighted
            ? Border.all(color: colors.primary, width: 1.5)
            : (isOutgoing
                ? null
                : Border.all(color: colors.peerBubbleBorder, width: 0.75));

        return Padding(
          padding: const EdgeInsets.symmetric(
            horizontal: WeiYiSpacing.md,
            vertical: WeiYiSpacing.xs,
          ),
          child: Column(
            crossAxisAlignment:
                isOutgoing ? CrossAxisAlignment.end : CrossAxisAlignment.start,
            children: <Widget>[
              // 群聊仅对他人发言显示昵称，自己气泡不重复标名
              if (isGroup && !isOutgoing)
                Padding(
                  padding: const EdgeInsets.only(
                    left: WeiYiSpacing.xs,
                    bottom: 4,
                  ),
                  child: ConstrainedBox(
                    constraints: BoxConstraints(maxWidth: maxBubbleWidth),
                    child: Text(
                      message.senderName,
                      softWrap: true,
                      style: TextStyle(
                        fontSize: 14,
                        fontWeight: FontWeight.w500,
                        color: colors.textSecondary,
                      ),
                    ),
                  ),
                ),
              Semantics(
                label: semanticsLabel,
                child: ConstrainedBox(
                  constraints: BoxConstraints(maxWidth: maxBubbleWidth),
                  child: Material(
                    color: bubbleBg,
                    shape: RoundedRectangleBorder(
                      borderRadius: BorderRadius.only(
                        topLeft: const Radius.circular(14),
                        topRight: const Radius.circular(14),
                        bottomLeft: Radius.circular(isOutgoing ? 14 : 4),
                        bottomRight: Radius.circular(isOutgoing ? 4 : 14),
                      ),
                      side: bubbleBorder?.top ?? BorderSide.none,
                    ),
                    child: InkWell(
                      onLongPress: onLongPress,
                      borderRadius: BorderRadius.circular(14),
                      child: Padding(
                        padding: const EdgeInsets.symmetric(
                          horizontal: WeiYiSpacing.md,
                          vertical: 10,
                        ),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: <Widget>[
                            Text(
                              message.body,
                              softWrap: true,
                              style: TextStyle(
                                fontSize: 16,
                                height: 1.45,
                                color: colors.textPrimary,
                              ),
                            ),
                            const SizedBox(height: 4),
                            Align(
                              alignment: Alignment.centerRight,
                              child: Text(
                                timeText,
                                style: TextStyle(
                                  fontSize: 12,
                                  color: isOutgoing
                                      ? colors.textOnSelfBubbleSecondary
                                      : colors.textSecondary,
                                ),
                              ),
                            ),
                          ],
                        ),
                      ),
                    ),
                  ),
                ),
              ),
              if (statusInfo != null)
                Padding(
                  padding: const EdgeInsets.only(top: 2),
                  child: Semantics(
                    button: statusInfo.tappableForDetail,
                    label: statusInfo.semanticsLabel,
                    child: InkWell(
                      onTap: statusInfo.tappableForDetail ? onTapStatus : null,
                      borderRadius: BorderRadius.circular(8),
                      child: ConstrainedBox(
                        constraints: const BoxConstraints(
                          minHeight: WeiYiSpacing.minTouchTarget,
                          minWidth: WeiYiSpacing.minTouchTarget,
                        ),
                        child: Padding(
                          padding: const EdgeInsets.symmetric(
                            horizontal: WeiYiSpacing.sm,
                            vertical: WeiYiSpacing.xs,
                          ),
                          child: Row(
                            mainAxisSize: MainAxisSize.min,
                            children: <Widget>[
                              Icon(
                                statusInfo.icon,
                                size: 15,
                                color: _toneColor(colors, statusInfo.tone),
                              ),
                              const SizedBox(width: 4),
                              Flexible(
                                child: Text(
                                  statusInfo.label,
                                  softWrap: true,
                                  style: TextStyle(
                                    fontSize: 13,
                                    fontWeight: FontWeight.w500,
                                    color: _toneColor(colors, statusInfo.tone),
                                  ),
                                ),
                              ),
                            ],
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
            ],
          ),
        );
      },
    );
  }
}
