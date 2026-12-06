import 'package:flutter/material.dart';

import '../ffi/weiyi_core_client.dart';
import '../models/status_copy.dart';
import '../state/app_controller.dart';
import '../theme/weiyi_theme.dart';
import '../widgets/envelope_fold_mark.dart';

/// 屏幕 1（首次使用）：仅包含“创建本机身份”与阶段内数据不可恢复声明。
///
/// 严格不索要手机号、通讯录、短信或邮箱，不堆叠欢迎宣传页。
/// 若检测到设备未设置系统安全锁屏，则明确拦截并引导开启锁屏，绝不静默降级为弱保护。
class OnboardingIdentityScreen extends StatefulWidget {
  const OnboardingIdentityScreen({
    super.key,
    required this.controller,
  });

  final AppController controller;

  @override
  State<OnboardingIdentityScreen> createState() =>
      _OnboardingIdentityScreenState();
}

class _OnboardingIdentityScreenState extends State<OnboardingIdentityScreen> {
  final TextEditingController _nicknameController = TextEditingController();
  bool _submitting = false;
  String? _errorText;

  @override
  void dispose() {
    _nicknameController.dispose();
    super.dispose();
  }

  Future<void> _handleCreate() async {
    final nickname = _nicknameController.text.trim();
    if (nickname.isEmpty) {
      setState(() {
        _errorText = '请输入你在 OpenChat 中显示的昵称';
      });
      return;
    }
    setState(() {
      _submitting = true;
      _errorText = null;
    });
    try {
      await widget.controller.createLocalIdentity(nickname);
    } on WeiYiCoreException catch (e) {
      if (mounted) {
        setState(() {
          _errorText = e.message;
        });
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _errorText = '创建身份失败：$e';
        });
      }
    } finally {
      if (mounted) {
        setState(() {
          _submitting = false;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;
    final ctrl = widget.controller;

    return Scaffold(
      body: SafeArea(
        child: ListenableBuilder(
          listenable: ctrl,
          builder: (context, _) {
            return SingleChildScrollView(
              padding: const EdgeInsets.symmetric(
                horizontal: WeiYiSpacing.xl,
                vertical: WeiYiSpacing.xl,
              ),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: <Widget>[
                  const SizedBox(height: WeiYiSpacing.lg),
                  const EnvelopeFoldMark(
                    size: 64,
                    semanticsLabel: 'OpenChat 信封折角标识',
                  ),
                  const SizedBox(height: WeiYiSpacing.lg),
                  Text(
                    '创建本机身份',
                    style: Theme.of(context).textTheme.titleLarge,
                  ),
                  const SizedBox(height: WeiYiSpacing.sm),
                  Text(
                    '仅需设置一个昵称。OpenChat 在你的设备本地生成加密身份，不要求手机号，也不会读取通讯录。',
                    style: Theme.of(context).textTheme.bodyMedium,
                  ),
                  const SizedBox(height: WeiYiSpacing.xl),
                  if (ctrl.deviceNotSecureBlocked) ...<Widget>[
                    _SecurityBlockedPanel(
                      message: ctrl.bootError ??
                          WeiYiCopy.deviceNotSecureBlockingMessage,
                      onOpenSettings: () =>
                          ctrl.security.openDeviceSecuritySettings(),
                      onRecheck: ctrl.bootstrap,
                    ),
                    const SizedBox(height: WeiYiSpacing.xl),
                  ] else if (ctrl.bootError != null) ...<Widget>[
                    Container(
                      width: double.infinity,
                      padding: const EdgeInsets.all(WeiYiSpacing.md),
                      decoration: BoxDecoration(
                        color: colors.dangerSurface,
                        borderRadius: BorderRadius.circular(10),
                        border: Border.all(color: colors.danger),
                      ),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: <Widget>[
                          Row(
                            children: <Widget>[
                              Icon(
                                Icons.error_outline,
                                color: colors.danger,
                                size: 20,
                              ),
                              const SizedBox(width: WeiYiSpacing.sm),
                              Expanded(
                                child: Text(
                                  '本地安全环境未就绪',
                                  style: TextStyle(
                                    fontSize: 15,
                                    fontWeight: FontWeight.w600,
                                    color: colors.danger,
                                  ),
                                ),
                              ),
                            ],
                          ),
                          const SizedBox(height: WeiYiSpacing.xs),
                          Text(
                            ctrl.bootError!,
                            style: TextStyle(
                              fontSize: 14,
                              color: colors.danger,
                            ),
                          ),
                          const SizedBox(height: WeiYiSpacing.sm),
                          OutlinedButton(
                            onPressed: ctrl.bootstrap,
                            child: const Text('重新检查'),
                          ),
                        ],
                      ),
                    ),
                    const SizedBox(height: WeiYiSpacing.xl),
                  ] else ...<Widget>[
                    Text(
                      '昵称',
                      style: Theme.of(context).textTheme.labelLarge,
                    ),
                    const SizedBox(height: WeiYiSpacing.sm),
                    TextField(
                      key: const Key('onboarding_nickname_field'),
                      controller: _nicknameController,
                      enabled: !_submitting && !ctrl.initializing,
                      textInputAction: TextInputAction.done,
                      maxLength: 32,
                      onSubmitted: (_) => _handleCreate(),
                      decoration: InputDecoration(
                        hintText: '输入昵称（例如：林青）',
                        errorText: _errorText,
                      ),
                    ),
                    const SizedBox(height: WeiYiSpacing.lg),
                    SizedBox(
                      width: double.infinity,
                      child: FilledButton(
                        key: const Key('onboarding_create_button'),
                        onPressed:
                            (_submitting || ctrl.initializing || !ctrl.initialized)
                                ? null
                                : _handleCreate,
                        child: _submitting || ctrl.initializing
                            ? const SizedBox(
                                width: 20,
                                height: 20,
                                child: CircularProgressIndicator(strokeWidth: 2),
                              )
                            : const Text('创建本机身份'),
                      ),
                    ),
                    const SizedBox(height: WeiYiSpacing.xl),
                  ],
                  // 阶段内声明：数据不可跨设备恢复、无换机找回
                  Container(
                    width: double.infinity,
                    padding: const EdgeInsets.all(WeiYiSpacing.md),
                    decoration: BoxDecoration(
                      color: colors.surface,
                      borderRadius: BorderRadius.circular(10),
                      border: Border.all(color: colors.divider),
                    ),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: <Widget>[
                        Row(
                          children: <Widget>[
                            Icon(
                              Icons.info_outline,
                              size: 18,
                              color: colors.textSecondary,
                            ),
                            const SizedBox(width: WeiYiSpacing.sm),
                            Expanded(
                              child: Text(
                                '技术预览阶段说明',
                                style: Theme.of(context).textTheme.labelLarge,
                              ),
                            ),
                          ],
                        ),
                        const SizedBox(height: WeiYiSpacing.xs),
                        Text(
                          WeiYiCopy.singleDeviceDataNotice,
                          style: Theme.of(context).textTheme.bodyMedium,
                        ),
                      ],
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

class _SecurityBlockedPanel extends StatelessWidget {
  const _SecurityBlockedPanel({
    required this.message,
    required this.onOpenSettings,
    required this.onRecheck,
  });

  final String message;
  final VoidCallback onOpenSettings;
  final VoidCallback onRecheck;

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;
    return Semantics(
      liveRegion: true,
      label: '设备安全锁屏检查未通过：$message',
      child: Container(
        width: double.infinity,
        padding: const EdgeInsets.all(WeiYiSpacing.lg),
        decoration: BoxDecoration(
          color: colors.dangerSurface,
          borderRadius: BorderRadius.circular(10),
          border: Border.all(color: colors.danger),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            Row(
              children: <Widget>[
                Icon(Icons.lock_outline, color: colors.danger, size: 22),
                const SizedBox(width: WeiYiSpacing.sm),
                Expanded(
                  child: Text(
                    '需要先开启系统安全锁屏',
                    style: TextStyle(
                      fontSize: 16,
                      fontWeight: FontWeight.w600,
                      color: colors.danger,
                    ),
                  ),
                ),
              ],
            ),
            const SizedBox(height: WeiYiSpacing.sm),
            Text(
              message,
              style: TextStyle(
                fontSize: 14,
                height: 1.45,
                color: colors.danger,
              ),
            ),
            const SizedBox(height: WeiYiSpacing.md),
            Wrap(
              spacing: WeiYiSpacing.sm,
              runSpacing: WeiYiSpacing.sm,
              children: <Widget>[
                FilledButton(
                  onPressed: onOpenSettings,
                  child: const Text('前往系统安全设置'),
                ),
                OutlinedButton(
                  onPressed: onRecheck,
                  child: const Text('已开启，重新检测'),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }
}
