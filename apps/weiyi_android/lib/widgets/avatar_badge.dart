import 'package:flutter/material.dart';

import '../theme/weiyi_theme.dart';

/// 44dp 会话/联系人头像组件（单聊展示首字，群聊展示克制的群标，满足无障碍语义）。
class AvatarBadge extends StatelessWidget {
  const AvatarBadge({
    super.key,
    required this.label,
    this.isGroup = false,
    this.size = WeiYiSpacing.avatarSize,
  });

  final String label;
  final bool isGroup;
  final double size;

  String _initialChar() {
    final trimmed = label.trim();
    if (trimmed.isEmpty) {
      return isGroup ? '群' : '微';
    }
    return trimmed.characters.first.toUpperCase();
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;
    final bg = isGroup ? colors.selfBubble : colors.surfaceSubtle;
    final fg = isGroup ? colors.primary : colors.textPrimary;

    return ExcludeSemantics(
      child: Container(
        width: size,
        height: size,
        decoration: BoxDecoration(
          color: bg,
          borderRadius: BorderRadius.circular(isGroup ? 10 : size / 2),
          border: Border.all(color: colors.divider, width: 0.75),
        ),
        alignment: Alignment.center,
        child: isGroup
            ? Icon(
                Icons.groups_outlined,
                size: size * 0.52,
                color: fg,
              )
            : Text(
                _initialChar(),
                maxLines: 1,
                textScaler: TextScaler.noScaling,
                style: TextStyle(
                  fontSize: size * 0.40,
                  fontWeight: FontWeight.w600,
                  color: fg,
                ),
              ),
      ),
    );
  }
}
