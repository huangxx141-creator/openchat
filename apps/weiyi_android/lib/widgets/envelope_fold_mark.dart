import 'package:flutter/material.dart';

import '../theme/weiyi_theme.dart';

/// OpenChat 品牌标识：一枚简洁的信封折角矢量绘制组件。
///
/// 按视觉基线要求，此标识仅出现在应用图标、启动图与空会话/初始身份插图。
class EnvelopeFoldMark extends StatelessWidget {
  const EnvelopeFoldMark({
    super.key,
    this.size = 64,
    this.color,
    this.semanticsLabel = 'OpenChat 信封折角标识',
  });

  final double size;
  final Color? color;
  final String semanticsLabel;

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;
    final primary = color ?? colors.primary;
    return Semantics(
      label: semanticsLabel,
      image: true,
      child: SizedBox(
        width: size,
        height: size,
        child: CustomPaint(
          painter: _EnvelopeFoldPainter(
            strokeColor: primary,
            fillColor: colors.selfBubble,
            foldColor: primary.withAlpha(46),
          ),
        ),
      ),
    );
  }
}

class _EnvelopeFoldPainter extends CustomPainter {
  const _EnvelopeFoldPainter({
    required this.strokeColor,
    required this.fillColor,
    required this.foldColor,
  });

  final Color strokeColor;
  final Color fillColor;
  final Color foldColor;

  @override
  void paint(Canvas canvas, Size size) {
    final w = size.width;
    final h = size.height;
    final strokeW = (w * 0.055).clamp(1.8, 4.0);
    final padX = w * 0.12;
    final padY = h * 0.20;
    final rectW = w - padX * 2;
    final rectH = h - padY * 2;
    final cornerFold = rectW * 0.24;
    final radius = Radius.circular(w * 0.07);

    // 柔和信封底面
    final bodyPath = Path()
      ..moveTo(padX + radius.x, padY)
      ..lineTo(padX + rectW - cornerFold, padY)
      ..lineTo(padX + rectW, padY + cornerFold)
      ..lineTo(padX + rectW, padY + rectH - radius.y)
      ..arcToPoint(
        Offset(padX + rectW - radius.x, padY + rectH),
        radius: radius,
      )
      ..lineTo(padX + radius.x, padY + rectH)
      ..arcToPoint(
        Offset(padX, padY + rectH - radius.y),
        radius: radius,
      )
      ..lineTo(padX, padY + radius.y)
      ..arcToPoint(
        Offset(padX + radius.x, padY),
        radius: radius,
      )
      ..close();

    final fillPaint = Paint()
      ..color = fillColor
      ..style = PaintingStyle.fill;
    canvas.drawPath(bodyPath, fillPaint);

    // 右上角折角三角填充
    final foldPath = Path()
      ..moveTo(padX + rectW - cornerFold, padY)
      ..lineTo(padX + rectW - cornerFold, padY + cornerFold)
      ..lineTo(padX + rectW, padY + cornerFold)
      ..close();
    final foldFillPaint = Paint()
      ..color = foldColor
      ..style = PaintingStyle.fill;
    canvas.drawPath(foldPath, foldFillPaint);

    // 主描边轮廓
    final strokePaint = Paint()
      ..color = strokeColor
      ..style = PaintingStyle.stroke
      ..strokeWidth = strokeW
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round;

    canvas.drawPath(bodyPath, strokePaint);
    canvas.drawPath(foldPath, strokePaint);

    // 简洁信封内封口折线
    final flapPath = Path()
      ..moveTo(padX + strokeW * 0.6, padY + rectH * 0.18)
      ..lineTo(padX + rectW * 0.50, padY + rectH * 0.56)
      ..lineTo(padX + rectW - cornerFold * 0.55, padY + cornerFold + strokeW * 0.4);
    canvas.drawPath(flapPath, strokePaint);
  }

  @override
  bool shouldRepaint(covariant _EnvelopeFoldPainter oldDelegate) {
    return oldDelegate.strokeColor != strokeColor ||
        oldDelegate.fillColor != fillColor ||
        oldDelegate.foldColor != foldColor;
  }
}
