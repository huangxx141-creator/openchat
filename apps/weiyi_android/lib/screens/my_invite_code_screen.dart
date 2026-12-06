import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../models/status_copy.dart';
import '../models/weiyi_models.dart';
import '../state/app_controller.dart';
import '../theme/weiyi_theme.dart';
import '../widgets/invite_qr_card.dart';
import '../widgets/sensitive_auth_gate.dart';

/// 本机单次邀请二维码与口令页（离线状态下也可展示和复制）。
class MyInviteCodeScreen extends StatefulWidget {
  const MyInviteCodeScreen({
    super.key,
    required this.controller,
  });

  final AppController controller;

  @override
  State<MyInviteCodeScreen> createState() => _MyInviteCodeScreenState();
}

class _MyInviteCodeScreenState extends State<MyInviteCodeScreen> {
  GeneratedInvitePayload? _invite;
  bool _loading = true;
  String? _error;

  @override
  void initState() {
    super.initState();
    unawaited(_loadInvite());
  }

  Future<void> _loadInvite() async {
    setState(() {
      _loading = true;
      _error = null;
    });
    try {
      final generated = await widget.controller.createSingleUseInvite();
      if (mounted) {
        setState(() {
          _invite = generated;
        });
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _error = '生成单次邀请失败：$e';
        });
      }
    } finally {
      if (mounted) {
        setState(() {
          _loading = false;
        });
      }
    }
  }

  Future<void> _copyToken() async {
    final token = _invite?.token;
    if (token == null || token.isEmpty) {
      return;
    }
    await Clipboard.setData(ClipboardData(text: token));
    if (mounted) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('已复制 OpenChat 邀请口令')),
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;
    return Scaffold(
      appBar: AppBar(
        title: const Text('我的邀请名片'),
        actions: <Widget>[
          IconButton(
            tooltip: '刷新邀请',
            onPressed: _loading ? null : _loadInvite,
            icon: const Icon(Icons.refresh),
          ),
        ],
      ),
      body: SafeArea(
        child: SensitiveAuthGate(
          controller: widget.controller,
          reason: '查看并出示 OpenChat 单次邀请名片与本机安全指纹',
          builder: (context) {
            if (_loading) {
              return const Center(child: CircularProgressIndicator());
            }
            if (_error != null) {
              return Center(
                child: Padding(
                  padding: const EdgeInsets.all(WeiYiSpacing.lg),
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: <Widget>[
                      Text(
                        _error!,
                        style: TextStyle(color: colors.danger),
                      ),
                      const SizedBox(height: WeiYiSpacing.md),
                      OutlinedButton(
                        onPressed: _loadInvite,
                        child: const Text('重试'),
                      ),
                    ],
                  ),
                ),
              );
            }
            return SingleChildScrollView(
              padding: const EdgeInsets.all(WeiYiSpacing.lg),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: <Widget>[
                  Text(
                    '此邀请仅限单次使用，包含本机身份指纹与已签名的收件驿站列表。离线时也可以当面出示。',
                    style: Theme.of(context).textTheme.bodyMedium,
                  ),
                  const SizedBox(height: WeiYiSpacing.md),
                  InviteQrCard(
                    token: _invite!.token,
                    safetyFingerprint: _invite!.safetyFingerprint,
                    relaySummary: _invite!.relaySummary,
                    expiresLabel:
                        '单次邀请有效期至 ${WeiYiCopy.formatFullDateTime(_invite!.expiresAtMs)}',
                  ),
                  const SizedBox(height: WeiYiSpacing.lg),
                  SizedBox(
                    width: double.infinity,
                    child: FilledButton.icon(
                      onPressed: _copyToken,
                      icon: const Icon(Icons.copy_outlined),
                      label: const Text('复制邀请口令'),
                    ),
                  ),
                  const SizedBox(height: WeiYiSpacing.sm),
                  SizedBox(
                    width: double.infinity,
                    child: OutlinedButton.icon(
                      onPressed: _loadInvite,
                      icon: const Icon(Icons.refresh),
                      label: const Text('刷新为新的单次邀请'),
                    ),
                  ),
                ],
              ),
            );
          },
        ),
      ),
    );
  }
}
