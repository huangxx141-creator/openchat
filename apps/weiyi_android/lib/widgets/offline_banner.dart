import 'package:flutter/material.dart';

import '../models/status_copy.dart';
import '../theme/weiyi_theme.dart';

/// 断网时仅占顶部一行的状态条，绝不遮挡本地历史聊天记录。
class OfflineStatusBanner extends StatelessWidget {
  const OfflineStatusBanner({
    super.key,
    required this.isOffline,
  });

  final bool isOffline;

  @override
  Widget build(BuildContext context) {
    if (!isOffline) {
      return const SizedBox.shrink();
    }
    final colors = context.wyColors;
    return Semantics(
      liveRegion: true,
      label: WeiYiCopy.offlineBanner,
      child: Container(
        width: double.infinity,
        padding: const EdgeInsets.symmetric(
          horizontal: WeiYiSpacing.lg,
          vertical: WeiYiSpacing.sm,
        ),
        decoration: BoxDecoration(
          color: colors.warningSurface,
          border: Border(
            bottom: BorderSide(
              color: colors.divider,
              width: WeiYiSpacing.hairline,
            ),
          ),
        ),
        child: Row(
          children: <Widget>[
            Icon(
              Icons.cloud_off_outlined,
              size: 18,
              color: colors.warning,
            ),
            const SizedBox(width: WeiYiSpacing.sm),
            Expanded(
              child: Text(
                WeiYiCopy.offlineBanner,
                style: TextStyle(
                  fontSize: 14,
                  fontWeight: FontWeight.w500,
                  color: colors.warning,
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}
