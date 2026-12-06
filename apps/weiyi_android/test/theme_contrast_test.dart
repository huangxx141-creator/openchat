import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:weiyi_android/theme/weiyi_theme.dart';

void main() {
  group('OpenChat 亮暗主题配色与 WCAG 2.2 对比度常量校验', () {
    test('亮色主题精确匹配视觉基线色值', () {
      const light = WeiYiColors.light;
      expect(light.background, const Color(0xFFF7F8F7)); // 雾白
      expect(light.textPrimary, const Color(0xFF18201E)); // 正文墨色
      expect(light.primary, const Color(0xFF17675E)); // 主操作深青
      expect(light.selfBubble, const Color(0xFFDCF0E9)); // 自己气泡浅薄荷
      expect(light.peerBubble, const Color(0xFFFFFFFF)); // 对方气泡纯白
      expect(light.warning, const Color(0xFFB45309)); // 警示深琥珀
      expect(light.danger, const Color(0xFFB91C1C)); // 砖红
    });

    test('亮色主题全部文字与背景组合满足 WCAG 2.2 AA (>= 4.5:1)', () {
      const c = WeiYiColors.light;
      final pairs = <(String, Color, Color)>[
        ('正文/背景', c.textPrimary, c.background),
        ('正文/表面', c.textPrimary, c.surface),
        ('正文/自己气泡', c.textPrimary, c.selfBubble),
        ('正文/对方气泡', c.textPrimary, c.peerBubble),
        ('次要文字/背景', c.textSecondary, c.background),
        ('次要文字/表面', c.textSecondary, c.surface),
        ('次要文字/自己气泡', c.textOnSelfBubbleSecondary, c.selfBubble),
        ('主按钮文字/主色', c.onPrimary, c.primary),
        ('主色/背景', c.primary, c.background),
        ('警示琥珀/背景', c.warning, c.background),
        ('警示琥珀/警示底面', c.warning, c.warningSurface),
        ('砖红/背景', c.danger, c.background),
        ('砖红/危险底面', c.danger, c.dangerSurface),
      ];

      for (final (label, fg, bg) in pairs) {
        final ratio = WeiYiColors.contrastRatio(fg, bg);
        expect(
          ratio,
          greaterThanOrEqualTo(4.5),
          reason: '亮色组合「$label」对比度为 ${ratio.toStringAsFixed(2)}:1，低于 4.5:1',
        );
      }
    });

    test('深色主题采用独立调色且全部组合满足 WCAG 2.2 AA (>= 4.5:1)', () {
      const c = WeiYiColors.dark;
      expect(c.background, isNot(equals(WeiYiColors.light.background)));
      expect(c.selfBubble, isNot(equals(WeiYiColors.light.selfBubble)));

      final pairs = <(String, Color, Color)>[
        ('深色正文/深墨背景', c.textPrimary, c.background),
        ('深色正文/深墨表面', c.textPrimary, c.surface),
        ('深色正文/深薄荷气泡', c.textPrimary, c.selfBubble),
        ('深色正文/深灰气泡', c.textPrimary, c.peerBubble),
        ('深色次要/深墨背景', c.textSecondary, c.background),
        ('深色次要/深墨表面', c.textSecondary, c.surface),
        ('深色次要/深薄荷气泡', c.textOnSelfBubbleSecondary, c.selfBubble),
        ('深色主按钮文字/主青', c.onPrimary, c.primary),
        ('深色主青/深墨背景', c.primary, c.background),
        ('深色警示/深墨背景', c.warning, c.background),
        ('深色警示/警示底面', c.warning, c.warningSurface),
        ('深色危险/深墨背景', c.danger, c.background),
        ('深色危险/危险底面', c.danger, c.dangerSurface),
      ];

      for (final (label, fg, bg) in pairs) {
        final ratio = WeiYiColors.contrastRatio(fg, bg);
        expect(
          ratio,
          greaterThanOrEqualTo(4.5),
          reason: '深色组合「$label」对比度为 ${ratio.toStringAsFixed(2)}:1，低于 4.5:1',
        );
      }
    });

    test('字号基线符合 16sp 正文、20sp 标题、14sp 次要文字及 48dp 触控区', () {
      final theme = WeiYiTheme.light();
      expect(theme.textTheme.bodyLarge?.fontSize, 16);
      expect(theme.textTheme.titleLarge?.fontSize, 20);
      expect(theme.textTheme.bodyMedium?.fontSize, 14);
      expect(WeiYiSpacing.minTouchTarget, greaterThanOrEqualTo(48));
      expect(WeiYiSpacing.avatarSize, 44);
      expect(WeiYiSpacing.bubbleMaxWidthFactor, closeTo(0.76, 0.001));
    });
  });
}
