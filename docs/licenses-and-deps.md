# OpenChat 依赖与开源许可清单（v1.1）

本文档记录各模块直接依赖及其开源许可边界。所有 Rust 实测锁定版本号均来源于根目录 `Cargo.lock` 与 `x86_64-pc-windows-msvc`（Rust 1.94.1）实测构建输出；Android / Flutter 依赖版本依据 `apps/weiyi_android/pubspec.yaml` / `pubspec.lock` 与 Gradle 配置同步维护，严禁混同未锁定声明与真实锁定结果。

## 1. 许可合规基线

Rust 移动界面新增 `qrcode 0.14.1`（MIT 或 Apache-2.0；关掉默认图像依赖）、`quircs 0.10.3`（MIT）及传递宏 `num-derive 0.4.2`（MIT 或 Apache-2.0）。系统相机仅提交亮度帧给 Rust 在内存里解码；不打包机器学习模型或 WebView。

当前主客户端是 [Rust 页面](../crates/weiyi-ffi/src/mobile/mod.rs) 与 [Android 系统适配层](../apps/openchat_android/src/main/java/im/weiyi/android/MainActivity.java)，编译用 JDK 17、Android SDK 36、Build Tools 36.0.0 和 NDK r26d；不再编入 Flutter 引擎、Kotlin、AndroidX 或 Gradle。系统控件、通知及相机来自设备平台。新打包器把 [第三方许可和通知](../apps/openchat_android/src/main/assets/THIRD_PARTY_NOTICES.txt) 放入 APK 的 `assets/`。以下版本表保留原技术预览的历史记录；正式分发前需复核锁文件、原生嵌入代码与随包声明。

- 依赖许可不全是宽松许可：`hpke-rs`、`hpke-rs-crypto` 与 `hpke-rs-rust-crypto` 的实际锁定版本 `0.7.0` 均在 Cargo 元数据中声明为 `MPL-2.0`。正式分发前需按锁文件复核许可、通知和相应源码提供义务；此表不是法律审查结论。
- 客户端与驿站禁止引入任何未授权闭源协议或第三方闭源分析/追踪 SDK。
- `weiyi-core` 与 `weiyi-relay` 已统一对齐 `rusqlite 0.37.0`（底层 `libsqlite3-sys 0.35.0`），避免工作区合并编译产生 `sqlite3` 原生链接冲突。

### Android 随包通知与源码获取渠道

- `apps/openchat_android/scripts/generate_third_party_notices.sh` 对三个 Android target 的 `cargo tree --locked` 取并集，并从 Cargo 元数据、缓存源码和 `third_party/licenses/manifest.tsv` 生成 [随包通知](../apps/openchat_android/src/main/assets/THIRD_PARTY_NOTICES.txt)。脚本在 `cargo metadata`、任一 target tree、元数据记录或许可证文本缺失时失败退出，不会写出不完整的通知；同一输入下依赖名/版本、来源和许可证文本按稳定排序生成。
- 当前 Android 解析集中有 21 个依赖条目没有可直接读取的包根目录 LICENSE/COPYING/NOTICE（其中 18 个 registry 包、3 个工作区 crate）。它们不再被静默列为 unavailable：`cesu8` 使用其包内 `COPYRIGHT-RUST.txt`，项目清单中其余缺失项使用随仓、来源明确的上游或项目许可证文件，并在通知的 “Source acquisition channels” 中同时列出精确 crates.io 归档地址与上游官方提交/目录。
- `hpke-rs`、`hpke-rs-crypto`、`hpke-rs-rust-crypto` 锁定 `0.7.0` 的 Cargo `license` 字段均为 `MPL-2.0`，不能按 Apache/MIT 记录。APK 的 `assets/THIRD_PARTY_NOTICES.txt` 现在包含完整的 [Mozilla MPL 2.0 正文](https://www.mozilla.org/en-US/MPL/2.0/)，以及三个精确 crate 归档地址和对应 libcrux 上游目录，作为获取该版本源码的实际渠道；对应的随仓文本位于 `third_party/licenses/MPL-2.0.txt`。
- 许可证正文与上游文件仅按官方来源原样随仓保存，不补写或猜测版权人；Apache/MIT/OpenMLS 文件的来源、版本和提交见 `third_party/licenses/manifest.tsv`。这里仅记录工程证据与分发材料，不作法律结论。

## 2. `crates/weiyi-protocol` 实测锁定依赖（已验证通过 10/10 契约单测）

| Crate | 实测锁定版本 | 用途 | 开源许可 |
| --- | --- | --- | --- |
| `base64` | `0.22.1` | 标准 Base64 / Base64Url 编码与解码 | `MIT OR Apache-2.0` |
| `ed25519-dalek` | `2.2.0` | Ed25519 账号身份签名与验签（邀请、路由更新、群邀请防转用） | `BSD-3-Clause` |
| `hpke-rs` / `hpke-rs-crypto` / `hpke-rs-rust-crypto` | `0.7.0` | RFC 9180 Base HPKE（X25519 / HKDF-SHA256 / ChaCha20-Poly1305）加密首次联系人握手敏感载荷 | `MPL-2.0` |
| `hex` | `0.4.3` | SHA-256 摘要与身份指纹十六进制编码 | `MIT OR Apache-2.0` |
| `hmac` | `0.12.1` | 能力令牌与本副本 `ack_token` 的 HMAC-SHA256 签发与校验 | `MIT OR Apache-2.0` |
| `serde` | `1.0.229` | 协议 Wire DTO 与内层负载序列化框架 | `MIT OR Apache-2.0` |
| `serde_json` | `1.0.154` | HTTP JSON 契约编解码 | `MIT OR Apache-2.0` |
| `sha2` | `0.10.9` | 密文摘要、身份指纹派生与 HMAC 底层哈希 | `MIT OR Apache-2.0` |
| `subtle` | `2.6.1` | 常量时间 MAC 标签比对，防时序侧信道 | `BSD-3-Clause` |
| `thiserror` | `2.0.21` | 结构化协议错误定义 | `MIT OR Apache-2.0` |
| `rand_core` | `0.6.4` | 联系人 HPKE 种子与单元测试密钥的系统随机数 | `MIT OR Apache-2.0` |

## 3. `crates/weiyi-core` 与 `crates/weiyi-ffi` 实测锁定依赖（已验证通过 M0 双探针与全量领域/FFI 单测）

| Crate / 原生组件 | 实测锁定版本 | 用途与密码学套件 | 开源许可 |
| --- | --- | --- | --- |
| `openmls` | `0.9.2` | RFC 9420 / RFC 9750 单聊双设备与群聊多成员 MLS 协议核心（`MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519`） | `MIT` |
| `openmls_rust_crypto` | `0.6.0` | OpenMLS 标准 RustCrypto 后端 | `MIT` |
| `openmls_basic_credential` | `0.6.0` | OpenMLS 设备基本凭据实现 | `MIT` |
| `openmls_traits` | `0.6.0` | OpenMLS `StorageProvider` 与密码学抽象 trait | `MIT` |
| `tls_codec` | `0.5.0` | RFC 9420 TLS 风格二进制编解码 | `MIT` |
| `rusqlite`（`bundled-sqlcipher-vendored-openssl`） | `0.37.0` | 客户端 SQLCipher 全库加密存储与 OpenMLS 同库原子事务 | `MIT`（内嵌 SQLCipher 为 `BSD-3-Clause`） |
| `libsqlite3-sys` | `0.35.0` | SQLCipher / SQLite C 绑定层 | `MIT` |
| `openssl-sys` / `openssl-src` | `0.9.118` / `300.6.1+3.6.3` | SQLCipher 底层 AES-256-CBC / HMAC-SHA512 加密引擎（OpenSSL 3.6.3） | `MIT` / `MIT OR Apache-2.0`（OpenSSL 3.6.3 为 `Apache-2.0`） |
| `ed25519-dalek` | `2.2.0` | 账号身份密钥签名、邀请与路由更新验签 | `BSD-3-Clause` |
| `sha2` | `0.10.9` | 安全指纹与密文摘要计算 | `MIT OR Apache-2.0` |
| `reqwest`（`rustls-tls`） | `0.12.28` | HTTPS 驿站同步客户端（纯 Rust TLS） | `MIT OR Apache-2.0` |
| `tokio` | `1.54.1` | 客户端异步网络与定时同步运行时 | `MIT` |
| `zeroize` | `1.9.2` | 密钥字节内存清零（`weiyi-core` 与 `weiyi-ffi` 均启用） | `Apache-2.0 OR MIT` |
| `uuid` | `1.29.3` | 随机邀请号、投递 ID 与业务消息 ID 生成 | `Apache-2.0 OR MIT` |
| `thiserror` | `2.0.21` | 领域层与 FFI 错误类型定义 | `MIT OR Apache-2.0` |

## 4. `crates/weiyi-relay` 实测锁定依赖（已验证通过 M1/WAVE-2 全部 14 项单元、隐私与 HTTPS/压测集成测试）

| Crate | 实测锁定版本 | 用途 | 开源许可 |
| --- | --- | --- | --- |
| `axum` | `0.8.9` | 驿站 4 个 `/v1` HTTP 端点路由与 JSON 处理器 | `MIT` |
| `tokio` | `1.54.1` | 异步网络、后台过期回收与优雅停机运行时 | `MIT` |
| `rusqlite`（`bundled`） | `0.37.0` | 独立 SQLite WAL + `synchronous=FULL` + `secure_delete=ON` 持久化队列（底层 `libsqlite3-sys 0.35.0`） | `MIT` |
| `rustls`（`ring` 后端） | `0.23.48` | 生产环境 TLS 1.2/1.3 HTTPS 服务 | `Apache-2.0 OR ISC OR MIT` |
| `tokio-rustls` | `0.26.6` | Tokio 与 Rustls 异步 TLS 适配层 | `MIT OR Apache-2.0` |
| `hyper` / `hyper-util` | `1.13.0` / `0.1.21` | HTTP/1.1 与 HTTP/2 服务端底层引擎 | `MIT` |
| `reqwest` | `0.12.28` | 驿站集成测试与内嵌基准压测 HTTPS 客户端 | `MIT OR Apache-2.0` |
| `clap` | `4.6.10` | `weiyi-relay` 命令行参数与 `gen-secret` 子命令 | `MIT OR Apache-2.0` |
| `toml` | `0.8.23` | 节点配置文件（`relay-n1.toml` / `relay-n2.toml`）解析 | `MIT OR Apache-2.0` |
| `tracing` / `tracing-subscriber` | `0.1.44` / `0.3.23` | 结构化脱敏 JSON 日志输出（零密文/明文/IP 泄漏） | `MIT` |
| `rcgen`（仅 dev-dep） | `0.13.2` | HTTPS 集成测试动态签发测试 CA 与证书 | `MIT OR Apache-2.0` |

## 5. 历史 Flutter 对照端 `apps/weiyi_android` 的锁定依赖与构建链

> 锁定来源：Dart/Flutter 依赖已通过 Flutter `3.50.2`（channel `stable`，Dart `3.14.2`）执行 `flutter pub get` 实测锁定至 `apps/weiyi_android/pubspec.lock`（共锁定 **36** 个包，锁文件 SDK 约束：`dart >= 3.13.0 < 4.0.0`、`flutter >= 3.29.0`），并已使用 Gradle `9.5.0` / Android Gradle Plugin `9.3.1`（内置 Kotlin `2.4.20`）/ `compileSdk = 36` / `targetSdk = 34` / `minSdk = 26` / NDK `26.3.11579264` 实测打通三架构（`arm64-v8a` / `armeabi-v7a` / `x86_64`）Release 与 Debug APK 构建。

| 依赖包 / 工具链 | 锁定 / 声明版本 | 类别与用途 | 开源许可 |
| --- | --- | --- | --- |
| Flutter SDK / `flutter_localizations` | 实测 `3.50.2`（Dart `3.14.2`，锁文件下限 `flutter >= 3.29.0`） | Android 客户端 UI 框架与中文本地化（SDK 锁定：`flutter` / `flutter_localizations` / `flutter_test`） | `BSD-3-Clause` |
| `ffi` | `2.1.3`（`pubspec.lock` 实测锁定，`direct main`） | Dart C-ABI 调用 `libweiyi_ffi.so` 的 UTF-8 与原生内存管理 | `BSD-3-Clause` |
| `qr_flutter` | `4.1.0`（`pubspec.lock` 实测锁定，`direct main`） | 离线生成 `weiyi:v1:invite:` 二维码视图（传递锁定 `qr 3.0.3`） | `BSD-3-Clause` |
| `mobile_scanner` | `7.5.0`（`pubspec.lock` 实测锁定，`direct main`） | 仅在用户点击“扫一扫”并授权相机权限后挂载的扫码组件（适配 AGP 9 / `compileSdk 36`，传递锁定 `plugin_platform_interface 2.1.8`） | `BSD-3-Clause` |
| `flutter_lints` | `4.0.0`（`pubspec.lock` 实测锁定，`direct dev`） | Dart / Flutter 静态代码规范检查（传递锁定 `lints 4.0.0`） | `BSD-3-Clause` |
| 关键传递 Dart 包 | `intl 0.20.3`、`collection 1.19.1`、`characters 1.4.1`、`meta 1.19.0`、`path 1.9.1`、`vector_math 2.4.4`、`async 2.13.1` 等（共 29 个传递包） | 本地化、集合、字符集、测试框架与平台接口支持 | `BSD-3-Clause` / `MIT` |
| Android Gradle / AGP / Kotlin | Gradle `9.5.0` / AGP `9.3.1` / Kotlin `2.4.20` | Android 构建与 R8 压缩工具链（`compileSdk 36` / `targetSdk 34` / `minSdk 26`） | `Apache-2.0` |
| `androidx.core:core-ktx` | `1.13.1`（`build.gradle.kts` 实测构建通过） | Android 核心安全与通知 API Kotlin 扩展 | `Apache-2.0` |
| `androidx.fragment:fragment-ktx` | `1.8.2`（`build.gradle.kts` 实测构建通过） | `FlutterFragmentActivity` 与 `BiometricPrompt` 宿主支持 | `Apache-2.0` |
| `androidx.biometric:biometric` | `1.1.0`（`build.gradle.kts` 实测构建通过） | 系统生物识别与 `DEVICE_CREDENTIAL` 锁屏凭据认证 | `Apache-2.0` |

## 6. 平台与密码学合规边界说明

- **无自制加密原语**：全部对称加密、密钥协商、TreeKEM 群状态、SQLCipher 页加密与 Ed25519 数字签名均由成熟开源密码学实现承担。
- **Android 无云端备份泄露**：通过 `android:allowBackup="false"`、`fullBackupContent="false"` 与 `dataExtractionRules` 禁止系统备份密文数据库及密钥包裹材料。
- **许可随包发布**：Android 打包脚本 `apps/weiyi_android/scripts/build_android_release.sh` 负责导出完整第三方开源许可声明与 APK SHA-256 校验值随版本归档。
