# OpenChat Android R8 / ProGuard 规则

# 保留 Flutter 与原生安全通道桥接类
-keep class im.weiyi.android.** { *; }

# 保留 AndroidX Biometric 回调
-keep class androidx.biometric.** { *; }

# 保留 Flutter 引擎与插件反射入口
-keep class io.flutter.app.** { *; }
-keep class io.flutter.plugin.** { *; }
-keep class io.flutter.util.** { *; }
-keep class io.flutter.view.** { *; }
-keep class io.flutter.** { *; }
-keep class io.flutter.plugins.** { *; }

# Flutter embedding 可选 Play Store Deferred Components 引用（OpenChat 为独立安装包，不依赖 Play Core）
-dontwarn com.google.android.play.core.**

# 正式构建移除 debug 日志输出，避免误打印任何运行时上下文
-assumenosideeffects class android.util.Log {
    public static boolean isLoggable(java.lang.String, int);
    public static int v(...);
    public static int d(...);
}
