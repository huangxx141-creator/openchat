# OpenChat for iPhone

这是 iOS 16 起的原生客户端工程。Swift / UIKit 展示 Rust 返回的消息页、联系人、群与设备设置；不使用 Flutter、WebView 或新的加密实现。iPhone 与 Android 分别创建独立的本机身份，不能把同一账号复制到两端同时使用。

## 在 Xcode 中运行

1. 在 Mac 安装 Apple 官方 Xcode，在 **Settings → Components** 中安装 iOS Simulator runtime。单独的 Command Line Tools 或仅安装 Rust target 不等于已安装 iOS SDK。
2. 安装 Rust stable、Cargo、Perl 和 C 构建工具。在 Apple Silicon 上执行 `rustup target add aarch64-apple-ios aarch64-apple-ios-sim`；Intel 模拟器另需 `x86_64-apple-ios`。所有依赖由仓库中的 Cargo.lock 锁定。
3. 打开 [OpenChatIOS.xcodeproj](OpenChatIOS.xcodeproj)，选 **OpenChatIOS** 和一个 iPhone。真机须启用锁屏密码，按 Xcode 提示完成开发签名、设备配对和开发者模式。不要把 Team ID、描述文件或证书写进共享仓库。[Apple：在模拟器与设备运行](https://developer.apple.com/documentation/xcode/running-your-app-on-simulated-or-physical-devices)。

在仓库根目录验证。下面的 `DEVELOPER_DIR` 只影响当前终端，不修改系统默认开发工具：

```sh
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
export CARGO_TARGET_DIR="$HOME/Library/Caches/OpenChat/cargo-ios"
project=apps/openchat_ios/OpenChatIOS.xcodeproj
derived="$HOME/Library/Caches/OpenChat/Xcode"
xcrun --sdk iphoneos --show-sdk-version
xcodebuild -project "$project" -scheme OpenChatIOS -showdestinations
xcodebuild -project "$project" -scheme OpenChatIOS -configuration Release \
  -destination 'generic/platform=iOS' -derivedDataPath "$derived" CODE_SIGNING_ALLOWED=NO build
xcodebuild -project "$project" -scheme OpenChatIOS -configuration Debug \
  -destination 'generic/platform=iOS Simulator' -derivedDataPath "$derived" ARCHS="$(uname -m)" ONLY_ACTIVE_ARCH=YES build
# 使用上面列出的一台专用测试模拟器 UDID
xcodebuild -project "$project" -scheme OpenChatIOS -configuration Debug \
  -destination "platform=iOS Simulator,id=$OPENCHAT_TEST_UDID" -derivedDataPath "$derived" test
```

未签名的 device build 用于验证链接，不是可供 iPhone 安装的 IPA；模拟器的 .app 也不能侧载到手机。不能设置安全锁屏的模拟器应停在保护提示，不应为演示改用明文密钥或伪造认证结果。完整首次流程请使用独立测试手机和测试身份。

在已启动的专用 Apple Silicon 模拟器安装本地 Release ZIP（如本次验收产出）：

```sh
unpacked=$(mktemp -d)
ditto -x -k dist/OpenChat-iOS-0.1.0-simulator-arm64.zip "$unpacked"
xcrun simctl install "$OPENCHAT_TEST_UDID" "$unpacked/OpenChatIOS.app"
xcrun simctl launch "$OPENCHAT_TEST_UDID" im.openchat.ios.preview
```

## Host C ABI 验证

`qa/bridge-smoke.sh` 只验证正式 C 头文件和 host 静态库的 ABI；`qa/bridge-e2e.sh` 进一步启动测试用的双 HTTPS 驿站，令一个 iOS C ABI host 客户端经 `openchat_ios_step` 完成真实单聊和群 Welcome 流程。这个 E2E 夹具仅用既有 `weiyi_core_init` 注入自签测试 CA 来初始化 host handle，后续事件不走通用 dispatch，也不改变 iOS 产品的证书校验或网络策略；它不是模拟器、真机或发布 APK 的验收。

## 试用路径

- 创建昵称，在「我」复制设备 ID 给自己的节点签发方，导入签发的节点配置。只使用受信任的 HTTPS 驿站，不内置官方节点，不提供绕过证书错误的开关。节点签发步骤见 [部署说明](../../deploy/README.md)。
- 扫描或手动粘贴邀请，核对指纹并接受后进入单聊。三名独立测试者建立已验证联系人，群主创建群、邀请，其余两人接受并同步后互发。验证退出并重开、离线重连、重复投递及移除后收不到新消息。文案的“已收到”仅指设备持久化，不是对方已读。
- 发送期间停网：单聊保留原密文重投；群聊只保留 SQLCipher 草稿，重连后核对成员变化再发。前台定时同步；不保证挂起或强退时收到即时提醒。

## 设备与隐私

- 32 字节 SQLCipher 密钥使用 [Apple 的设备专属、需设置锁屏密码的 Keychain 类别](https://developer.apple.com/documentation/security/ksecattraccessiblewhenpasscodesetthisdeviceonly)，禁用同步。身份私钥和 MLS 状态由 Rust 管理。移除锁屏密码可能使原密钥不可用；若数据库已存在且密钥不可读，客户端停下，不重建、不删库。
- 数据目录使用 [完整文件保护](https://developer.apple.com/documentation/uikit/encrypting-your-app-s-files)，并排除系统备份。敏感页面调用系统设备所有者验证；切后台时遮盖窗口并关闭客户端句柄；录屏 / 镜像期间遮挡。**普通系统截图无法禁止**。没有换机恢复功能。
- 相机仅在主动扫码时使用，亮度数据本机交给 Rust 解码，不存图、不上传。也可不用相机，手动导入邀请。通知只使用固定文案，不含群名、发送者或正文。
- [随包第三方许可](Resources/THIRD_PARTY_NOTICES.txt)按 iOS 真机和模拟器的目标依赖解析，从根目录运行 `bash apps/openchat_android/scripts/generate_third_party_notices.sh ios` 更新。不使用 Android 许可清单代替。

验收结果与未过门槛以 [OPENCHAT.md](../../OPENCHAT.md) 为准。Android APK 大小不能作为 iOS 下载或安装体积。
