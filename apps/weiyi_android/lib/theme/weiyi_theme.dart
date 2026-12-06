import 'dart:math' as math;

import 'package:flutter/material.dart';

/// OpenChat（WeiYi）间距与尺寸常量（4/8dp 网格基数）。
abstract final class WeiYiSpacing {
  static const double xs = 4.0;
  static const double sm = 8.0;
  static const double md = 12.0;
  static const double lg = 16.0;
  static const double xl = 24.0;
  static const double xxl = 32.0;

  /// 会话列表最小行高（允许 200% 系统字体缩放时纵向自然撑开，不裁切）。
  static const double conversationRowMinHeight = 72.0;

  /// 头像统一直径。
  static const double avatarSize = 44.0;

  /// 气泡最大宽度占屏宽比例（76%）。
  static const double bubbleMaxWidthFactor = 0.76;

  /// 主要触控目标最小尺寸（无障碍 ≥ 48dp）。
  static const double minTouchTarget = 48.0;

  /// 细分隔线厚度。
  static const double hairline = 0.75;
}

/// OpenChat（WeiYi）亮色与深色独立调色板。
///
/// 亮色严格遵循任务书基线色值；深色采用独立低眩光深墨方案，
/// 所有文本与背景组合均满足 WCAG 2.2 AA（≥ 4.5:1）对比度要求。
@immutable
class WeiYiColors extends ThemeExtension<WeiYiColors> {
  const WeiYiColors({
    required this.background,
    required this.surface,
    required this.surfaceSubtle,
    required this.textPrimary,
    required this.textSecondary,
    required this.textOnSelfBubbleSecondary,
    required this.primary,
    required this.onPrimary,
    required this.selfBubble,
    required this.peerBubble,
    required this.peerBubbleBorder,
    required this.divider,
    required this.warning,
    required this.warningSurface,
    required this.danger,
    required this.dangerSurface,
    required this.systemPillBackground,
    required this.disabledSurface,
  });

  /// 亮色规范基线配色。
  static const Color lightBackgroundHex = Color(0xFFF7F8F7); // 雾白 #F7F8F7
  static const Color lightBodyInkHex = Color(0xFF18201E); // 正文墨色 #18201E
  static const Color lightPrimaryTealHex = Color(0xFF17675E); // 主操作深青 #17675E
  static const Color lightSelfBubbleHex = Color(0xFFDCF0E9); // 自己气泡浅薄荷 #DCF0E9
  static const Color lightPeerBubbleHex = Color(0xFFFFFFFF); // 对方气泡纯白 #FFFFFF
  static const Color lightWarningAmberHex = Color(0xFFB45309); // 警示深琥珀 #B45309
  static const Color lightDangerRedHex = Color(0xFFB91C1C); // 砖红 #B91C1C

  static const WeiYiColors light = WeiYiColors(
    background: lightBackgroundHex,
    surface: Color(0xFFFFFFFF),
    surfaceSubtle: Color(0xFFEEF1F0),
    textPrimary: lightBodyInkHex,
    textSecondary: Color(0xFF4B5955),
    textOnSelfBubbleSecondary: Color(0xFF3E524C),
    primary: lightPrimaryTealHex,
    onPrimary: Color(0xFFFFFFFF),
    selfBubble: lightSelfBubbleHex,
    peerBubble: lightPeerBubbleHex,
    peerBubbleBorder: Color(0xFFE1E7E4),
    divider: Color(0xFFE3E7E5),
    warning: lightWarningAmberHex,
    warningSurface: Color(0xFFFEF8EE),
    danger: lightDangerRedHex,
    dangerSurface: Color(0xFFFDF2F2),
    systemPillBackground: Color(0xFFEAEFED),
    disabledSurface: Color(0xFFE9ECEB),
  );

  /// 深色独立调色板（非反色，确保正文、次要文字与警示色均 ≥ 4.5:1）。
  static const WeiYiColors dark = WeiYiColors(
    background: Color(0xFF111615),
    surface: Color(0xFF18201E),
    surfaceSubtle: Color(0xFF202A28),
    textPrimary: Color(0xFFEDF2F0),
    textSecondary: Color(0xFFA3B4AF),
    textOnSelfBubbleSecondary: Color(0xFFA6C5BE),
    primary: Color(0xFF4BB8AA),
    onPrimary: Color(0xFF0A1C1A),
    selfBubble: Color(0xFF173D37),
    peerBubble: Color(0xFF202A28),
    peerBubbleBorder: Color(0xFF2E3B38),
    divider: Color(0xFF26312E),
    warning: Color(0xFFF5B041),
    warningSurface: Color(0xFF2B2112),
    danger: Color(0xFFF28482),
    dangerSurface: Color(0xFF2C1617),
    systemPillBackground: Color(0xFF1E2926),
    disabledSurface: Color(0xFF1B2321),
  );

  final Color background;
  final Color surface;
  final Color surfaceSubtle;
  final Color textPrimary;
  final Color textSecondary;
  final Color textOnSelfBubbleSecondary;
  final Color primary;
  final Color onPrimary;
  final Color selfBubble;
  final Color peerBubble;
  final Color peerBubbleBorder;
  final Color divider;
  final Color warning;
  final Color warningSurface;
  final Color danger;
  final Color dangerSurface;
  final Color systemPillBackground;
  final Color disabledSurface;

  /// 计算 WCAG 2.2 相对亮度对比度（供单测与主题校验使用）。
  static double contrastRatio(Color foreground, Color background) {
    final l1 = _relativeLuminance(foreground);
    final l2 = _relativeLuminance(background);
    final lighter = math.max(l1, l2);
    final darker = math.min(l1, l2);
    return (lighter + 0.05) / (darker + 0.05);
  }

  static double _relativeLuminance(Color color) {
    double linearize(double channel) {
      if (channel <= 0.03928) {
        return channel / 12.92;
      }
      return math.pow((channel + 0.055) / 1.055, 2.4).toDouble();
    }

    final r = linearize(color.red / 255.0);
    final g = linearize(color.green / 255.0);
    final b = linearize(color.blue / 255.0);
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  }

  @override
  WeiYiColors copyWith({
    Color? background,
    Color? surface,
    Color? surfaceSubtle,
    Color? textPrimary,
    Color? textSecondary,
    Color? textOnSelfBubbleSecondary,
    Color? primary,
    Color? onPrimary,
    Color? selfBubble,
    Color? peerBubble,
    Color? peerBubbleBorder,
    Color? divider,
    Color? warning,
    Color? warningSurface,
    Color? danger,
    Color? dangerSurface,
    Color? systemPillBackground,
    Color? disabledSurface,
  }) {
    return WeiYiColors(
      background: background ?? this.background,
      surface: surface ?? this.surface,
      surfaceSubtle: surfaceSubtle ?? this.surfaceSubtle,
      textPrimary: textPrimary ?? this.textPrimary,
      textSecondary: textSecondary ?? this.textSecondary,
      textOnSelfBubbleSecondary:
          textOnSelfBubbleSecondary ?? this.textOnSelfBubbleSecondary,
      primary: primary ?? this.primary,
      onPrimary: onPrimary ?? this.onPrimary,
      selfBubble: selfBubble ?? this.selfBubble,
      peerBubble: peerBubble ?? this.peerBubble,
      peerBubbleBorder: peerBubbleBorder ?? this.peerBubbleBorder,
      divider: divider ?? this.divider,
      warning: warning ?? this.warning,
      warningSurface: warningSurface ?? this.warningSurface,
      danger: danger ?? this.danger,
      dangerSurface: dangerSurface ?? this.dangerSurface,
      systemPillBackground: systemPillBackground ?? this.systemPillBackground,
      disabledSurface: disabledSurface ?? this.disabledSurface,
    );
  }

  @override
  WeiYiColors lerp(ThemeExtension<WeiYiColors>? other, double t) {
    if (other is! WeiYiColors) {
      return this;
    }
    return WeiYiColors(
      background: Color.lerp(background, other.background, t)!,
      surface: Color.lerp(surface, other.surface, t)!,
      surfaceSubtle: Color.lerp(surfaceSubtle, other.surfaceSubtle, t)!,
      textPrimary: Color.lerp(textPrimary, other.textPrimary, t)!,
      textSecondary: Color.lerp(textSecondary, other.textSecondary, t)!,
      textOnSelfBubbleSecondary: Color.lerp(
        textOnSelfBubbleSecondary,
        other.textOnSelfBubbleSecondary,
        t,
      )!,
      primary: Color.lerp(primary, other.primary, t)!,
      onPrimary: Color.lerp(onPrimary, other.onPrimary, t)!,
      selfBubble: Color.lerp(selfBubble, other.selfBubble, t)!,
      peerBubble: Color.lerp(peerBubble, other.peerBubble, t)!,
      peerBubbleBorder:
          Color.lerp(peerBubbleBorder, other.peerBubbleBorder, t)!,
      divider: Color.lerp(divider, other.divider, t)!,
      warning: Color.lerp(warning, other.warning, t)!,
      warningSurface: Color.lerp(warningSurface, other.warningSurface, t)!,
      danger: Color.lerp(danger, other.danger, t)!,
      dangerSurface: Color.lerp(dangerSurface, other.dangerSurface, t)!,
      systemPillBackground:
          Color.lerp(systemPillBackground, other.systemPillBackground, t)!,
      disabledSurface: Color.lerp(disabledSurface, other.disabledSurface, t)!,
    );
  }
}

/// 便捷获取当前上下文中的 OpenChat 配色扩展。
extension WeiYiThemeContext on BuildContext {
  WeiYiColors get wyColors {
    final ext = Theme.of(this).extension<WeiYiColors>();
    return ext ??
        (Theme.of(this).brightness == Brightness.dark
            ? WeiYiColors.dark
            : WeiYiColors.light);
  }

  /// 系统“减少动态效果”开启时返回零时长，否则返回克制的过渡时长。
  Duration wyMotionDuration([
    Duration normal = const Duration(milliseconds: 180),
  ]) {
    return MediaQuery.disableAnimationsOf(this) ? Duration.zero : normal;
  }
}

/// 构造 OpenChat 亮色与深色 ThemeData（正文 16sp、标题 20sp、次要 14sp，细分隔线，不堆叠浮动卡片）。
abstract final class WeiYiTheme {
  static ThemeData light() => _build(Brightness.light, WeiYiColors.light);

  static ThemeData dark() => _build(Brightness.dark, WeiYiColors.dark);

  static ThemeData _build(Brightness brightness, WeiYiColors colors) {
    final colorScheme = ColorScheme(
      brightness: brightness,
      primary: colors.primary,
      onPrimary: colors.onPrimary,
      secondary: colors.primary,
      onSecondary: colors.onPrimary,
      error: colors.danger,
      onError: brightness == Brightness.dark
          ? const Color(0xFF1A0909)
          : const Color(0xFFFFFFFF),
      surface: colors.surface,
      onSurface: colors.textPrimary,
      surfaceContainerHighest: colors.surfaceSubtle,
      outline: colors.divider,
    );

    final textTheme = TextTheme(
      titleLarge: TextStyle(
        fontSize: 20,
        fontWeight: FontWeight.w600,
        height: 1.3,
        color: colors.textPrimary,
      ),
      titleMedium: TextStyle(
        fontSize: 17,
        fontWeight: FontWeight.w600,
        height: 1.35,
        color: colors.textPrimary,
      ),
      bodyLarge: TextStyle(
        fontSize: 16,
        fontWeight: FontWeight.w400,
        height: 1.45,
        color: colors.textPrimary,
      ),
      bodyMedium: TextStyle(
        fontSize: 14,
        fontWeight: FontWeight.w400,
        height: 1.4,
        color: colors.textSecondary,
      ),
      labelLarge: TextStyle(
        fontSize: 16,
        fontWeight: FontWeight.w600,
        height: 1.25,
        color: colors.textPrimary,
      ),
      labelMedium: TextStyle(
        fontSize: 14,
        fontWeight: FontWeight.w500,
        height: 1.3,
        color: colors.textSecondary,
      ),
    );

    return ThemeData(
      useMaterial3: true,
      brightness: brightness,
      colorScheme: colorScheme,
      scaffoldBackgroundColor: colors.background,
      canvasColor: colors.surface,
      dividerColor: colors.divider,
      textTheme: textTheme,
      extensions: <ThemeExtension<dynamic>>[colors],
      appBarTheme: AppBarTheme(
        backgroundColor: colors.surface,
        foregroundColor: colors.textPrimary,
        elevation: 0,
        scrolledUnderElevation: 0,
        centerTitle: false,
        titleSpacing: WeiYiSpacing.lg,
        titleTextStyle: textTheme.titleLarge?.copyWith(fontFamily: 'Roboto'),
        iconTheme: IconThemeData(color: colors.textPrimary, size: 24),
        shape: Border(
          bottom: BorderSide(
            color: colors.divider,
            width: WeiYiSpacing.hairline,
          ),
        ),
      ),
      dividerTheme: DividerThemeData(
        color: colors.divider,
        thickness: WeiYiSpacing.hairline,
        space: WeiYiSpacing.hairline,
      ),
      iconButtonTheme: IconButtonThemeData(
        style: IconButton.styleFrom(
          minimumSize: const Size(
            WeiYiSpacing.minTouchTarget,
            WeiYiSpacing.minTouchTarget,
          ),
          tapTargetSize: MaterialTapTargetSize.padded,
        ),
      ),
      filledButtonTheme: FilledButtonThemeData(
        style: FilledButton.styleFrom(
          backgroundColor: colors.primary,
          foregroundColor: colors.onPrimary,
          minimumSize: const Size(
            WeiYiSpacing.minTouchTarget,
            WeiYiSpacing.minTouchTarget,
          ),
          padding: const EdgeInsets.symmetric(
            horizontal: WeiYiSpacing.lg,
            vertical: WeiYiSpacing.md,
          ),
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(10),
          ),
          textStyle: const TextStyle(
            fontFamily: 'Roboto',
            fontSize: 16,
            fontWeight: FontWeight.w600,
          ),
          elevation: 0,
        ),
      ),
      outlinedButtonTheme: OutlinedButtonThemeData(
        style: OutlinedButton.styleFrom(
          foregroundColor: colors.textPrimary,
          minimumSize: const Size(
            WeiYiSpacing.minTouchTarget,
            WeiYiSpacing.minTouchTarget,
          ),
          padding: const EdgeInsets.symmetric(
            horizontal: WeiYiSpacing.lg,
            vertical: WeiYiSpacing.md,
          ),
          side: BorderSide(color: colors.divider, width: 1.0),
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(10),
          ),
          textStyle: const TextStyle(
            fontFamily: 'Roboto',
            fontSize: 16,
            fontWeight: FontWeight.w500,
          ),
        ),
      ),
      textButtonTheme: TextButtonThemeData(
        style: TextButton.styleFrom(
          foregroundColor: colors.primary,
          minimumSize: const Size(
            WeiYiSpacing.minTouchTarget,
            WeiYiSpacing.minTouchTarget,
          ),
          textStyle: const TextStyle(
            fontFamily: 'Roboto',
            fontSize: 15,
            fontWeight: FontWeight.w600,
          ),
        ),
      ),
      navigationBarTheme: NavigationBarThemeData(
        backgroundColor: colors.surface,
        elevation: 0,
        indicatorColor: colors.selfBubble,
        labelTextStyle: WidgetStateProperty.resolveWith((states) {
          final selected = states.contains(WidgetState.selected);
          return TextStyle(
            fontSize: 14,
            fontWeight: selected ? FontWeight.w600 : FontWeight.w500,
            overflow: TextOverflow.ellipsis,
            color: selected ? colors.primary : colors.textSecondary,
          );
        }),
        iconTheme: WidgetStateProperty.resolveWith((states) {
          final selected = states.contains(WidgetState.selected);
          return IconThemeData(
            size: 24,
            color: selected ? colors.primary : colors.textSecondary,
          );
        }),
      ),
      inputDecorationTheme: InputDecorationTheme(
        filled: true,
        fillColor: colors.surfaceSubtle,
        hintStyle: TextStyle(fontSize: 16, color: colors.textSecondary),
        contentPadding: const EdgeInsets.symmetric(
          horizontal: WeiYiSpacing.md,
          vertical: WeiYiSpacing.md,
        ),
        border: OutlineInputBorder(
          borderRadius: BorderRadius.circular(10),
          borderSide: BorderSide(color: colors.divider),
        ),
        enabledBorder: OutlineInputBorder(
          borderRadius: BorderRadius.circular(10),
          borderSide: BorderSide(color: colors.divider),
        ),
        focusedBorder: OutlineInputBorder(
          borderRadius: BorderRadius.circular(10),
          borderSide: BorderSide(color: colors.primary, width: 1.5),
        ),
      ),
      bottomSheetTheme: BottomSheetThemeData(
        backgroundColor: colors.surface,
        elevation: 0,
        shape: const RoundedRectangleBorder(
          borderRadius: BorderRadius.vertical(top: Radius.circular(16)),
        ),
      ),
      snackBarTheme: SnackBarThemeData(
        backgroundColor: colors.textPrimary,
        contentTextStyle: TextStyle(fontSize: 14, color: colors.surface),
        behavior: SnackBarBehavior.floating,
      ),
    );
  }
}
