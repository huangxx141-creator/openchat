import 'package:flutter/material.dart';
import 'package:qr_flutter/qr_flutter.dart';

import '../theme/weiyi_theme.dart';

/// 邀请二维码展示与安全指纹可核对区块。
class InviteQrCard extends StatelessWidget {
  const InviteQrCard({
    super.key,
    required this.token,
    required this.safetyFingerprint,
    required this.relaySummary,
    this.expiresLabel,
  });

  final String token;
  final String safetyFingerprint;
  final List<String> relaySummary;
  final String? expiresLabel;

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;
    return Container(
      width: double.infinity,
      padding: const EdgeInsets.all(WeiYiSpacing.lg),
      decoration: BoxDecoration(
        color: colors.surface,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: colors.divider),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.center,
        children: <Widget>[
          // 二维码始终使用高对比纯白底深色码点以保证线下弱光扫描成功率
          Container(
            padding: const EdgeInsets.all(WeiYiSpacing.md),
            decoration: BoxDecoration(
              color: const Color(0xFFFFFFFF),
              borderRadius: BorderRadius.circular(8),
              border: Border.all(color: colors.divider),
            ),
            child: QrImageView(
              data: token,
              version: QrVersions.auto,
              size: 200,
              backgroundColor: const Color(0xFFFFFFFF),
              eyeStyle: const QrEyeStyle(
                eyeShape: QrEyeShape.square,
                color: Color(0xFF18201E),
              ),
              dataModuleStyle: const QrDataModuleStyle(
                dataModuleShape: QrDataModuleShape.square,
                color: Color(0xFF18201E),
              ),
              semanticsLabel: 'OpenChat 单次使用好友邀请二维码',
            ),
          ),
          if (expiresLabel != null) ...<Widget>[
            const SizedBox(height: WeiYiSpacing.md),
            Text(
              expiresLabel!,
              textAlign: TextAlign.center,
              style: Theme.of(context).textTheme.bodyMedium,
            ),
          ],
          const SizedBox(height: WeiYiSpacing.lg),
          SafetyFingerprintBox(
            title: '本机安全指纹（请当面或语音核对）',
            fingerprint: safetyFingerprint,
          ),
          if (relaySummary.isNotEmpty) ...<Widget>[
            const SizedBox(height: WeiYiSpacing.md),
            Align(
              alignment: Alignment.centerLeft,
              child: Text(
                '收件驿站摘要',
                style: Theme.of(context).textTheme.labelMedium,
              ),
            ),
            const SizedBox(height: WeiYiSpacing.xs),
            ...relaySummary.map(
              (url) => Align(
                alignment: Alignment.centerLeft,
                child: Padding(
                  padding: const EdgeInsets.only(bottom: 2),
                  child: Text(
                    url,
                    softWrap: true,
                    style: Theme.of(context).textTheme.bodyMedium,
                  ),
                ),
              ),
            ),
          ],
        ],
      ),
    );
  }
}

/// 等宽排版的安全指纹展示块，确保 200% 字体缩放下自动换行且易于逐段朗读核对。
class SafetyFingerprintBox extends StatelessWidget {
  const SafetyFingerprintBox({
    super.key,
    required this.title,
    required this.fingerprint,
  });

  final String title;
  final String fingerprint;

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;
    return Semantics(
      label: '$title：$fingerprint',
      child: Container(
        width: double.infinity,
        padding: const EdgeInsets.all(WeiYiSpacing.md),
        decoration: BoxDecoration(
          color: colors.surfaceSubtle,
          borderRadius: BorderRadius.circular(8),
          border: Border.all(color: colors.divider),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            Text(
              title,
              style: Theme.of(context).textTheme.labelMedium,
            ),
            const SizedBox(height: WeiYiSpacing.xs),
            SelectableText(
              fingerprint.isEmpty ? '尚未生成' : fingerprint,
              style: TextStyle(
                fontFamily: 'monospace',
                fontSize: 15,
                height: 1.5,
                fontWeight: FontWeight.w600,
                color: colors.textPrimary,
              ),
            ),
          ],
        ),
      ),
    );
  }
}
