import 'package:flutter/material.dart';
import 'package:flutter_localizations/flutter_localizations.dart';

import 'screens/home_shell_screen.dart';
import 'screens/onboarding_identity_screen.dart';
import 'state/app_controller.dart';
import 'theme/weiyi_theme.dart';
import 'widgets/envelope_fold_mark.dart';

/// OpenChat Flutter 根应用组件（保留 WeiYi 技术标识以兼容现有接口）。
class WeiYiApp extends StatelessWidget {
  const WeiYiApp({
    super.key,
    required this.controller,
  });

  final AppController controller;

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: controller,
      builder: (context, _) {
        return MaterialApp(
          title: 'OpenChat',
          debugShowCheckedModeBanner: false,
          locale: const Locale('zh', 'CN'),
          supportedLocales: const <Locale>[
            Locale('zh', 'CN'),
            Locale('en', 'US'),
          ],
          localizationsDelegates: const <LocalizationsDelegate<dynamic>>[
            GlobalMaterialLocalizations.delegate,
            GlobalWidgetsLocalizations.delegate,
            GlobalCupertinoLocalizations.delegate,
          ],
          theme: WeiYiTheme.light(),
          darkTheme: WeiYiTheme.dark(),
          themeMode: controller.themeMode,
          home: _buildHome(context),
        );
      },
    );
  }

  Widget _buildHome(BuildContext context) {
    if (controller.initializing && !controller.initialized) {
      return const Scaffold(
        body: Center(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: <Widget>[
              EnvelopeFoldMark(size: 72, semanticsLabel: 'OpenChat 启动标识'),
              SizedBox(height: WeiYiSpacing.lg),
              CircularProgressIndicator(),
            ],
          ),
        ),
      );
    }

    if (!controller.hasIdentity || controller.deviceNotSecureBlocked) {
      return OnboardingIdentityScreen(controller: controller);
    }

    return HomeShellScreen(controller: controller);
  }
}
