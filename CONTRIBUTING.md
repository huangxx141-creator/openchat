# 参与贡献指南（CONTRIBUTING.md）

欢迎参与 OpenChat 的开源开发、代码审计、自托管驿站运维改进与文档完善。在提交 Pull Request 之前，请先阅读本指南与仓库根目录的 [AGENTS.md](AGENTS.md)。

## 1. 必须遵守的产品范围与安全红线

1. **坚守首版产品边界**：OpenChat 首版只做两件事——**单聊（双设备 OpenMLS 组）**与**群聊（真实多成员 OpenMLS 组，每群最多 20 个账号含群主与待处理邀请预留名额）**。任何引入朋友圈、富媒体附件、语音/音视频通话、已读回执、公开群搜索、群主转让、荣誉体系或外部 URL 跳转的 PR 将直接关闭。
2. **严禁自写加密原语**：不得自造分组加密、流加密、密钥协商或群密钥树算法；必须使用 OpenMLS、SQLCipher、RustCrypto（`ed25519-dalek`、`sha2`、`hmac`）与 `rustls`。
3. **外层信封最小化**：`crates/weiyi-protocol` 中 `PostEnvelopeRequest` 仅允许 6 个非业务字段并强制 `#[serde(deny_unknown_fields)]`，严禁把昵称、正文、业务 `message_id` 或 E2E 回执放入外层信封或驿站日志。
4. **崩溃安全同库事务**：客户端任何触及 MLS 棘轮推进或消息落库的变更，必须保持 OpenMLS `StorageProvider` 与业务表在同一个 SQLCipher 事务内提交。
5. **去中心化不可回退**：严禁引入必须依赖官方中心服务器才能完成加友、单聊或群聊的逻辑。

## 2. 仓库结构与职责边界

| 目录 | 语言/技术栈 | 职责 |
| --- | --- | --- |
| `crates/weiyi-protocol/` | Rust（纯 Rust，零 C 依赖） | 共享 Wire DTO、三权能力令牌、错误码、邀请/签名路由与内层 E2E 负载 |
| `crates/weiyi-relay/` | Rust (`axum`, `tokio`, `rustls`, `rusqlite`) | 独立 HTTPS 密文暂存驿站与嵌入式多实例测试库 |
| `crates/weiyi-core/` | Rust (`openmls`, `rusqlite`/SQLCipher, `reqwest`) | 客户端领域核心、状态机、双驿站收发与故障注入 |
| `crates/weiyi-ffi/` | Rust (`cdylib`/`staticlib`) + C 头文件 | 面向 Android JNI 与 iOS C-ABI 的桥接及共享移动视图（零私钥暴露） |
| `crates/weiyi-e2e/` | Rust | T01–T13 多进程/双 HTTPS 驿站端到端验收矩阵、iOS C-ABI E2E 与性能基准 |
| `apps/openchat_android/` | Java + Android SDK | 当前 Android 平台壳（0.2.1）、Keystore/认证、扫码桥接与预览打包 |
| `apps/openchat_ios/` | Swift (UIKit) + Xcode | 当前 iPhone 平台壳（0.1.0）、Keychain/认证、相机亮度帧扫码与 XCTest |
| `apps/weiyi_android/` | Flutter (Dart) + Kotlin (AndroidKeyStore) | 历史对照客户端、Widget/Golden 回归测试，不参与 Rust APK 构建 |
| `deploy/` | Docker / systemd / Shell | 双节点 N1/N2 HTTPS 部署、TLS 自检、回滚 SOP 与压测脚本 |
| `docs/` | Markdown + Mermaid | 架构、威胁模型、ADR、状态机、API 契约、许可与验收报告 |

## 3. 本地开发与测试流程

### 3.1 Rust 工作区测试

依赖环境：Rust stable（使用支持当前 Cargo.lock 的版本；本轮宿主测试为 1.95.0）、C 编译器、Perl（供 `openssl-src` 构建 SQLCipher 底层 OpenSSL）。在 Windows MSVC 环境下还需安装 NASM 与完整 Perl（如 Strawberry Perl）。

```bash
# 运行全部单元测试、M0 探针与 T01–T13 双 HTTPS 驿站端到端验收矩阵
cargo test --workspace -- --skip m3_quantitative_performance_suite --test-threads=1

# 运行量化性能与并发驿站基准测试
cargo test -p weiyi-e2e --test performance_benchmarks -- --nocapture

# 构建发布版独立驿站可执行文件
cargo build --release -p weiyi-relay --bin weiyi-relay
```

> 可选远程构建：如果开发机希望把 Rust/Flutter/Android 编译卸载到局域网构建机，可在本地新建被 `.gitignore` 忽略的 `.env.local` 配置 `WEIYI_REMOTE_HOST` 与 `WEIYI_REMOTE_BUILD_ROOT`，再通过 `scripts/remote-cargo.sh` 或 `scripts/remote-flutter.sh` 执行，**严禁将任何私有机名、IP、用户名或本机路径提交到 git**。

远程 Android 冷构建必须使用新的 slot。`scripts/remote-cargo.sh` 不接受其他 slot 的 OpenSSL 构建目录，始终按 `Cargo.lock` 中锁定的 `openssl-src` 重新解析，避免跨目标或跨版本复用缓存。

### 3.2 当前 Java Android 平台壳

依赖环境：OpenJDK 17、Android SDK 36（`android.jar` 与 Build Tools 36.0.0）、Android NDK `26.3.11579264`、三个 Rust Android target 与 `cargo-ndk`。Android 原生库使用专用 `android-size` profile（`opt-level=z`、LTO、单 codegen unit、符号剥离）；宿主机 release profile 不受影响。

```bash
export OPENSSL_SRC_PERL="$PWD/scripts/openssl-android-configure.sh"
cargo ndk -t arm64-v8a -t armeabi-v7a -t x86_64 --platform 26 \
  -o /tmp/openchat-jni build --profile android-size --locked -p weiyi-ffi --lib
python3 apps/openchat_android/build_preview.py \
  --jni /tmp/openchat-jni \
  --strip "$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-strip" \
  --debug-keystore "$HOME/.android/debug.keystore" \
  --out /tmp/openchat-preview.apk
```

### 3.3 当前 iPhone UIKit 平台壳（macOS + Xcode）

依赖环境：macOS、Apple 官方 Xcode（含 `iphoneos` 与 `iphonesimulator` SDK）、Rust iOS targets（`aarch64-apple-ios`、`aarch64-apple-ios-sim`，Intel 另需 `x86_64-apple-ios`）。详细说明见 [apps/openchat_ios/README.md](apps/openchat_ios/README.md)。

```bash
bash scripts/lint-ios.sh
bash apps/openchat_ios/qa/bridge-smoke.sh
bash apps/openchat_ios/qa/bridge-e2e.sh
```

### 3.4 Flutter 对照客户端检查

```bash
cd apps/weiyi_android
flutter pub get
flutter analyze
flutter test
```

### 3.5 Shell 脚本与配置自检

```bash
bash -n deploy/scripts/*.sh deploy/tls/*.sh apps/openchat_android/scripts/*.sh apps/openchat_ios/build-rust.sh apps/openchat_ios/qa/*.sh apps/weiyi_android/scripts/*.sh scripts/*.sh
```

## 4. 提交 Pull Request 检查清单

- [ ] 改动严格符合 [docs/scope.md](docs/scope.md) 边界，未引入越界功能或自制加密。
- [ ] 修改协议字段或错误码时同步更新 `crates/weiyi-protocol` 单元测试与 [docs/api-contract.md](docs/api-contract.md)。
- [ ] 新增或升级依赖时同步更新 [docs/licenses-and-deps.md](docs/licenses-and-deps.md)，确认许可兼容。
- [ ] 已真实运行受影响的自动化测试并附上精确命令与退出码；未在当前环境实测的部分（如真机联调）须诚实标明“未测”。
- [ ] 提交前确认未混入 `.env.local`、私钥/证书/描述文件（`.p12`/`.mobileprovision`）、临时 `.db`/`.apk`/`.ipa`/`.xcarchive`/`.so`/`.a` 文件，以及个人 Apple Team ID、本机路径、内网 IP 或主机名等隐私信息。
