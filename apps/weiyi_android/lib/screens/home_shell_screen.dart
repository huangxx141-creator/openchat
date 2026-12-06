import 'package:flutter/material.dart';

import '../models/status_copy.dart';
import '../state/app_controller.dart';
import '../theme/weiyi_theme.dart';
import 'contacts_tab.dart';
import 'me_tab.dart';
import 'messages_tab.dart';

/// 主框架：底部固定三标签（消息 / 联系人 / 我）。
///
/// 严格不包含朋友圈、发现、小程序、语音通话或排行榜等范围外入口。
class HomeShellScreen extends StatefulWidget {
  const HomeShellScreen({
    super.key,
    required this.controller,
  });

  final AppController controller;

  @override
  State<HomeShellScreen> createState() => _HomeShellScreenState();
}

class _HomeShellScreenState extends State<HomeShellScreen> {
  int _currentIndex = 0;

  @override
  Widget build(BuildContext context) {
    final colors = context.wyColors;

    return PopScope(
      canPop: _currentIndex == 0,
      onPopInvokedWithResult: (bool didPop, Object? result) {
        if (!didPop && _currentIndex != 0) {
          setState(() {
            _currentIndex = 0;
          });
        }
      },
      child: ListenableBuilder(
        listenable: widget.controller,
        builder: (context, _) {
          final unreadTotal = widget.controller.totalUnreadCount;
          final pendingReqCount = widget.controller.pendingRequestCount;

          return Scaffold(
            body: IndexedStack(
              index: _currentIndex,
              children: <Widget>[
                MessagesTab(controller: widget.controller),
                ContactsTab(controller: widget.controller),
                MeTab(controller: widget.controller),
              ],
            ),
            bottomNavigationBar: Container(
              decoration: BoxDecoration(
                border: Border(
                  top: BorderSide(
                    color: colors.divider,
                    width: WeiYiSpacing.hairline,
                  ),
                ),
              ),
              child: NavigationBar(
                key: const Key('main_bottom_navigation'),
                // 随系统字体缩放自适应高度，避免 200% 字号缩放时底部导航出现 RenderFlex 溢出
                height: (56.0 +
                        MediaQuery.textScalerOf(context).scale(14.0) * 1.45)
                    .clamp(76.0, 112.0),
                selectedIndex: _currentIndex,
                onDestinationSelected: (index) {
                  setState(() {
                    _currentIndex = index;
                  });
                },
                destinations: <NavigationDestination>[
                  NavigationDestination(
                    icon: Badge(
                      isLabelVisible: unreadTotal > 0,
                      label: Text(unreadTotal > 99 ? '99+' : '$unreadTotal'),
                      child: const Icon(Icons.chat_bubble_outline),
                    ),
                    selectedIcon: Badge(
                      isLabelVisible: unreadTotal > 0,
                      label: Text(unreadTotal > 99 ? '99+' : '$unreadTotal'),
                      child: const Icon(Icons.chat_bubble),
                    ),
                    label: WeiYiCopy.tabMessages,
                  ),
                  NavigationDestination(
                    icon: Badge(
                      isLabelVisible: pendingReqCount > 0,
                      label: Text('$pendingReqCount'),
                      child: const Icon(Icons.people_outline),
                    ),
                    selectedIcon: Badge(
                      isLabelVisible: pendingReqCount > 0,
                      label: Text('$pendingReqCount'),
                      child: const Icon(Icons.people),
                    ),
                    label: WeiYiCopy.tabContacts,
                  ),
                  const NavigationDestination(
                    icon: Icon(Icons.person_outline),
                    selectedIcon: Icon(Icons.person),
                    label: WeiYiCopy.tabMe,
                  ),
                ],
              ),
            ),
          );
        },
      ),
    );
  }
}
