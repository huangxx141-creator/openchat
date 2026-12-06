import 'dart:async';

import 'package:flutter/material.dart';
import 'package:mobile_scanner/mobile_scanner.dart';

import '../models/status_copy.dart';
import '../models/weiyi_models.dart';
import '../platform/security_channel.dart';
import '../state/app_controller.dart';
import '../theme/weiyi_theme.dart';
import 'contact_card_confirm_screen.dart';

/// 扫一扫与邀请口令输入页。
///
/// 关键约束：
/// - 只有用户主动进入“扫一扫”时才动态请求相机权限；
/// - 拒绝相机权限后直接提供“输入邀请口令”路径，不反复弹窗骚扰；
/// - 严禁打开任何外部 URL；
/// - 离线状态下仍可解析邀请卡片并进入确认页。
class ScanInviteScreen extends StatefulWidget {
  const ScanInviteScreen({
    super.key,
    required this.controller,
    this.initialManualMode = false,
    this.scannerBuilder,
  });

  final AppController controller;
  final bool initialManualMode;

  /// 允许测试注入替代摄像头视图，生产环境默认使用 `MobileScanner`。
  final Widget Function(void Function(String raw) onDetect)? scannerBuilder;

  @override
  State<ScanInviteScreen> createState() => _ScanInviteScreenState();
}

class _ScanInviteScreenState extends State<ScanInviteScreen> {
  final TextEditingController _tokenController = TextEditingController();
  CameraPermissionState? _cameraPermission;
  bool _manualInputMode = false;
  bool _processing = false;
  String? _errorMessage;
  MobileScannerController? _scannerController;

  @override
  void initState() {
    super.initState();
    _manualInputMode = widget.initialManualMode;
    if (!_manualInputMode) {
      unawaited(_requestCameraAccess());
    }
  }

  @override
  void dispose() {
    _scannerController?.dispose();
    _tokenController.dispose();
    super.dispose();
  }

  Future<void> _requestCameraAccess() async {
    final result = await widget.controller.security.requestCameraPermission();
    if (!mounted) {
      return;
    }
    setState(() {
      _cameraPermission = result;
      if (result == CameraPermissionState.granted) {
        _manualInputMode = false;
        _scannerController ??= MobileScannerController(
          detectionSpeed: DetectionSpeed.noDuplicates,
          formats: const <BarcodeFormat>[BarcodeFormat.qrCode],
        );
      } else {
        // 拒绝相机权限后自动展示“输入邀请口令”路径
        _manualInputMode = true;
      }
    });
  }

  Future<void> _handleInviteInput(String rawValue) async {
    final trimmed = rawValue.trim();
    if (trimmed.isEmpty || _processing) {
      return;
    }

    // 严禁打开外部 URL
    if (WeiYiCopy.isDisallowedExternalUrl(trimmed)) {
      setState(() {
        _errorMessage = WeiYiCopy.inviteExternalUrlRejected;
      });
      return;
    }

    setState(() {
      _processing = true;
      _errorMessage = null;
    });

    try {
      final ParsedInviteCard card =
          await widget.controller.parseInviteToken(trimmed);
      if (!mounted) {
        return;
      }
      if (card.status == InviteParseStatus.externalUrlBlocked) {
        setState(() {
          _errorMessage = WeiYiCopy.inviteExternalUrlRejected;
        });
        return;
      }
      if (card.status == InviteParseStatus.invalidFormat) {
        setState(() {
          _errorMessage = card.errorMessage ?? '无法识别该邀请口令，请检查后重试。';
        });
        return;
      }

      final added = await Navigator.of(context).push<bool>(
        MaterialPageRoute<bool>(
          builder: (_) => ContactCardConfirmScreen(
            controller: widget.controller,
            inviteCard: card,
          ),
        ),
      );
      if (added == true && mounted) {
        Navigator.of(context).pop(true);
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _errorMessage = '解析邀请失败：$e';
        });
      }
    } finally {
      if (mounted) {
        setState(() {
          _processing = false;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;
    final cameraGranted = _cameraPermission == CameraPermissionState.granted;

    return Scaffold(
      appBar: AppBar(
        title: const Text('扫一扫'),
        actions: <Widget>[
          TextButton(
            onPressed: () {
              setState(() {
                _manualInputMode = !_manualInputMode;
                _errorMessage = null;
              });
              if (!_manualInputMode && !cameraGranted) {
                unawaited(_requestCameraAccess());
              }
            },
            child: Text(_manualInputMode ? '改用扫码' : '输入邀请口令'),
          ),
        ],
      ),
      body: SafeArea(
        child: SingleChildScrollView(
          padding: const EdgeInsets.all(WeiYiSpacing.lg),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              if (_errorMessage != null) ...<Widget>[
                Container(
                  width: double.infinity,
                  padding: const EdgeInsets.all(WeiYiSpacing.md),
                  decoration: BoxDecoration(
                    color: colors.dangerSurface,
                    borderRadius: BorderRadius.circular(10),
                    border: Border.all(color: colors.danger),
                  ),
                  child: Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: <Widget>[
                      Icon(
                        Icons.block_outlined,
                        color: colors.danger,
                        size: 20,
                      ),
                      const SizedBox(width: WeiYiSpacing.sm),
                      Expanded(
                        child: Text(
                          _errorMessage!,
                          style: TextStyle(fontSize: 14, color: colors.danger),
                        ),
                      ),
                    ],
                  ),
                ),
                const SizedBox(height: WeiYiSpacing.md),
              ],
              if (!_manualInputMode && cameraGranted) ...<Widget>[
                Text(
                  '将镜头对准对方的 OpenChat 邀请二维码',
                  style: Theme.of(context).textTheme.bodyLarge,
                ),
                const SizedBox(height: WeiYiSpacing.xs),
                Text(
                  'OpenChat 仅解析邀请名片，绝不会自动跳转外部网页。',
                  style: Theme.of(context).textTheme.bodyMedium,
                ),
                const SizedBox(height: WeiYiSpacing.md),
                ClipRRect(
                  borderRadius: BorderRadius.circular(12),
                  child: AspectRatio(
                    aspectRatio: 1,
                    child: widget.scannerBuilder != null
                        ? widget.scannerBuilder!(_handleInviteInput)
                        : MobileScanner(
                            controller: _scannerController,
                            onDetect: (BarcodeCapture capture) {
                              for (final barcode in capture.barcodes) {
                                final value = barcode.rawValue;
                                if (value != null && value.trim().isNotEmpty) {
                                  unawaited(_handleInviteInput(value));
                                  break;
                                }
                              }
                            },
                            errorBuilder: (context, error) {
                              return Container(
                                color: colors.surfaceSubtle,
                                alignment: Alignment.center,
                                padding: const EdgeInsets.all(WeiYiSpacing.lg),
                                child: Text(
                                  '相机暂不可用，请点击右上角「输入邀请口令」。',
                                  textAlign: TextAlign.center,
                                  style: Theme.of(context).textTheme.bodyMedium,
                                ),
                              );
                            },
                          ),
                  ),
                ),
                const SizedBox(height: WeiYiSpacing.lg),
              ] else ...<Widget>[
                if (_cameraPermission == CameraPermissionState.denied ||
                    _cameraPermission ==
                        CameraPermissionState.permanentlyDenied) ...<Widget>[
                  Container(
                    width: double.infinity,
                    padding: const EdgeInsets.all(WeiYiSpacing.md),
                    decoration: BoxDecoration(
                      color: colors.warningSurface,
                      borderRadius: BorderRadius.circular(10),
                      border: Border.all(color: colors.divider),
                    ),
                    child: Row(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: <Widget>[
                        Icon(
                          Icons.no_photography_outlined,
                          color: colors.warning,
                          size: 20,
                        ),
                        const SizedBox(width: WeiYiSpacing.sm),
                        Expanded(
                          child: Text(
                            '未授予相机权限，可直接粘贴或输入对方的 OpenChat 邀请口令完成加友。',
                            style: TextStyle(
                              fontSize: 14,
                              color: colors.warning,
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
                  const SizedBox(height: WeiYiSpacing.lg),
                ],
                Text(
                  '输入邀请口令',
                  style: Theme.of(context).textTheme.titleMedium,
                ),
                const SizedBox(height: WeiYiSpacing.xs),
                Text(
                  '粘贴对方发来的 OpenChat 单次邀请口令。离线状态也可先核对名片与安全指纹。',
                  style: Theme.of(context).textTheme.bodyMedium,
                ),
                const SizedBox(height: WeiYiSpacing.md),
                TextField(
                  key: const Key('manual_invite_token_field'),
                  controller: _tokenController,
                  minLines: 3,
                  maxLines: 6,
                  decoration: const InputDecoration(
                    hintText: '粘贴 weiyi:v1:invite:... 邀请口令',
                  ),
                ),
                const SizedBox(height: WeiYiSpacing.md),
                SizedBox(
                  width: double.infinity,
                  child: FilledButton(
                    key: const Key('parse_invite_token_button'),
                    onPressed: _processing
                        ? null
                        : () => _handleInviteInput(_tokenController.text),
                    child: _processing
                        ? const SizedBox(
                            width: 20,
                            height: 20,
                            child: CircularProgressIndicator(strokeWidth: 2),
                          )
                        : const Text('核对邀请名片'),
                  ),
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }
}
