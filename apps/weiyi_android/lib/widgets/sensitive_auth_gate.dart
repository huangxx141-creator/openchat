import 'dart:async';

import 'package:flutter/material.dart';

import '../state/app_controller.dart';
import '../theme/weiyi_theme.dart';

/// 敏感视图系统认证闸门。
///
/// 当隐私设置中开启 `requireAuthForSensitiveViews` 时，在用户通过系统生物识别或
/// 锁屏凭据（PIN/图案/密码）回退认证前，绝不渲染受保护的子视图内容。
class SensitiveAuthGate extends StatefulWidget {
  const SensitiveAuthGate({
    super.key,
    required this.controller,
    required this.reason,
    required this.builder,
  });

  final AppController controller;
  final String reason;
  final WidgetBuilder builder;

  @override
  State<SensitiveAuthGate> createState() => _SensitiveAuthGateState();
}

class _SensitiveAuthGateState extends State<SensitiveAuthGate> {
  bool _unlocked = false;
  bool _authenticating = false;
  bool _failedOnce = false;

  @override
  void initState() {
    super.initState();
    if (!widget.controller.privacySettings.requireAuthForSensitiveViews) {
      _unlocked = true;
    } else {
      unawaited(_runAuth());
    }
  }

  Future<void> _runAuth() async {
    if (_authenticating) {
      return;
    }
    setState(() {
      _authenticating = true;
    });
    try {
      final ok = await widget.controller.authenticateSensitiveAction(
        widget.reason,
      );
      if (mounted) {
        setState(() {
          _unlocked = ok;
          _failedOnce = !ok;
        });
      }
    } catch (_) {
      if (mounted) {
        setState(() {
          _unlocked = false;
          _failedOnce = true;
        });
      }
    } finally {
      if (mounted) {
        setState(() {
          _authenticating = false;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final requireAuth =
        widget.controller.privacySettings.requireAuthForSensitiveViews;
    if (!requireAuth || _unlocked) {
      return widget.builder(context);
    }

    final colors = context.wyColors;
    return Center(
      child: SingleChildScrollView(
        padding: const EdgeInsets.all(WeiYiSpacing.xl),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            Icon(
              Icons.lock_outline,
              size: 48,
              color: colors.primary,
            ),
            const SizedBox(height: WeiYiSpacing.md),
            Text(
              '已开启敏感信息系统认证保护',
              key: const Key('sensitive_auth_locked_title'),
              textAlign: TextAlign.center,
              style: Theme.of(context).textTheme.titleMedium,
            ),
            const SizedBox(height: WeiYiSpacing.sm),
            Text(
              _failedOnce
                  ? '系统认证未通过或已取消，内容保持锁定。'
                  : '请先通过系统生物识别或锁屏密码验证后再查看此页面。',
              textAlign: TextAlign.center,
              style: Theme.of(context).textTheme.bodyMedium,
            ),
            const SizedBox(height: WeiYiSpacing.lg),
            FilledButton.icon(
              key: const Key('sensitive_auth_unlock_button'),
              onPressed: _authenticating ? null : _runAuth,
              icon: const Icon(Icons.verified_user_outlined),
              label: Text(_authenticating ? '验证中…' : '通过系统认证解锁'),
            ),
          ],
        ),
      ),
    );
  }
}
