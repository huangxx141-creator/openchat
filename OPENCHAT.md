# OpenChat · 客户端任务书、进度与完整文件索引

**适用版本**：Android Rust 内测 0.2.1（构建号 4）；iOS 技术预览 0.1.0（构建号 1）。首版只做文字单聊和最多 20 个账号的群聊。客户端不加载 Flutter，也不通过网页实现 UI。

## 1. 本次任务与边界

- **迁移哪些端**：原有 Android 客户端已迁移；新增 iPhone 原生壳，与 Android 共用 Rust 页面、命令、OpenMLS 会话、SQLCipher 事务和驿站协议。没有交付 Windows、macOS 桌面端；macOS 宿主测试不等同于 macOS 产品。
- **“Rust 客户端”指什么**：界面显示哪些数据、允许哪些操作、如何加友/入群/发送/查询历史由 Rust 决定。Android 薄壳负责系统 View、输入法、相机、通知、系统身份认证和 Keystore；iPhone 薄壳负责 UIKit、原生输入法、相机亮度帧、通知、本地认证和 Keychain；SQLCipher 仍使用成熟的原生库。不是逐行纯 Rust，也不为减少语言数量而自写密钥库或密码学原语。
- **兼容目标**：Android 沿用 OpenChat 旧测试包的应用 ID、签名身份、Keystore alias、无备份目录、SQLCipher 数据模型、MLS 与邀请格式；iPhone 使用独立的 `im.openchat.ios.preview` 包标识，共用同一套 SQLCipher 数据模型、MLS 与邀请格式。旧 Flutter 工程和历史包保留为对照；不把旧版的页面截图、测试计数或 APK 作为新客户端的证据。
- **原始输入**：[单聊与群聊 AI 研发任务书 v1.1](https://www.kdocs.cn/l/cj5goNpKWX8W)、[工程硬规则](AGENTS.md)、[威胁模型](docs/threat-model.md)。此文件是本次技术迁移的主交接入口。

## 2. 交给开发 AI 的验收任务

| 任务 | 要交付的行为 | 不得取巧 |
| --- | --- | --- |
| 本机身份 | 安全锁屏下建号；重开及覆盖升级能恢复同一身份；已有库却找不到包裹密钥时阻断并提示 | 不清库重建，不导出身份私钥，不把草稿写进 Android Bundle |
| 联系人与单聊 | 导入节点给本设备签发的授权；邀请二维码或口令均先预览；同意后才能聊天；本机搜索、分页、草稿与设备送达状态可用 | 不把“已寄存”写成“对方已收到”，不打开邀请中的外部链接 |
| 多人群聊 | 从已验证联系人建真实 OpenMLS 群；群主及预留名额合计最多 20 个；支持接受、拒绝、成员管理、退群、离线补收 | 接受邀请不等于入群；先让群主提交变更，再由成员接收 Welcome。不用多个单聊模拟群聊 |
| 断网与安全 | 身份/MLS/消息/去重/待发队列在 SQLCipher 事务内变更；重投原密文，不推进第二次 MLS；路由更新验签防回滚；七天到期不续期 | 不默认连接官方站，不在日志或系统通知里暴露正文、密钥或成员 |
| 轻量与交互 | 原生三底栏（消息、联系人、我）；业务及界面状态可脱离手机测试；前台同步不堆积，后台停止轮询；按 ABI 提供包 | 不嵌 Flutter、Dart、WebView UI 或扫码模型；比较同 ABI 集合，不拿单架构与旧通用包偷换比较 |
| 证据 | 对最终 APK 核验包名、版本、签名、库/ABI、尺寸。区分自动化、模拟多进程、Android 模拟器、实体真机及真实用户 | 不以“能编译”替代“已安装”；不把测试 APK 当正式发行包 |

**排除项**：不做朋友圈、图片、文件、语音、音视频通话、多端同时在线、换机云端找回、已读回执、群主转让或公开群搜索。不改变现有用户私钥、聊天协议或生产节点。

## 3. 架构与代码入口

| 层 | 入口 | 责任 |
| --- | --- | --- |
| Rust 页面/事件 | [mobile/mod.rs](crates/weiyi-ffi/src/mobile/mod.rs) | 路由、前后台、敏感页面认证、按当前页面分发操作 |
| Rust 页面实现 | [chat.rs](crates/weiyi-ffi/src/mobile/chat.rs)、[people.rs](crates/weiyi-ffi/src/mobile/people.rs)、[qr.rs](crates/weiyi-ffi/src/mobile/qr.rs) | 消息列表/聊天、群管理、联系人、节点与身份；在内存中编解码二维码 |
| Android 系统适配 | [MainActivity.java](apps/openchat_android/src/main/java/im/weiyi/android/MainActivity.java)、[KeystoreBridge.java](apps/openchat_android/src/main/java/im/weiyi/android/KeystoreBridge.java)、[QrHardware.java](apps/openchat_android/src/main/java/im/weiyi/android/QrHardware.java) | 用系统组件渲染 Rust 的页面；接入相机、锁屏与通知，不实现群状态机 |
| iOS 系统适配 | [AppDelegate.swift](apps/openchat_ios/Sources/AppDelegate.swift)、[ChatViewController.swift](apps/openchat_ios/Sources/ChatViewController.swift)、[CoreSession.swift](apps/openchat_ios/Sources/CoreSession.swift)、[QRScanner.swift](apps/openchat_ios/Sources/QRScanner.swift) | UIKit 渲染共享页面；接入 Keychain、本地认证、相机亮度帧与多任务/录屏遮罩 |
| 本机命令边界 | [FFI](crates/weiyi-ffi/src/lib.rs)、[JNI](crates/weiyi-ffi/src/android.rs)、[iOS C ABI](crates/weiyi-ffi/src/ios.rs) | 复用同一份 Rust FFI 核心（Android 动态库 / iOS 静态库）；串行打开加密库、执行命令、关闭句柄 |
| 领域与协议 | [客户端核心](crates/weiyi-core/src/client/mod.rs)、[共享协议](crates/weiyi-protocol/src/lib.rs)、[驿站](crates/weiyi-relay/src/lib.rs) | OpenMLS、SQLCipher、发送/接收事务、签名、双 HTTPS 驿站 |
| 验收 | [真实三客户端](crates/weiyi-e2e/tests/ffi_onboarding_chat.rs)、[T01–T13](crates/weiyi-e2e/tests/acceptance_t01_t13.rs) | 三个独立客户端进程、独立加密库、两个真实 TLS 驿站；测试 UI 事件到网络再回到 UI |
| 构建 | [Android 清单](apps/openchat_android/src/main/AndroidManifest.xml)、[打包器](apps/openchat_android/build_preview.py) | 用 JDK、Android SDK/NDK 工具打包；压缩已去符号的原生库，安装时按目标设备提取 |
| 旧版参考 | [Flutter 入口](apps/weiyi_android/lib/app.dart)、[旧验收报告](docs/verification-report.md) | 不参与新 APK 构建；用于体验/兼容比较与留档 |

## 4. 当前进度与测试包

### iPhone 客户端与复核返工

- [工程与运行说明](apps/openchat_ios/README.md)、[Swift 系统边界](apps/openchat_ios/Sources/CoreSession.swift)、[Rust iOS C 接口](crates/weiyi-ffi/include/openchat_ios.h)。目标 iPhone / iOS 16 起，仅文字单聊与群聊，无官方默认节点，无 Flutter、WebView 或 APNs 后台推送。
- 共享单聊/群聊页面、扫码或手动导入邀请、群员操作与收发；Swift 负责 UIKit、原生输入框、相机亮度帧、设备密码和 Keychain。单聊离线入发件箱；群聊离线存加密草稿，重新确认成员后再投递。工程使用本机私有缓存，不将签名资料或 Rust 中间产物放入同步仓库。
- MiraMiga 指出的三个问题在源代码中成立：历史前插锚点曾选中页首控件；初入聊天未定位最新气泡且本机未读需手动清；贡献指南的代码块未闭合。已修改 Android 渲染器与探针、共享聊天页面和贡献指南。本机标读不向对方发送已读回执。下列历史 Android APK 未被替换，不能把新改动算在构建号 4 里。
- 两端共同的上线门槛：至少一台 iPhone 和一台 Android 加第三台独立设备，用独立身份、真实 HTTPS 节点验证直接收发、群邀请 / Welcome、离线重回与移除后的消息隔离。此门槛不能由同机进程或一次编译代替。
- **本机实测（2026-12-06）**：`cargo test --workspace --locked` 退出 0，71 项通过，含 T01–T13、三客户端双 HTTPS 驿站单聊/群聊、入群 Welcome。另从 Swift CLI 通过[正式 C 头文件](crates/weiyi-ffi/include/openchat_ios.h)链接宿主 Rust 静态库，[建号、重开、错钥拒绝、敏感页状态和二维码用例](apps/openchat_ios/qa/bridge-smoke.sh)通过；测试调用认证结果不代表在真机上完成了 Face ID。
- **iOS 接口实收**：`cargo test --workspace --locked --features weiyi-e2e/ios-bridge` 完整重跑 **72 通过、0 失败、0 跳过**（含上面的 71 项，不叠加计数）。[新增用例](crates/weiyi-e2e/tests/ios_c_bridge_e2e.rs)用两套独立 SQLCipher 库和两站真实 HTTPS；只在宿主初始化时注入测试 CA，其后全部走 iOS 页面事件与后台网络线程。对端页面出现单聊正文；群双方看见彼此就绪后，双向群消息均是收件方实际收到的消息条目，而非草稿。本用例是两人群，三客户端另由共享矩阵覆盖。
- **Apple 工具链**：Xcode 27.2（27B52）构建 iOS 0.1.0 (1)。iPhone ARM64 Release 归档与 Apple Silicon Simulator Release 均成功；前者 Mach-O 标记为 iOS，最低 16.0，SDK 27.2。真机归档内主程序为 7,994,056 字节，不是安装占用。两端产物均通过[分发检查](apps/openchat_ios/qa/verify-release.sh)：平台标记、包标识、许可逐字节比对、主程序无本机主目录路径。没有有效的 Apple 开发签名身份，不交付冒充可安装包的 IPA。
- **模拟器执行**：专用 iPhone 17 / iOS 27.2（24B8117）上，首轮 5 项 XCTest 全过、无跳过：真实进程冷启、创建测试身份并重开、合成群聊绘制、历史前插并保持草稿与中文 marked text、切后台不串草稿。复跑比较重启前后的安全指纹。离屏 UIView 不足以验证键盘布局视口，分页探针使用实际 UIWindow，另加消息气泡可见性断言并通过。该层不替代真实相机、Face ID 或跨网三机验收。
- **模拟器交付包**：`dist/OpenChat-iOS-0.1.0-simulator-arm64.zip`，5,278,753 字节（5.03 MiB），SHA-256 `c632129e334ae3ac7e50cdf1f8bfe5059cf5afdeb48cfd1cf06f7a029a5f6f9b`。从最终 ZIP 解压、校验模拟器签名，保留测试号覆盖安装并实际启动到[消息页](apps/openchat_ios/screenshots/messages-release-simulator.png)。[群聊预览](apps/openchat_ios/screenshots/group-synthetic.png)是 UIKit 在模拟器渲染的合成消息，不是手机实聊截图。
- **真机架构工程归档**：`dist/OpenChat-iOS-0.1.0-iphoneos-unsigned.xcarchive.zip`，4,559,758 字节（4.35 MiB），SHA-256 `4c5fff970350d93eeeafa264b636cfa7b6ccee7dc7bfa305be80dbf3c989e006`。提供真实 Xcode 归档的 Products 与 Info.plist，不分发 dSYM 或签名材料。此 ZIP **不能装到手机**；在本地 Xcode 选自己的 Team 和已配对 iPhone 签名运行。本次没有上传 TestFlight 或 App Store。

### 0.2.1 复核返工

**交付：2026-12-06，构建号 4，沿用内测证书。** 两个文件在本机下列位置；源码检出不含 APK。未使用正式发布密钥，未上传应用商店或 GitHub。

| 文件（仓库相对路径） | 字节 | 比 0.2.0 同口径下载减少 | SHA-256 |
| --- | ---: | ---: | --- |
| `dist/OpenChat-Rust-0.2.1-arm64-v8a.apk` | 5,272,519（5.03 MiB） | 14.54% | `57dca697bd001f54ae689a073eea90980b7be136489b7a752d9f47d9b276199b` |
| `dist/OpenChat-Rust-0.2.1-universal.apk` | 14,050,396（13.40 MiB） | 18.08% | `158251726f5b9021aa314c41df1d5a30e79a35d39c6044b6a33249c26032fdba` |

- 两个包已分别用 aapt、apksigner、zipalign 及包内字节核验：`im.weiyi.android.preview`、`0.2.1-rust-test`、min API 26、v2/v3 签名与原开发证书一致。每 ABI 仅一份业务 .so，各 11 个必需导出均在；实际包内 ELF 三架构的 LOAD 段均为 16384 对齐。原生库以 DEFLATE 存放，安装时解压；不冒称已在 16 KiB 页实体机验收。
- Android 14 x86_64 模拟器：先用构建号 3 建测试号，再直接覆盖安装最终通用包，读回昵称与完整安全指纹一致；未清数据。正式候选 APK 内的交互探针独立通过。StorageStatsManager 报告此模拟器的应用字节数为 26,394,624，数据 434,176（其中缓存 69,632）；这不是 ARM64 手机占用或长期聊天库大小。
- 冷构建：用锁定 OpenSSL 的真实 perlasm 输出与 NDK r26d Clang 17.0.2 复现 x86_64 拒绝 `vsm3msg1` / `vsm4key4`；仅对该目标关闭 SM3/SM4 后，新目标目录从源码编译成功。ARM64 和 ARMv7 也从锁定源码构建，逐项比对本机与构建机源码及最终库。已改 CI，但未触发托管 GitHub Actions。

- 锁定依赖全仓 69 项通过，0 失败、0 忽略。包括原 T01–T13、真实多进程的单聊与群聊、临时邀请授权耗尽及原信箱续配、双驿站长邀请码识别、慢投递与本地操作并行。这里的“真实”指独立数据库、MLS 和网络进程，不是三台实体手机。
- 网络等待移至[单个后台 I/O 工作者](crates/weiyi-ffi/src/mobile_io.rs)；[同步引擎](crates/weiyi-core/src/client/sync.rs)仅在网络传输时释放本机锁。慢 POST 尚未返回时，测试仍能完成本机草稿与另一条发送；已经交给传输层的原密文不能误撤销。群离线内容进 SQLCipher 草稿，不按可能过期的群成员表加密。
- 原生聊天保持输入框挂载，历史按消息游标前插，按用户已看到的最新序号固定窗口。多行输入栏与滚动区分离；长按复制或打开投递详情后复制。Android 14 隔离探针检查合成拼音、选区、换行、前插后位置与防截屏；[亮色、暗色、200% 字号预览](README.md#当前客户端界面)使用合成内容，不捕获真实聊天。
- 可见的多行邀请输入不会显示成密码圆点；扫码使用有大小上限的紧凑二进制表示，仍须通过原签名验证。两台客户端的实际双驿站授权各生成接近 3,000 字符的口令，样本压到 125×125 模块并从栅格图往返识别；不是实体摄像头成功率。八份临时授权用尽后要求管理方续签，重导旧授权不能恢复额度。
- [许可补全清单](third_party/licenses/manifest.tsv)逐项记录缺正文的依赖与锁定源码来源；[生成器](apps/openchat_android/scripts/generate_third_party_notices.sh)遇到未解决许可即失败。[随包声明](apps/openchat_android/src/main/assets/THIRD_PARTY_NOTICES.txt) SHA-256：`f76c550381ee8b6b35c2625dcf3314614d988d82c5857bc48bf2a19c69af5147`。这是工程核对，不是法律意见。

### 0.2.0 历史对照

<!-- verification:begin -->
**历史基线：0.2.0 / 构建号 3。下表及随后各项仅指该版，不是本轮重新测出的结果。**

| 选择 | 精确字节 | 下载体积 | SHA-256 |
| --- | ---: | ---: | --- |
| `dist/OpenChat-Rust-0.2.0-arm64-v8a.apk` | 6,169,543 | 5.88 MiB | `f53c9701721a6b1993e6d7ed11653533187a6901f34258fdad8ca4395d61701b` |
| `dist/OpenChat-Rust-0.2.0-universal.apk` | 17,151,068 | 16.36 MiB | `a81e853522bb763d0f0edf7c09f614007ba6ca844e8c500b17ffbf112294d9ae` |

- **体积**：Flutter Release 三 ABI 通用包 104,401,612 字节，Rust 0.2.0 同 ABI 集合 17,151,068 字节，实际交付下载减少 **83.57%**；压缩配置仍不同。与 Flutter Debug 通用包（205,957,799 字节）比较才是 **91.67%**，不能视为更换语言的净收益。双版本 ARM64 业务库未压缩时为 12,751,560 与 13,189,472 字节，反而增大约 3.43%。不把热启动、安装占用与 APK 下载大小混用。
- **启动与内存**：同一 Android 14 x86_64 模拟器、同一账号和空消息页，各强停冷启三次。旧包首个 Activity 出图为 1832/1821/1813 ms，新包为 596/531/514 ms，中位数 **1821 → 531 ms**。启动约 3 秒后的总 PSS 分别为 280384/278010/282157 KiB 和 34883/34923/34990 KiB，中位数 **273.81 → 34.10 MiB**。采集用 `am start -W` 和 `dumpsys meminfo`；不是聊天数据加载完成时间，也不外推为实体手机的日常内存或耗电。
- **代码与自动化**：按本版锁文件运行全仓 62 项通过、0 失败、0 忽略。分布：领域与密码学探针 10、T01–T13 共 13、独立客户端收发 2、性能套件 1、FFI 及 Rust 页面 9、协议 11、驿站及日志 16。其中含实际 QR 图像编解码往返、消息详情操作、草稿成员变更确认、敏感页面失焦与重新验证。
- **模拟多进程**：零官方节点。先独立验证新界面建号；三客户端各经公开 FFI 建号并导入节点签发的授权，再通过新 Rust 页面操作加友、收发单聊、分批接受群邀请、收发群消息。使用独立 SQLCipher 数据库、真实 OpenMLS 和两个 HTTPS 驿站，不是三台手机。此前三项“群不存在”是测试在群主提交后、成员收取 Welcome 前就读本地群表，不是客户端丢弃 Welcome；回归检查真实状态转移，不靠固定延时；同一群跨设备按共享群 ID 对照，不把本机会话 ID 当全局 ID。
- **实包与兼容性**：两个包的应用名、ID、版本、最低 Android 8（API 26）及 ABI 已读回；签名 v2/v3 通过，与旧内测包签名相同；未使用正式发布密钥。包中每 ABI 只有一份业务动态库，无 Flutter/Dart，引擎未打包。三架构原生库各 11 个 JNI/C 入口齐全；实际包内 ELF 的所有 LOAD 段均为 16 KiB 对齐，APK 通过 zipalign 检查，不替代 16 KiB 设备运行验证。随包第三方声明已与源码逐字节核对。
- **Android 模拟器**：Android 14、x86_64。用旧 Flutter 包创建本机身份，直接覆盖装最终通用 APK，未清数据；新客户端冷启动后读出的昵称和完整安全指纹均与旧版相同。实际打开联系人与建群页面；另用干净的测试数据从新界面建号，强停冷启后仍恢复该身份。进入隐私设置触发 Android 系统凭据挑战：输入正确凭据后页面可见，再次验证时取消则返回个人页。升级用的是没有历史消息的测试号，不据此宣称已验证老用户聊天记录迁移。
- **尚未验收**：ARM64 包已交叉构建、验签并检查内容，未在实体手机安装；实体摄像头、不同厂商 Keystore、三机跨真实网络、系统大字号及读屏、长时间耗电、正式安全与许可审查、真实用户试用仍待完成。没有常驻后台收信服务：前台和回到应用会同步，不保证熄屏时实时通知。
<!-- verification:end -->

## 5. 怎么复现

从仓库根目录执行。构建缓存放同步目录之外。当前源码、应用和签名身份必须匹配；不要拿真实用户的设备或聊天记录做测试。

```bash
cargo test --workspace --locked -- --test-threads=1
cargo test -p weiyi-e2e --locked --test ffi_onboarding_chat -- --test-threads=1
```

**Android 包**：需要 JDK 17、Python 3、Android SDK 平台 36、Build Tools 36.0.0、NDK、三个 Rust Android target 和 cargo-ndk。以下输出均为内部调试签名；不在脚本中创建正式签名、不上传证书。

```bash
# 独立构建机已有 SDK/NDK、开发测试签名；私有连接参数只在未跟踪的 .env.local
# 每个 slot 都从 Cargo.lock 解析并构建锁定的 openssl-src；不复用其他 slot 的 OpenSSL 产物。
bash scripts/remote-cargo.sh rustui ndk \
  -t arm64-v8a -t armeabi-v7a -t x86_64 --platform 26 -o @slot-jni \
  build --profile android-size --locked -p weiyi-ffi --lib
bash scripts/remote-cargo.sh rustui --verify-android-so
bash scripts/remote-rust-apk.sh rustui /tmp/openchat-new-output
```

Linux/macOS 本地编译时，先在仓库根执行 `export OPENSSL_SRC_PERL="$PWD/scripts/openssl-android-configure.sh"`，再运行 `cargo ndk` 将三个 ABI 编译至独立目录。NDK r26d 的 Clang 17.0.2 会拒绝该 OpenSSL 版本为 x86 生成的 SM3/SM4 指令；脚本只对这个目标禁用这两种 SQLCipher 未使用的算法，保留 AES/SHA 汇编与 ARM 默认配置。不修改 Cargo registry，也不借用私有预编译库。再执行 `python3 apps/openchat_android/build_preview.py --help` 传入 JNI 目录、NDK 的 llvm-strip、测试签名及输出路径；无需 Flutter。端侧联调用 [节点签发说明](deploy/README.md)，授权文件不要上传或当作加友口令发送。

Android 输入法与历史阅读位置可用独立测试模拟器复测。使用与测试包相同的开发签名，先安装该测试包，再运行以下命令；不要在含真实聊天的设备运行 instrumentation。通过标记为 `checks=PASS` 且 `INSTRUMENTATION_CODE: -1`。

```bash
python3 apps/openchat_android/qa/build_renderer_probe.py --debug-keystore "$TEST_KEYSTORE" --out /tmp/openchat-qa.apk
adb -s "$TEST_AVD" install -r /tmp/openchat-qa.apk
adb -s "$TEST_AVD" shell am instrument -w -r im.openchat.renderprobe/im.openchat.qa.RendererProbe
```

## 6. 交付与后续门槛

推荐真机优先用 **arm64-v8a** 包；旧 32 位 ARM 机与 x86_64 模拟器选通用包。同签名、同 applicationId 的前一版可覆盖升级，不要先卸载。测试机已经升到构建号 3 之后，不应以清数据/卸载或强行降级作为回滚方案；另备隔离测试机保留旧版作对照。

下一步先用三台实体 Android 跨网跑一轮：逐台建号与签发 → 扫码加友 → 私聊 → 建群、分批接受 → 群员离线再补收 → 移除后不能解新消息。记录扫码、可访问性、大字号、切网/熄屏与恢复、冷启、PSS、耗电、安装占用和异常恢复，协议详情不外传。实体联调通过后再做非技术用户盲测和独立安全审查。未到这些门槛不升级为正式发布。

## 7. 全量文件路径

下列可分发文件均相对于仓库根目录。安装包归档（APK / iOS ZIP）与私有配置不是源码仓库链接：测试包在本机 `dist/` 下；节点和构建机配置只存本机 `.env.local`。排除 Git 内部对象、构建缓存、数据库与凭据。运行 `bash scripts/update-openchat-paths.sh --check` 验证清单。

<!-- paths:begin -->
- [.dockerignore](<.dockerignore>) | 源码或工程配套文件
- [.env.local.example](<.env.local.example>) | 源码或工程配套文件
- [.github/workflows/ci.yml](<.github/workflows/ci.yml>) | 配置或构建元数据
- [.github/workflows/ios.yml](<.github/workflows/ios.yml>) | 配置或构建元数据
- [.gitignore](<.gitignore>) | 源码或工程配套文件
- [AGENTS.md](<AGENTS.md>) | 项目文档
- [CONTRIBUTING.md](<CONTRIBUTING.md>) | 项目文档
- [Cargo.lock](<Cargo.lock>) | 源码或工程配套文件
- [Cargo.toml](<Cargo.toml>) | 配置或构建元数据
- [HANDOFF.md](<HANDOFF.md>) | 项目文档
- [LICENSE](<LICENSE>) | 源码或工程配套文件
- [OPENCHAT.md](<OPENCHAT.md>) | 项目文档
- [README.en.md](<README.en.md>) | 项目文档
- [README.ja.md](<README.ja.md>) | 项目文档
- [README.md](<README.md>) | 项目文档
- [README.ru.md](<README.ru.md>) | 项目文档
- [SECURITY.md](<SECURITY.md>) | 项目文档
- [apps/openchat_android/build_preview.py](<apps/openchat_android/build_preview.py>) | 工程脚本
- [apps/openchat_android/qa/RendererProbe.java](<apps/openchat_android/qa/RendererProbe.java>) | 源码或工程配套文件
- [apps/openchat_android/qa/build_renderer_probe.py](<apps/openchat_android/qa/build_renderer_probe.py>) | 工程脚本
- [apps/openchat_android/screenshots/group-dark.png](<apps/openchat_android/screenshots/group-dark.png>) | 图像资源
- [apps/openchat_android/screenshots/group-large.png](<apps/openchat_android/screenshots/group-large.png>) | 图像资源
- [apps/openchat_android/screenshots/group-light.png](<apps/openchat_android/screenshots/group-light.png>) | 图像资源
- [apps/openchat_android/scripts/generate_third_party_notices.sh](<apps/openchat_android/scripts/generate_third_party_notices.sh>) | 工程脚本
- [apps/openchat_android/src/main/AndroidManifest.xml](<apps/openchat_android/src/main/AndroidManifest.xml>) | 配置或构建元数据
- [apps/openchat_android/src/main/assets/THIRD_PARTY_NOTICES.txt](<apps/openchat_android/src/main/assets/THIRD_PARTY_NOTICES.txt>) | 源码或工程配套文件
- [apps/openchat_android/src/main/java/im/weiyi/android/KeystoreBridge.java](<apps/openchat_android/src/main/java/im/weiyi/android/KeystoreBridge.java>) | 源码或工程配套文件
- [apps/openchat_android/src/main/java/im/weiyi/android/MainActivity.java](<apps/openchat_android/src/main/java/im/weiyi/android/MainActivity.java>) | 源码或工程配套文件
- [apps/openchat_android/src/main/java/im/weiyi/android/QrHardware.java](<apps/openchat_android/src/main/java/im/weiyi/android/QrHardware.java>) | 源码或工程配套文件
- [apps/openchat_android/src/main/res/drawable/ic_launcher_background.xml](<apps/openchat_android/src/main/res/drawable/ic_launcher_background.xml>) | 配置或构建元数据
- [apps/openchat_android/src/main/res/drawable/ic_launcher_foreground.xml](<apps/openchat_android/src/main/res/drawable/ic_launcher_foreground.xml>) | 配置或构建元数据
- [apps/openchat_android/src/main/res/mipmap-anydpi-v26/ic_launcher.xml](<apps/openchat_android/src/main/res/mipmap-anydpi-v26/ic_launcher.xml>) | 配置或构建元数据
- [apps/openchat_android/src/main/res/xml/data_extraction_rules.xml](<apps/openchat_android/src/main/res/xml/data_extraction_rules.xml>) | 配置或构建元数据
- [apps/openchat_android/src/main/res/xml/network_security_config.xml](<apps/openchat_android/src/main/res/xml/network_security_config.xml>) | 配置或构建元数据
- [apps/openchat_ios/Info.plist](<apps/openchat_ios/Info.plist>) | 源码或工程配套文件
- [apps/openchat_ios/OpenChat-Bridging-Header.h](<apps/openchat_ios/OpenChat-Bridging-Header.h>) | 源码或工程配套文件
- [apps/openchat_ios/OpenChatIOS.xcodeproj/project.pbxproj](<apps/openchat_ios/OpenChatIOS.xcodeproj/project.pbxproj>) | 源码或工程配套文件
- [apps/openchat_ios/OpenChatIOS.xcodeproj/xcshareddata/xcschemes/OpenChatIOS.xcscheme](<apps/openchat_ios/OpenChatIOS.xcodeproj/xcshareddata/xcschemes/OpenChatIOS.xcscheme>) | 源码或工程配套文件
- [apps/openchat_ios/README.md](<apps/openchat_ios/README.md>) | 项目文档
- [apps/openchat_ios/Resources/Assets.xcassets/AppIcon.appiconset/Contents.json](<apps/openchat_ios/Resources/Assets.xcassets/AppIcon.appiconset/Contents.json>) | 配置或构建元数据
- [apps/openchat_ios/Resources/Assets.xcassets/AppIcon.appiconset/OpenChat.png](<apps/openchat_ios/Resources/Assets.xcassets/AppIcon.appiconset/OpenChat.png>) | 图像资源
- [apps/openchat_ios/Resources/Assets.xcassets/Contents.json](<apps/openchat_ios/Resources/Assets.xcassets/Contents.json>) | 配置或构建元数据
- [apps/openchat_ios/Resources/Assets.xcassets/LaunchBackground.colorset/Contents.json](<apps/openchat_ios/Resources/Assets.xcassets/LaunchBackground.colorset/Contents.json>) | 配置或构建元数据
- [apps/openchat_ios/Resources/THIRD_PARTY_NOTICES.txt](<apps/openchat_ios/Resources/THIRD_PARTY_NOTICES.txt>) | 源码或工程配套文件
- [apps/openchat_ios/Sources/AppDelegate.swift](<apps/openchat_ios/Sources/AppDelegate.swift>) | 源码或工程配套文件
- [apps/openchat_ios/Sources/ChatViewController.swift](<apps/openchat_ios/Sources/ChatViewController.swift>) | 源码或工程配套文件
- [apps/openchat_ios/Sources/CoreSession.swift](<apps/openchat_ios/Sources/CoreSession.swift>) | 源码或工程配套文件
- [apps/openchat_ios/Sources/DraftSnapshot.swift](<apps/openchat_ios/Sources/DraftSnapshot.swift>) | 源码或工程配套文件
- [apps/openchat_ios/Sources/QRScanner.swift](<apps/openchat_ios/Sources/QRScanner.swift>) | 源码或工程配套文件
- [apps/openchat_ios/Tests/OpenChatUITests.swift](<apps/openchat_ios/Tests/OpenChatUITests.swift>) | 源码或工程配套文件
- [apps/openchat_ios/art/OpenChat.svg](<apps/openchat_ios/art/OpenChat.svg>) | 图像资源
- [apps/openchat_ios/build-rust.sh](<apps/openchat_ios/build-rust.sh>) | 工程脚本
- [apps/openchat_ios/qa/bridge-e2e.sh](<apps/openchat_ios/qa/bridge-e2e.sh>) | 工程脚本
- [apps/openchat_ios/qa/bridge-smoke.sh](<apps/openchat_ios/qa/bridge-smoke.sh>) | 工程脚本
- [apps/openchat_ios/qa/bridge-smoke.swift](<apps/openchat_ios/qa/bridge-smoke.swift>) | 源码或工程配套文件
- [apps/openchat_ios/qa/verify-release.sh](<apps/openchat_ios/qa/verify-release.sh>) | 工程脚本
- [apps/openchat_ios/screenshots/group-synthetic.png](<apps/openchat_ios/screenshots/group-synthetic.png>) | 图像资源
- [apps/openchat_ios/screenshots/messages-release-simulator.png](<apps/openchat_ios/screenshots/messages-release-simulator.png>) | 图像资源
- [apps/weiyi_android/analysis_options.yaml](<apps/weiyi_android/analysis_options.yaml>) | 配置或构建元数据
- [apps/weiyi_android/android/app/build.gradle.kts](<apps/weiyi_android/android/app/build.gradle.kts>) | 配置或构建元数据
- [apps/weiyi_android/android/app/proguard-rules.pro](<apps/weiyi_android/android/app/proguard-rules.pro>) | 配置或构建元数据
- [apps/weiyi_android/android/app/src/debug/res/values/strings.xml](<apps/weiyi_android/android/app/src/debug/res/values/strings.xml>) | 配置或构建元数据
- [apps/weiyi_android/android/app/src/main/AndroidManifest.xml](<apps/weiyi_android/android/app/src/main/AndroidManifest.xml>) | 配置或构建元数据
- [apps/weiyi_android/android/app/src/main/kotlin/im/weiyi/android/KeystoreBridge.kt](<apps/weiyi_android/android/app/src/main/kotlin/im/weiyi/android/KeystoreBridge.kt>) | 源码或工程配套文件
- [apps/weiyi_android/android/app/src/main/kotlin/im/weiyi/android/MainActivity.kt](<apps/weiyi_android/android/app/src/main/kotlin/im/weiyi/android/MainActivity.kt>) | 源码或工程配套文件
- [apps/weiyi_android/android/app/src/main/kotlin/im/weiyi/android/NotificationBridge.kt](<apps/weiyi_android/android/app/src/main/kotlin/im/weiyi/android/NotificationBridge.kt>) | 源码或工程配套文件
- [apps/weiyi_android/android/app/src/main/kotlin/im/weiyi/android/SecurityGuard.kt](<apps/weiyi_android/android/app/src/main/kotlin/im/weiyi/android/SecurityGuard.kt>) | 源码或工程配套文件
- [apps/weiyi_android/android/app/src/main/res/drawable-night/launch_background.xml](<apps/weiyi_android/android/app/src/main/res/drawable-night/launch_background.xml>) | 配置或构建元数据
- [apps/weiyi_android/android/app/src/main/res/drawable/ic_launcher_background.xml](<apps/weiyi_android/android/app/src/main/res/drawable/ic_launcher_background.xml>) | 配置或构建元数据
- [apps/weiyi_android/android/app/src/main/res/drawable/ic_launcher_foreground.xml](<apps/weiyi_android/android/app/src/main/res/drawable/ic_launcher_foreground.xml>) | 配置或构建元数据
- [apps/weiyi_android/android/app/src/main/res/drawable/ic_splash_envelope.xml](<apps/weiyi_android/android/app/src/main/res/drawable/ic_splash_envelope.xml>) | 配置或构建元数据
- [apps/weiyi_android/android/app/src/main/res/drawable/launch_background.xml](<apps/weiyi_android/android/app/src/main/res/drawable/launch_background.xml>) | 配置或构建元数据
- [apps/weiyi_android/android/app/src/main/res/mipmap-anydpi-v26/ic_launcher.xml](<apps/weiyi_android/android/app/src/main/res/mipmap-anydpi-v26/ic_launcher.xml>) | 配置或构建元数据
- [apps/weiyi_android/android/app/src/main/res/mipmap-anydpi-v26/ic_launcher_round.xml](<apps/weiyi_android/android/app/src/main/res/mipmap-anydpi-v26/ic_launcher_round.xml>) | 配置或构建元数据
- [apps/weiyi_android/android/app/src/main/res/values-night/styles.xml](<apps/weiyi_android/android/app/src/main/res/values-night/styles.xml>) | 配置或构建元数据
- [apps/weiyi_android/android/app/src/main/res/values/strings.xml](<apps/weiyi_android/android/app/src/main/res/values/strings.xml>) | 配置或构建元数据
- [apps/weiyi_android/android/app/src/main/res/values/styles.xml](<apps/weiyi_android/android/app/src/main/res/values/styles.xml>) | 配置或构建元数据
- [apps/weiyi_android/android/app/src/main/res/xml/data_extraction_rules.xml](<apps/weiyi_android/android/app/src/main/res/xml/data_extraction_rules.xml>) | 配置或构建元数据
- [apps/weiyi_android/android/app/src/main/res/xml/network_security_config.xml](<apps/weiyi_android/android/app/src/main/res/xml/network_security_config.xml>) | 配置或构建元数据
- [apps/weiyi_android/android/build.gradle.kts](<apps/weiyi_android/android/build.gradle.kts>) | 配置或构建元数据
- [apps/weiyi_android/android/gradle.properties](<apps/weiyi_android/android/gradle.properties>) | 配置或构建元数据
- [apps/weiyi_android/android/gradle/wrapper/gradle-wrapper.properties](<apps/weiyi_android/android/gradle/wrapper/gradle-wrapper.properties>) | 配置或构建元数据
- [apps/weiyi_android/android/settings.gradle.kts](<apps/weiyi_android/android/settings.gradle.kts>) | 配置或构建元数据
- [apps/weiyi_android/lib/app.dart](<apps/weiyi_android/lib/app.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/ffi/testing/in_memory_test_core.dart](<apps/weiyi_android/lib/ffi/testing/in_memory_test_core.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/ffi/weiyi_core_client.dart](<apps/weiyi_android/lib/ffi/weiyi_core_client.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/ffi/weiyi_ffi_bridge.dart](<apps/weiyi_android/lib/ffi/weiyi_ffi_bridge.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/main.dart](<apps/weiyi_android/lib/main.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/models/status_copy.dart](<apps/weiyi_android/lib/models/status_copy.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/models/weiyi_models.dart](<apps/weiyi_android/lib/models/weiyi_models.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/platform/keystore_channel.dart](<apps/weiyi_android/lib/platform/keystore_channel.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/platform/notification_channel.dart](<apps/weiyi_android/lib/platform/notification_channel.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/platform/security_channel.dart](<apps/weiyi_android/lib/platform/security_channel.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/screens/chat_screen.dart](<apps/weiyi_android/lib/screens/chat_screen.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/screens/contact_card_confirm_screen.dart](<apps/weiyi_android/lib/screens/contact_card_confirm_screen.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/screens/contact_detail_screen.dart](<apps/weiyi_android/lib/screens/contact_detail_screen.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/screens/contacts_tab.dart](<apps/weiyi_android/lib/screens/contacts_tab.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/screens/create_group_screen.dart](<apps/weiyi_android/lib/screens/create_group_screen.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/screens/device_data_screen.dart](<apps/weiyi_android/lib/screens/device_data_screen.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/screens/group_details_screen.dart](<apps/weiyi_android/lib/screens/group_details_screen.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/screens/home_shell_screen.dart](<apps/weiyi_android/lib/screens/home_shell_screen.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/screens/me_tab.dart](<apps/weiyi_android/lib/screens/me_tab.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/screens/messages_tab.dart](<apps/weiyi_android/lib/screens/messages_tab.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/screens/my_invite_code_screen.dart](<apps/weiyi_android/lib/screens/my_invite_code_screen.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/screens/onboarding_identity_screen.dart](<apps/weiyi_android/lib/screens/onboarding_identity_screen.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/screens/privacy_settings_screen.dart](<apps/weiyi_android/lib/screens/privacy_settings_screen.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/screens/relay_management_screen.dart](<apps/weiyi_android/lib/screens/relay_management_screen.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/screens/scan_invite_screen.dart](<apps/weiyi_android/lib/screens/scan_invite_screen.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/state/app_controller.dart](<apps/weiyi_android/lib/state/app_controller.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/theme/weiyi_theme.dart](<apps/weiyi_android/lib/theme/weiyi_theme.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/widgets/avatar_badge.dart](<apps/weiyi_android/lib/widgets/avatar_badge.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/widgets/delivery_detail_sheet.dart](<apps/weiyi_android/lib/widgets/delivery_detail_sheet.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/widgets/envelope_fold_mark.dart](<apps/weiyi_android/lib/widgets/envelope_fold_mark.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/widgets/invite_qr_card.dart](<apps/weiyi_android/lib/widgets/invite_qr_card.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/widgets/message_bubble.dart](<apps/weiyi_android/lib/widgets/message_bubble.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/widgets/offline_banner.dart](<apps/weiyi_android/lib/widgets/offline_banner.dart>) | 源码或工程配套文件
- [apps/weiyi_android/lib/widgets/sensitive_auth_gate.dart](<apps/weiyi_android/lib/widgets/sensitive_auth_gate.dart>) | 源码或工程配套文件
- [apps/weiyi_android/pubspec.lock](<apps/weiyi_android/pubspec.lock>) | 源码或工程配套文件
- [apps/weiyi_android/pubspec.yaml](<apps/weiyi_android/pubspec.yaml>) | 配置或构建元数据
- [apps/weiyi_android/screenshots/01_onboarding_dark.png](<apps/weiyi_android/screenshots/01_onboarding_dark.png>) | 图像资源
- [apps/weiyi_android/screenshots/01_onboarding_light.png](<apps/weiyi_android/screenshots/01_onboarding_light.png>) | 图像资源
- [apps/weiyi_android/screenshots/02_messages_dark.png](<apps/weiyi_android/screenshots/02_messages_dark.png>) | 图像资源
- [apps/weiyi_android/screenshots/02_messages_light.png](<apps/weiyi_android/screenshots/02_messages_light.png>) | 图像资源
- [apps/weiyi_android/screenshots/03_direct_chat_dark.png](<apps/weiyi_android/screenshots/03_direct_chat_dark.png>) | 图像资源
- [apps/weiyi_android/screenshots/03_direct_chat_light.png](<apps/weiyi_android/screenshots/03_direct_chat_light.png>) | 图像资源
- [apps/weiyi_android/screenshots/04_group_chat_dark.png](<apps/weiyi_android/screenshots/04_group_chat_dark.png>) | 图像资源
- [apps/weiyi_android/screenshots/04_group_chat_light.png](<apps/weiyi_android/screenshots/04_group_chat_light.png>) | 图像资源
- [apps/weiyi_android/screenshots/05_group_details_dark.png](<apps/weiyi_android/screenshots/05_group_details_dark.png>) | 图像资源
- [apps/weiyi_android/screenshots/05_group_details_light.png](<apps/weiyi_android/screenshots/05_group_details_light.png>) | 图像资源
- [apps/weiyi_android/screenshots/06_group_chat_360dp_200pct_light.png](<apps/weiyi_android/screenshots/06_group_chat_360dp_200pct_light.png>) | 图像资源
- [apps/weiyi_android/scripts/build_android_release.sh](<apps/weiyi_android/scripts/build_android_release.sh>) | 工程脚本
- [apps/weiyi_android/test/accessibility_layout_test.dart](<apps/weiyi_android/test/accessibility_layout_test.dart>) | 源码或工程配套文件
- [apps/weiyi_android/test/app_controller_sync_test.dart](<apps/weiyi_android/test/app_controller_sync_test.dart>) | 源码或工程配套文件
- [apps/weiyi_android/test/chat_and_group_widget_test.dart](<apps/weiyi_android/test/chat_and_group_widget_test.dart>) | 源码或工程配套文件
- [apps/weiyi_android/test/screenshots_golden_test.dart](<apps/weiyi_android/test/screenshots_golden_test.dart>) | 源码或工程配套文件
- [apps/weiyi_android/test/status_copy_test.dart](<apps/weiyi_android/test/status_copy_test.dart>) | 源码或工程配套文件
- [apps/weiyi_android/test/test_fakes.dart](<apps/weiyi_android/test/test_fakes.dart>) | 源码或工程配套文件
- [apps/weiyi_android/test/theme_contrast_test.dart](<apps/weiyi_android/test/theme_contrast_test.dart>) | 源码或工程配套文件
- [crates/weiyi-core/Cargo.toml](<crates/weiyi-core/Cargo.toml>) | 配置或构建元数据
- [crates/weiyi-core/src/client/contacts.rs](<crates/weiyi-core/src/client/contacts.rs>) | 源码或工程配套文件
- [crates/weiyi-core/src/client/groups.rs](<crates/weiyi-core/src/client/groups.rs>) | 源码或工程配套文件
- [crates/weiyi-core/src/client/messaging.rs](<crates/weiyi-core/src/client/messaging.rs>) | 源码或工程配套文件
- [crates/weiyi-core/src/client/mod.rs](<crates/weiyi-core/src/client/mod.rs>) | 源码或工程配套文件
- [crates/weiyi-core/src/client/provision.rs](<crates/weiyi-core/src/client/provision.rs>) | 源码或工程配套文件
- [crates/weiyi-core/src/client/sync.rs](<crates/weiyi-core/src/client/sync.rs>) | 源码或工程配套文件
- [crates/weiyi-core/src/clock.rs](<crates/weiyi-core/src/clock.rs>) | 源码或工程配套文件
- [crates/weiyi-core/src/error.rs](<crates/weiyi-core/src/error.rs>) | 源码或工程配套文件
- [crates/weiyi-core/src/lib.rs](<crates/weiyi-core/src/lib.rs>) | 源码或工程配套文件
- [crates/weiyi-core/src/mls/mod.rs](<crates/weiyi-core/src/mls/mod.rs>) | 源码或工程配套文件
- [crates/weiyi-core/src/models.rs](<crates/weiyi-core/src/models.rs>) | 源码或工程配套文件
- [crates/weiyi-core/src/storage/mls_storage.rs](<crates/weiyi-core/src/storage/mls_storage.rs>) | 源码或工程配套文件
- [crates/weiyi-core/src/storage/mod.rs](<crates/weiyi-core/src/storage/mod.rs>) | 源码或工程配套文件
- [crates/weiyi-core/src/transport/mod.rs](<crates/weiyi-core/src/transport/mod.rs>) | 源码或工程配套文件
- [crates/weiyi-core/tests/core_domain_tests.rs](<crates/weiyi-core/tests/core_domain_tests.rs>) | 源码或工程配套文件
- [crates/weiyi-core/tests/m0_probes.rs](<crates/weiyi-core/tests/m0_probes.rs>) | 源码或工程配套文件
- [crates/weiyi-e2e/Cargo.toml](<crates/weiyi-e2e/Cargo.toml>) | 配置或构建元数据
- [crates/weiyi-e2e/src/bin/weiyi_app_worker.rs](<crates/weiyi-e2e/src/bin/weiyi_app_worker.rs>) | 源码或工程配套文件
- [crates/weiyi-e2e/src/bin/weiyi_crash_worker.rs](<crates/weiyi-e2e/src/bin/weiyi_crash_worker.rs>) | 源码或工程配套文件
- [crates/weiyi-e2e/src/lib.rs](<crates/weiyi-e2e/src/lib.rs>) | 源码或工程配套文件
- [crates/weiyi-e2e/tests/acceptance_t01_t13.rs](<crates/weiyi-e2e/tests/acceptance_t01_t13.rs>) | 源码或工程配套文件
- [crates/weiyi-e2e/tests/ffi_onboarding_chat.rs](<crates/weiyi-e2e/tests/ffi_onboarding_chat.rs>) | 源码或工程配套文件
- [crates/weiyi-e2e/tests/ios_c_bridge_e2e.rs](<crates/weiyi-e2e/tests/ios_c_bridge_e2e.rs>) | 源码或工程配套文件
- [crates/weiyi-e2e/tests/performance_benchmarks.rs](<crates/weiyi-e2e/tests/performance_benchmarks.rs>) | 源码或工程配套文件
- [crates/weiyi-ffi/Cargo.toml](<crates/weiyi-ffi/Cargo.toml>) | 配置或构建元数据
- [crates/weiyi-ffi/build.rs](<crates/weiyi-ffi/build.rs>) | 源码或工程配套文件
- [crates/weiyi-ffi/include/openchat_ios.h](<crates/weiyi-ffi/include/openchat_ios.h>) | 源码或工程配套文件
- [crates/weiyi-ffi/include/weiyi_ffi.h](<crates/weiyi-ffi/include/weiyi_ffi.h>) | 源码或工程配套文件
- [crates/weiyi-ffi/src/android.rs](<crates/weiyi-ffi/src/android.rs>) | 源码或工程配套文件
- [crates/weiyi-ffi/src/ios.rs](<crates/weiyi-ffi/src/ios.rs>) | 源码或工程配套文件
- [crates/weiyi-ffi/src/lib.rs](<crates/weiyi-ffi/src/lib.rs>) | 源码或工程配套文件
- [crates/weiyi-ffi/src/mobile/chat.rs](<crates/weiyi-ffi/src/mobile/chat.rs>) | 源码或工程配套文件
- [crates/weiyi-ffi/src/mobile/mod.rs](<crates/weiyi-ffi/src/mobile/mod.rs>) | 源码或工程配套文件
- [crates/weiyi-ffi/src/mobile/people.rs](<crates/weiyi-ffi/src/mobile/people.rs>) | 源码或工程配套文件
- [crates/weiyi-ffi/src/mobile/qr.rs](<crates/weiyi-ffi/src/mobile/qr.rs>) | 源码或工程配套文件
- [crates/weiyi-ffi/src/mobile_io.rs](<crates/weiyi-ffi/src/mobile_io.rs>) | 源码或工程配套文件
- [crates/weiyi-protocol/Cargo.toml](<crates/weiyi-protocol/Cargo.toml>) | 配置或构建元数据
- [crates/weiyi-protocol/src/capability.rs](<crates/weiyi-protocol/src/capability.rs>) | 源码或工程配套文件
- [crates/weiyi-protocol/src/constants.rs](<crates/weiyi-protocol/src/constants.rs>) | 源码或工程配套文件
- [crates/weiyi-protocol/src/contact_crypto.rs](<crates/weiyi-protocol/src/contact_crypto.rs>) | 源码或工程配套文件
- [crates/weiyi-protocol/src/e2e.rs](<crates/weiyi-protocol/src/e2e.rs>) | 源码或工程配套文件
- [crates/weiyi-protocol/src/error.rs](<crates/weiyi-protocol/src/error.rs>) | 源码或工程配套文件
- [crates/weiyi-protocol/src/identity.rs](<crates/weiyi-protocol/src/identity.rs>) | 源码或工程配套文件
- [crates/weiyi-protocol/src/lib.rs](<crates/weiyi-protocol/src/lib.rs>) | 源码或工程配套文件
- [crates/weiyi-protocol/src/model.rs](<crates/weiyi-protocol/src/model.rs>) | 源码或工程配套文件
- [crates/weiyi-protocol/src/provision.rs](<crates/weiyi-protocol/src/provision.rs>) | 源码或工程配套文件
- [crates/weiyi-protocol/src/samples.rs](<crates/weiyi-protocol/src/samples.rs>) | 源码或工程配套文件
- [crates/weiyi-protocol/src/wire.rs](<crates/weiyi-protocol/src/wire.rs>) | 源码或工程配套文件
- [crates/weiyi-relay/Cargo.toml](<crates/weiyi-relay/Cargo.toml>) | 配置或构建元数据
- [crates/weiyi-relay/src/bench.rs](<crates/weiyi-relay/src/bench.rs>) | 源码或工程配套文件
- [crates/weiyi-relay/src/clock.rs](<crates/weiyi-relay/src/clock.rs>) | 源码或工程配套文件
- [crates/weiyi-relay/src/config.rs](<crates/weiyi-relay/src/config.rs>) | 源码或工程配套文件
- [crates/weiyi-relay/src/http.rs](<crates/weiyi-relay/src/http.rs>) | 源码或工程配套文件
- [crates/weiyi-relay/src/lib.rs](<crates/weiyi-relay/src/lib.rs>) | 源码或工程配套文件
- [crates/weiyi-relay/src/main.rs](<crates/weiyi-relay/src/main.rs>) | 源码或工程配套文件
- [crates/weiyi-relay/src/metrics.rs](<crates/weiyi-relay/src/metrics.rs>) | 源码或工程配套文件
- [crates/weiyi-relay/src/provision.rs](<crates/weiyi-relay/src/provision.rs>) | 源码或工程配套文件
- [crates/weiyi-relay/src/ratelimit.rs](<crates/weiyi-relay/src/ratelimit.rs>) | 源码或工程配套文件
- [crates/weiyi-relay/src/server.rs](<crates/weiyi-relay/src/server.rs>) | 源码或工程配套文件
- [crates/weiyi-relay/src/storage.rs](<crates/weiyi-relay/src/storage.rs>) | 源码或工程配套文件
- [crates/weiyi-relay/src/tls.rs](<crates/weiyi-relay/src/tls.rs>) | 源码或工程配套文件
- [crates/weiyi-relay/tests/log_privacy.rs](<crates/weiyi-relay/tests/log_privacy.rs>) | 源码或工程配套文件
- [crates/weiyi-relay/tests/relay_integration.rs](<crates/weiyi-relay/tests/relay_integration.rs>) | 源码或工程配套文件
- [deploy/CAPACITY_BENCHMARK.md](<deploy/CAPACITY_BENCHMARK.md>) | 项目文档
- [deploy/Dockerfile](<deploy/Dockerfile>) | 源码或工程配套文件
- [deploy/HOME_PRIVATE_NETWORK.md](<deploy/HOME_PRIVATE_NETWORK.md>) | 项目文档
- [deploy/README.md](<deploy/README.md>) | 项目文档
- [deploy/ROLLBACK.md](<deploy/ROLLBACK.md>) | 项目文档
- [deploy/config/relay-n1.toml](<deploy/config/relay-n1.toml>) | 配置或构建元数据
- [deploy/config/relay-n2.toml](<deploy/config/relay-n2.toml>) | 配置或构建元数据
- [deploy/docker-compose.yml](<deploy/docker-compose.yml>) | 配置或构建元数据
- [deploy/scripts/rollback.sh](<deploy/scripts/rollback.sh>) | 工程脚本
- [deploy/scripts/run-bench.sh](<deploy/scripts/run-bench.sh>) | 工程脚本
- [deploy/scripts/self-check.sh](<deploy/scripts/self-check.sh>) | 工程脚本
- [deploy/systemd/weiyi-relay@.service](<deploy/systemd/weiyi-relay@.service>) | 源码或工程配套文件
- [deploy/tls/README-tls.md](<deploy/tls/README-tls.md>) | 项目文档
- [deploy/tls/generate-dev-certs.sh](<deploy/tls/generate-dev-certs.sh>) | 工程脚本
- [docs/acceptance-checklist.md](<docs/acceptance-checklist.md>) | 项目文档
- [docs/adr-001-protocol.md](<docs/adr-001-protocol.md>) | 项目文档
- [docs/api-contract.md](<docs/api-contract.md>) | 项目文档
- [docs/assets/openchat-preview.gif](<docs/assets/openchat-preview.gif>) | 图像资源
- [docs/licenses-and-deps.md](<docs/licenses-and-deps.md>) | 项目文档
- [docs/scope.md](<docs/scope.md>) | 项目文档
- [docs/state-machines.md](<docs/state-machines.md>) | 项目文档
- [docs/threat-model.md](<docs/threat-model.md>) | 项目文档
- [docs/verification-report.md](<docs/verification-report.md>) | 项目文档
- [scripts/check-clean-clone.sh](<scripts/check-clean-clone.sh>) | 工程脚本
- [scripts/lint-ios.sh](<scripts/lint-ios.sh>) | 工程脚本
- [scripts/openssl-android-configure.sh](<scripts/openssl-android-configure.sh>) | 工程脚本
- [scripts/openssl-android-x86.cmd](<scripts/openssl-android-x86.cmd>) | 源码或工程配套文件
- [scripts/package-rust-preview.ps1](<scripts/package-rust-preview.ps1>) | 工程脚本
- [scripts/remote-cargo.sh](<scripts/remote-cargo.sh>) | 工程脚本
- [scripts/remote-flutter.sh](<scripts/remote-flutter.sh>) | 工程脚本
- [scripts/remote-rust-apk.sh](<scripts/remote-rust-apk.sh>) | 工程脚本
- [scripts/update-openchat-paths.sh](<scripts/update-openchat-paths.sh>) | 工程脚本
- [third_party/licenses/Apache-2.0.txt](<third_party/licenses/Apache-2.0.txt>) | 源码或工程配套文件
- [third_party/licenses/MPL-2.0.txt](<third_party/licenses/MPL-2.0.txt>) | 源码或工程配套文件
- [third_party/licenses/jni-sys-0.4.1-LICENSE-MIT.txt](<third_party/licenses/jni-sys-0.4.1-LICENSE-MIT.txt>) | 源码或工程配套文件
- [third_party/licenses/manifest.tsv](<third_party/licenses/manifest.tsv>) | 源码或工程配套文件
- [third_party/licenses/openmls-0.6.0-LICENSE.txt](<third_party/licenses/openmls-0.6.0-LICENSE.txt>) | 源码或工程配套文件
- [third_party/licenses/openmls-0.9.2-LICENSE.txt](<third_party/licenses/openmls-0.9.2-LICENSE.txt>) | 源码或工程配套文件
<!-- paths:end -->
