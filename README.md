<div align="center">

<img src="apps/openchat_ios/Resources/Assets.xcassets/AppIcon.appiconset/OpenChat.png" alt="OpenChat Icon" width="76" />

# OpenChat

**面向熟人圈层与 ≤20 人小团队的去中心化、邀请制、端到端加密纯文字聊天软件**  
*共享 Rust 核心（OpenMLS + HPKE + SQLCipher） · 零 Flutter / 零 WebView · 5.03 MiB 原生 Android & 4.41 MiB 原生 iOS*

**简体中文** · [English](README.en.md) · [Русский](README.ru.md) · [日本語](README.ja.md)

[![OpenChat CI](https://github.com/huangxx141-creator/openchat/actions/workflows/ci.yml/badge.svg)](https://github.com/huangxx141-creator/openchat/actions/workflows/ci.yml)
[![OpenChat iOS](https://github.com/huangxx141-creator/openchat/actions/workflows/ios.yml/badge.svg)](https://github.com/huangxx141-creator/openchat/actions/workflows/ios.yml)
[![Pre-Release](https://img.shields.io/github/v/release/huangxx141-creator/openchat?include_prereleases&color=17675E)](https://github.com/huangxx141-creator/openchat/releases/tag/v0.2.1-preview)
[![License: MIT](https://img.shields.io/badge/License-MIT-17675E.svg)](LICENSE)
[![E2E: OpenMLS RFC 9420](https://img.shields.io/badge/E2E-OpenMLS%20RFC%209420-17675E.svg)](docs/adr-001-protocol.md)
[![Android ARM64](https://img.shields.io/badge/Android%20ARM64-5.03%20MiB-17675E.svg)](https://github.com/huangxx141-creator/openchat/releases/tag/v0.2.1-preview)
[![iOS Native](https://img.shields.io/badge/iOS%20Native-4.41%20MiB-17675E.svg)](https://github.com/huangxx141-creator/openchat/releases/tag/v0.2.1-preview)

<br />

<img src="docs/assets/openchat-preview.gif" alt="OpenChat Android & iOS Technical Preview" width="840" />

[下载内测包（Android APK / iOS 归档）](https://github.com/huangxx141-creator/openchat/releases/tag/v0.2.1-preview) · [主任务书与验收索引](OPENCHAT.md) · [自建双 HTTPS 驿站](deploy/README.md) · [威胁模型](docs/threat-model.md) · [iOS 运行说明](apps/openchat_ios/README.md)

</div>

---

OpenChat 致力于把端到端加密通信回归最克制、可审计的本质：**本地生成身份、单聊与最多 20 人群聊统一采用标准 MLS（RFC 9420 / RFC 9750）加密、通过可完全替换的自托管 HTTPS 哑驿站实现 7 天内离线补收，且关闭全部官方节点后仍可独立运行**。

> **品牌与兼容标识说明**：当前产品品牌为 **OpenChat**。仓库中的 `weiyi-*` crate、`weiyi-relay`、`weiyi:v1:invite:`、`WEIYI_*` 等标识是原微驿/WeiYi 的兼容协议与部署标识，继续保留且不代表当前产品名称。

> **技术预览安全提示**：当前 `v1.1`（Android `0.2.1` / iOS `0.1.0`）为技术预览版，**尚未经过独立第三方密码学审计，也尚未完成跨网多台实体真机与非技术用户盲测**；首版每账号仅支持单台活动设备（Android 或 iPhone，不支持多端同时在线）且不提供云端找回。本仓库用于加密通信工程研究、自托管双驿站实验与受控内测，请勿将其用于对人身安全有高危依赖的生产场景。使用或部署前请务必阅读 [SECURITY.md](SECURITY.md) 与 [docs/threat-model.md](docs/threat-model.md)。

---

## 项目开发目的 / Project Purpose / Назначение проекта / 開発の目的

- **简体中文 — 这个项目到底是用来干什么的？**
  OpenChat 是一个面向熟人与 **≤20 人小团队**的**去中心化、邀请制、端到端加密纯文字通信工具与工程参考实现**。它解决的核心问题是：**在不绑定手机号、不读取通讯录、不依赖任何单一中心化官方服务器的前提下，如何把「和一个人私聊」与「和最多 20 个人群聊」这两件最基础的事做得干净、可审计且崩溃安全。** 协议层统一采用标准 **MLS（RFC 9420 / RFC 9750，OpenMLS）** 与 **SQLCipher 同库原子事务**，配合可完全自行架设与替换的**双 HTTPS 哑驿站（7 天硬到期自动销毁、三权分离能力令牌、墓碑防重放复活）**，确保断网重连、进程强杀重启、单节点故障以及群成员进出（前向保密与移除后隔离）时消息只送达该收的人；工程层用一套共享 Rust 核心与移动视图层同时驱动 **Android 原生 Java 壳（0.2.1）** 与 **iPhone 原生 UIKit 壳（0.1.0）**，零 Flutter、零 WebView、零广告遥测、零朋友圈/公开群广场等社交噪音，将安装包控制在 **~5 MiB** 量级。
- **English — Why OpenChat Exists ([Full English README](README.en.md))**
  OpenChat is an **invite-only, decentralized, end-to-end encrypted text messenger and systems-engineering reference implementation** built for close acquaintances and small groups of up to **20 accounts**. It requires no phone number, harvests no address book, and depends on zero official central servers. Instead of piling on social feeds, public directories, media bloat, or telemetry, it focuses on doing two things right: **1-on-1 direct chat** and **≤20-member group chat** over real **RFC 9420/9750 OpenMLS** groups with **crash-atomic SQLCipher persistence** and **self-hostable dual HTTPS dumb relays** (7-day hard expiry, `Read`/`Write`/`Ack` capability separation, anti-resurrection tombstones), delivered through ~5 MiB native Android (`Java`) and iPhone (`Swift/UIKit`) thin shells sharing one Rust core (zero Flutter, zero WebView). *Status: unaudited technical preview for engineering verification and self-hosted experimentation.*
- **Русский — Зачем создан этот проект ([Полное описание на русском](README.ru.md))**
  OpenChat — это **децентрализованный текстовый мессенджер со сквозным шифрованием по приглашениям и эталонная инженерная реализация** для круга знакомых и малых групп до **20 участников**. Проект создан без привязки к номеру телефона, без доступа к адресной книге и без обязательных центральных серверов: он решает ровно две задачи — **личные диалоги (1-на-1)** и **групповые чаты до 20 человек** на базе протокола **OpenMLS (RFC 9420/9750)**, атомарного локального хранилища **SQLCipher** и заменяемых самохостируемых **HTTPS-узлов («слепых» реле с жёстким сроком хранения 7 суток и раздельными токенами `Read`/`Write`/`Ack`)**. Общее ядро на Rust работает с тонкими нативными оболочками Android (`Java`) и iPhone (`UIKit`) объёмом ~5 МиБ без Flutter, WebView, лент новостей и телеметрии. *Статус: техническое превью без независимого криптоаудита.*
- **日本語 — このプロジェクトは何のために作られたのか（[日本語版 README 全文](README.ja.md)）**
  OpenChat は、親しい知人や **最大 20 名までの小規模グループ**向けに設計された、**招待制・分散型・エンドツーエンド暗号化（E2E）テキスト専用メッセンジャーおよびその技術リファレンス実装**です。電話番号登録・連絡先アップロード・公式中央サーバーへの依存を一切排し、タイムライン（モーメンツ）や公開グループ検索、広告・テレメトリを完全に省いて、**「1対1のチャット」と「最大20人のグループチャット」の2つだけを堅牢かつ監査可能に実装すること**を目的としています。**OpenMLS（RFC 9420/9750）** と **SQLCipher 同一トランザクション**、自己ホスト可能な **二重化 HTTPS ダムリレー（7日間固定期限・`Read`/`Write`/`Ack` 権限分離）**、そして Flutter / WebView を使わない共通 Rust コア＋Android（Java）/ iPhone（UIKit）ネイティブ薄層シェル（約 5 MiB）で構成されています。*※本バージョンは第三者暗号監査前の技術プレビューです。*

---

## 核心特性

- **和一个人私聊（单聊）**：通过短时单次使用的二维码或邀请口令（`weiyi:v1:invite:`，严禁跳转外部 URL）核对身份指纹建链，底层采用 2 台已验证设备组成的真实 OpenMLS 组。
- **和一群人聊天（群聊）**：仅从已验证联系人建群，基于真实多成员 OpenMLS 组实现**单次组加密 + 发送时冻结 `RecipientSnapshot`（排除发送者）扇出**；每群硬上限 **20 个账号**（含群主与待处理邀请预留名额）。新成员无法解密入群前旧文，被移除或退群成员无法解密新 Epoch 消息。
- **崩溃安全与同库原子事务**：OpenMLS `StorageProvider` 与业务表共享同一个 **SQLCipher** 加密数据库；发送与接收均在单 SQLCipher 事务内原子提交，进程在加密后发送前、落库前、落库后 ACK 前任意位置崩溃重启均不丢消息、不重复未读、不导致棘轮分叉。
- **去中心化与可替换双驿站（Relay）**：内置推荐节点可彻底删除；收件节点列表经收件方 Ed25519 签名并携带单调递增版本号防回滚；支持双独立自托管 HTTPS 驿站（N1/N2）容灾，单站停机时另一站仍可完成离线补收。
- **哑驿站与 7 天硬到期防复活**：外层信封仅含 6 个非业务字段（`version`, `delivery_id`, `mailbox_handle`, `expires_at_ms`, `payload_len`, `ciphertext_b64`），严格禁止明文正文、昵称、业务消息 ID 与 E2E 回执；`Read` / `Write` / `Ack` 能力令牌三权分离；最长寄存 7 天永不续期；签收后立删密文并写入不含正文的墓碑至原到期防止重放复活；高水位满盘拒新绝不挤掉未到期旧信。
- **Android 原生安全护栏**：32 字节随机 SQLCipher 数据密钥由 Android Keystore 使用 AES-256-GCM 包裹；敏感页面调用系统锁屏凭据验证，未设置安全锁屏时阻断。禁用云备份（`allowBackup=false`）、启用 `FLAG_SECURE`、通知隐藏正文。新客户端不承诺特定机型可用指纹或人脸验证。
- **iPhone 原生安全护栏**：32 字节随机 SQLCipher 数据密钥存入设备专属、要求设置锁屏密码的 iOS Keychain（`kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly`，禁用同步），无锁屏密码不开库、已有数据库但缺钥时严格阻断不重建；数据目录启用 `FileProtectionType.complete` 并排除备份（`isExcludedFromBackup=true`）；切后台与录屏/镜像时遮盖界面并关闭数据库句柄，通知隐藏正文（普通系统截图无法禁止）。

### 明确不做（首版范围红线）

- 严禁朋友圈（无入口、无数据表、无 API、无占位）
- 不做图片、文件、语音、音视频通话、红包、荣誉排行、小程序
- 不做已读回执（仅保留端到端设备持久化回执，群聊按冻结快照展示 `X/Y 台成员设备已收到`）
- 不做多端同时在线、换机云端找回、群主转让或公开群搜索

### 诚实安全与元数据边界

- **不宣称群关系匿名**：驿站虽然无法读取消息内容，但仍可观察外层 `mailbox_handle`、`payload_len`、投递/拉取时间与群扇出节奏（默认日志禁止记录密文、明文、用户标识与来源 IP）。
- **已送达对方设备的记录不可撤回**：拉黑、移除群成员或“删除本机记录”不会清除对方设备已保存的历史记录。
- 详细边界与剩余风险见 [docs/threat-model.md](docs/threat-model.md) 与 [SECURITY.md](SECURITY.md)。

---

## 系统架构

```mermaid
flowchart TB
    UI["OpenChat Java Android UI (apps/openchat_android)"]
    KS["AndroidKeyStore + DEVICE_CREDENTIAL"]
    IOS["OpenChat UIKit iOS UI (apps/openchat_ios)"]
    KC["iOS Keychain (WhenPasscodeSetThisDeviceOnly) + LocalAuthentication"]
    FFI["C-ABI / JNI FFI 层 (crates/weiyi-ffi, 零私钥暴露)"]
    CORE["Rust 领域核心 (crates/weiyi-core)"]
    MLS["OpenMLS (RFC 9420/9750) 单聊双设备组 + 群聊多成员组"]
    DB["SQLCipher 全库加密 (OpenMLS 与业务表同库原子事务)"]
    PROTO["共享协议契约层 (crates/weiyi-protocol, 纯 Rust)"]
    N1["独立 HTTPS 驿站 N1 (crates/weiyi-relay, SQLite WAL)"]
    N2["独立 HTTPS 驿站 N2 (crates/weiyi-relay, SQLite WAL)"]

    UI -.旧 Flutter 对照实现.-> REF["apps/weiyi_android (reference only)"]
    UI --> KS
    UI --> FFI
    IOS --> KC
    IOS --> FFI
    FFI --> CORE
    CORE --> MLS
    CORE --> DB
    CORE -.共享 Wire DTO / 能力令牌 / 错误码.-> PROTO
    N1 -.共享 Wire DTO / 能力令牌 / 错误码.-> PROTO
    N2 -.共享 Wire DTO / 能力令牌 / 错误码.-> PROTO
    CORE -- "HTTPS + Read/Write/Ack 能力令牌 (6 字段不透明信封)" --> N1
    CORE -- "HTTPS + Read/Write/Ack 能力令牌 (双站副本容灾)" --> N2
```

---

## 仓库目录结构

| 路径 | 说明 |
| --- | --- |
| `crates/weiyi-protocol/` | 共享协议契约层（Wire DTO、三权能力令牌、错误码、邀请/签名路由、内层 E2E 负载与 JSON 样本） |
| `crates/weiyi-relay/` | 独立 Rust HTTPS 驿站服务（`/v1` 四端点、SQLite WAL、7 天到期、防复活墓碑、高水位配额与内置压测） |
| `crates/weiyi-core/` | Rust 客户端领域核心（OpenMLS + SQLCipher 同库事务、状态机、双站同步、路由防回滚与故障注入） |
| `crates/weiyi-ffi/` | Rust C-ABI / JNI 封装、共享移动端视图（`src/mobile/`）与头文件 `include/weiyi_ffi.h`、`include/openchat_ios.h` |
| `crates/weiyi-e2e/` | T01–T13 多进程 / 双 HTTPS 驿站全矩阵端到端验收测试、iOS C-ABI 端到端测试与量化性能基准 |
| `apps/openchat_android/` | 当前主 Android 平台壳（Java，0.2.1）、Keystore/安全认证、摄像头扫码、资源与 Rust FFI 预览打包脚本 |
| `apps/openchat_ios/` | 当前 iPhone 原生平台壳（Swift / UIKit，0.1.0）、Keychain/设备认证、相机亮度帧扫码、Xcode 工程与 XCTest |
| `apps/weiyi_android/` | 保留的 Flutter 对照客户端、亮暗主题、无障碍组件、Widget/Golden 测试与旧打包脚本；不属于当前 Rust APK 构建依赖 |
| `deploy/` | 双节点 N1/N2 HTTPS 部署包（非 root Dockerfile、docker-compose、systemd、TLS 自检、回滚 SOP 与压测脚本） |
| `docs/` | 架构、威胁模型、ADR、状态机、API 契约、依赖许可与验收报告 |
| `.github/workflows/ci.yml` | GitHub Actions Linux 自动化校验（卫生守卫、Rust 全仓与移动视图测试、Java 平台壳编译与 APK 预算、Flutter 对照） |
| `.github/workflows/ios.yml` | GitHub Actions macOS 自动化校验（Swift C-ABI 烟测与双驿站 E2E、无签名 iPhone 真机链接与分发检查、模拟器 XCTest） |

---

## 快速构建与测试

### 1. Rust 全仓测试（含 M0 双探针与 T01–T13 双 HTTPS 驿站端到端矩阵）

前置依赖：Rust stable（本轮宿主测试为 1.95.0；不以 Edition 2024 的最低版本代替锁文件要求）、C 编译器与完整 Perl（用于 `bundled-sqlcipher-vendored-openssl` 构建 OpenSSL；Windows MSVC 还需 NASM 与 Strawberry Perl）。

```bash
# 运行全部 5 个 crate 的单元测试、M0 双探针及 T01–T13 端到端验收测试
cargo test --workspace -- --skip m3_quantitative_performance_suite --test-threads=1

# 运行本地 10k 冷启、单聊/群聊扇出与并发驿站性能基准
cargo test -p weiyi-e2e --test performance_benchmarks -- --nocapture

# 构建独立驿站发布版二进制
cargo build --release -p weiyi-relay --bin weiyi-relay
```

> 可选远程卸载构建：如需将重型 Rust 编译或旧 Flutter 对照构建委托给局域网构建机，可在项目根目录创建 `.env.local`（已被 `.gitignore` 忽略）配置 `WEIYI_REMOTE_HOST` 与 `WEIYI_REMOTE_BUILD_ROOT`，然后使用对应脚本。新 Java 平台壳的主构建不以 Flutter 脚本为依赖。

远程 Android 构建按 `Cargo.lock` 解析 `openssl-src`，不会复用其他 slot 的 OpenSSL 安装目录；因此可用全新 slot 做无缓存冷构建。`WEIYI_REMOTE_BUILD_ROOT` 只应指向构建机上的私有目录。

### 2. 当前主客户端：Java 平台壳 + Rust FFI

`apps/openchat_android/` 是当前主 Android 客户端，`crates/weiyi-ffi/src/mobile/` 是其平台无关移动视图层。它不依赖 Flutter 或 Gradle 来编译 Rust 核心。当前工作树是否已生成新 APK 必须以交接人实际执行的命令和产物记录为准；本 README 不预填通过结论。

```bash
# 编译 Rust FFI（需 Android targets 与 cargo-ndk）
export OPENSSL_SRC_PERL="$PWD/scripts/openssl-android-configure.sh"
cargo ndk -t arm64-v8a -t armeabi-v7a -t x86_64 --platform 26 \
  -o /tmp/openchat-jni build --profile android-size --locked -p weiyi-ffi --lib

# 编译 Java 平台壳并生成内部预览包（仅使用已有 debug keystore，不生成替代密钥）
python3 apps/openchat_android/build_preview.py \
  --jni /tmp/openchat-jni \
  --strip "$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-strip" \
  --debug-keystore "$HOME/.android/debug.keystore" \
  --out /tmp/openchat-preview.apk
```

验收时另行记录 `javac`/Android SDK 版本、三 ABI、签名、SHA-256、安装设备与结果。debug 预览包不是正式发行包。

### 3. iPhone 原生客户端：UIKit 平台壳 + Rust FFI

`apps/openchat_ios/` 是 iOS 16+ 原生客户端（当前 `0.1.0`），与 Android 共用 `crates/weiyi-ffi/src/mobile/` 与核心协议，不含 Flutter 或 WebView。完整构建、签名与试用步骤见 [apps/openchat_ios/README.md](apps/openchat_ios/README.md)：

```bash
# macOS 宿主机快速校验 C-ABI 桥接与双 HTTPS 驿站端到端流转
bash apps/openchat_ios/qa/bridge-smoke.sh
bash apps/openchat_ios/qa/bridge-e2e.sh
bash scripts/lint-ios.sh
```

### 4. Flutter 对照客户端（不作为 Rust APK 构建依赖）

前置依赖：Flutter `stable`（已锁定并实测 `3.50.2` / Dart `3.14.2`，锁文件下限 `flutter >= 3.29.0`、`dart >= 3.13.0`）、OpenJDK 17、Android SDK 36（`compileSdk 36` / `targetSdk 34` / `minSdk 26`、Gradle `9.5.0` / AGP `9.3.1`）、Android NDK `26.3.11579264`、Rust Android Targets（`aarch64-linux-android`、`armv7-linux-androideabi`、`x86_64-linux-android`）与 `cargo-ndk`。

```bash
cd apps/weiyi_android
flutter pub get
flutter analyze
flutter test

# 旧 Flutter 代码仅作回归对照。现行 Rust 测试包使用上一节构建器。
```

### 当前客户端界面

下图均来自 Android 14 模拟器。隔离测试应用使用主客户端相同的原生控件和示例消息，没有联网、用户数据库或私钥；未关闭正式客户端的防截屏保护。

| 亮色 · 360dp | 深色 · 360dp | 系统字号 200% · 412dp |
| :---: | :---: | :---: |
| ![群聊亮色](apps/openchat_android/screenshots/group-light.png) | ![群聊深色](apps/openchat_android/screenshots/group-dark.png) | ![群聊大字号](apps/openchat_android/screenshots/group-large.png) |

> [交互探针](apps/openchat_android/qa/RendererProbe.java)可用于复查。iPhone 端模拟器消息页与合成群聊截图见 [apps/openchat_ios/screenshots/messages-release-simulator.png](apps/openchat_ios/screenshots/messages-release-simulator.png) 与 [apps/openchat_ios/screenshots/group-synthetic.png](apps/openchat_ios/screenshots/group-synthetic.png)。旧 Flutter 视觉基线另存于 `apps/weiyi_android/screenshots/`，不作为当前客户端的证据。

### 5. 双节点自托管 HTTPS 驿站部署（N1 / N2）

OpenChat 不强制绑定任何官方驿站，任何个人或小团队均可在两台独立 VPS（1 vCPU / 512 MiB 起步）上部署 N1 / N2 节点：

```bash
# 1. 生成节点能力令牌签名主密钥
cargo run --release -p weiyi-relay --bin weiyi-relay -- gen-secret

# 2. 按 deploy/README.md 配置 TLS 证书与 deploy/config/relay-n1.toml / relay-n2.toml
# 3. 启动双节点（非 root UID 10001、只读根文件系统、显式无默认密文备份卷）
docker compose -f deploy/docker-compose.yml up -d

# 4. 分别对 N1 / N2 运行公网 HTTPS、TLS 证书有效期与脱敏健康端点自检（本地自签 CA 可附加 --ca-cert <CA_PEM_PATH>）
./deploy/scripts/self-check.sh https://relay-n1.example.org
./deploy/scripts/self-check.sh https://relay-n2.example.org
```

详见 [deploy/README.md](deploy/README.md)、家庭内网接入说明 [deploy/HOME_PRIVATE_NETWORK.md](deploy/HOME_PRIVATE_NETWORK.md)、滚动回滚指南 [deploy/ROLLBACK.md](deploy/ROLLBACK.md) 与容量压测指南 [deploy/CAPACITY_BENCHMARK.md](deploy/CAPACITY_BENCHMARK.md)。

### 清洁检出自检

在准备提交或发布前，使用一个没有 `.env.local`、`dist/`、`target/` 和 Android 构建缓存的 clean clone 执行：

```bash
bash scripts/check-clean-clone.sh
```

该检查会拒绝已跟踪的 APK、原生库、数据库、密钥材料、私有主机路径或内网地址，并验证 `OPENCHAT.md` 的路径索引。`dist/` 中的本机历史 APK 不属于源码分发，也不应被当作仓库下载链接。

---

## 文档导航

| 文档 | 内容摘要 |
| --- | --- |
| [范围与红线](docs/scope.md) | 首版功能清单、硬上限、显式排除项、去中心化判据与数据模型 |
| [威胁模型](docs/threat-model.md) | 资产分级、TH-01–TH-12 缓解措施、MLS 元数据边界与剩余风险 |
| [协议架构决策 ADR-001](docs/adr-001-protocol.md) | 统一 OpenMLS + SQLCipher 同库原子事务、单次组加密与替代方案对比 |
| [状态机设计](docs/state-machines.md) | 7 张 Mermaid 状态图（投递、冻结快照、驿站墓碑、信任、群成员、崩溃恢复、路由防回滚） |
| [传输与内层契约](docs/api-contract.md) | `/v1` 四端点冻结规范、三权能力令牌、7 天边界、结构化错误码与 JSON 样本 |
| [依赖与许可清单](docs/licenses-and-deps.md) | Rust、Java Android 主壳与 Flutter 对照依赖版本、用途与开源许可汇总 |
| [验收检查清单](docs/acceptance-checklist.md) | 四档证据纪律、M0–M3 门槛、T01–T13 验收矩阵与终局三问 |
| [M3 联合验收报告](docs/verification-report.md) | 实测构建/测试命令、T01–T13 证据、量化性能数据与四档完成状态 |
| [安全政策](SECURITY.md) | 技术预览定位、非保证边界与负责任漏洞披露流程 |
| [贡献指南](CONTRIBUTING.md) | 工程红线、本地构建/测试步骤与 PR 审查清单 |

## 开源许可

本项目代码采用 [MIT License](LICENSE) 开源（各子 crate 与第三方依赖许可详见 [docs/licenses-and-deps.md](docs/licenses-and-deps.md)）。
