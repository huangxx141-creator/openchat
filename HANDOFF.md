# OpenChat 交付交接

**当前主客户端入口**：`apps/openchat_android/` + `crates/weiyi-ffi/src/mobile/`。Java 负责系统生命周期、Keystore/认证、相机与渲染；Rust 负责页面、扫码编解码和命令。Flutter 保留为历史对照，不是新 APK 的依赖。当前安装包、验收与未测项统一维护在 [OPENCHAT.md](OPENCHAT.md)。

**返工状态（2026-12-06）：以下表格、APK 摘要、截图和测试计数是上次交付的历史记录，不是当前工作树的验收结果。旧的 `dist/weiyi-release.apk` 使用 Android Debug 证书，不要分发。不要依下文旧发布清单推送或上线。**

> **交接版本**：技术预览版 v1.1（M0–M3 联合验收 + Android 全链路构建 + Android 14 模拟器真包闭环 + 开源发布脱敏收官）
> **仓库状态**：已执行 `git init`（尚未创建初始提交），共 **163** 个可追踪非忽略文件，全仓 PII / 私有环境信息扫描 **0 命中**。

---

## 1. 交付目标与范围边界

- **唯一首版范围**：
  1. **单聊**：邀请制加友，基于双设备 OpenMLS（RFC 9420 / 9750）端到端加密文字聊天。
  2. **群聊**：真实多成员 OpenMLS（TreeKEM）加密群聊，每群上限 **20 个账号**（含群主与待处理邀请预留名额）。
- **严禁越界（已全仓审计确认 0 违规）**：无朋友圈、无图片/文件/语音/音视频通话、无红包、无已读回执、无多端同步、无换机云端找回、无群主转让、无公开群搜索、无外部 URL 跳转、无自制加密原语。

---

## 2. 仓库入口与核心模块清单

| 路径 | 职责与核心入口 | 实测状态 |
| --- | --- | --- |
| `Cargo.toml` / `Cargo.lock` | 5-crate Rust 工作区与 366 个锁定依赖（`rusqlite 0.37.0` 统一对齐） | 已构建并全量通过 |
| `crates/weiyi-protocol/` | Wire DTO（6 字段最小外层信封）、三权分离能力令牌、7 天边界、签名邀请与防回滚路由 | **10/10** 单测通过 |
| `crates/weiyi-relay/` | 独立 HTTPS 驿站进程（Axum + Rustls + SQLite WAL + 墓碑防复活 + 高水位配额 + 限速压测器） | **14/14** 测试通过；`--release` 180s 100 并发/10 封/秒稳态 0 丢失 |
| `crates/weiyi-core/` | 客户端领域核心（OpenMLS 0.9.2 + SQLCipher 同库原子事务、发送/接收崩溃恢复、双驿站收发） | **5/5** 通过（M0 双探针 + 3 项领域集成） |
| `crates/weiyi-ffi/` | C-ABI 动态库、Rust mobile 视图与头文件 `include/weiyi_ffi.h`（不暴露原始私钥） | 历史记录；当前 Rust mobile 测试需按新工作树重新执行 |
| `crates/weiyi-e2e/` | 独立双 HTTPS 驿站 + 独立 SQLCipher DB + 真实崩溃子进程 `weiyi_crash_worker` 验收矩阵与基准 | **T01–T13 13/13** 全过；性能基准全过 |
| `apps/openchat_android/` | 当前 Java Android 平台壳（Keystore、`FLAG_SECURE`、扫码、Rust FFI JSON 视图与预览打包脚本） | 当前 Java 编译、Rust mobile 测试与新包状态待负责人实测填写 |
| `apps/weiyi_android/` | Flutter Android 对照客户端（Material 3、三底栏、Golden 截图、旧桥接） | 历史对照记录；不作为新 Rust APK 构建依赖 |
| `deploy/` | 双节点 N1/N2 HTTPS 部署配置、`Dockerfile`、`docker-compose.yml`（`1 vCPU / 512m`）、`ROLLBACK.md`、`CAPACITY_BENCHMARK.md` 与 4 个运维脚本 | 全部脚本 `bash -n` 通过、TOML 模板校验通过 |
| `scripts/` & `.env.local.example` | 脱敏远端 Rust/旧 Flutter 对照构建调度脚本与配置模板 | 历史记录；真实主机参数只存于被忽略的 `.env.local` |
| `.github/workflows/ci.yml` | GitHub Actions CI（卫生与范围守卫、Rust 全工作区与 mobile 测试、Java 平台壳编译、Flutter 对照检查） | 以当前 CI 实际运行记录为准；不得沿用历史结论 |
| `LICENSE` / `README.md` / `SECURITY.md` / `CONTRIBUTING.md` / `AGENTS.md` / `docs/` | MIT 开源许可、项目文档、安全漏洞披露、贡献指南、架构/威胁模型/ADR/API 契约/许可清单与联合验收报告 | 全量 PII 零命中、6 张 README 预览图链接与 9 组 API JSON 块均核验有效 |

---

## 3. 已验证产物与实测结论汇总

### 3.1 Rust 工作区与驿站压测（exit 0，0 warnings）

- 全工作区回归：`43 passed / 0 failed`（`weiyi-protocol` 10、`weiyi-relay` 14、`weiyi-core` 5、`weiyi-ffi` 1、`weiyi-e2e` T01–T13 13）。
- 量化性能实测（同一台 Windows 11 x64 构建测试机）：
  - 10,000 条本地文字冷启 p95：`2.70 ms`；
  - 100 × 1 KiB 单聊本地落库 p95：`6.74 ms`，双站对端持久化 p95：`76.86 ms`；
  - 3 人群聊（4 副本/条）最后在线设备持久化 p95：`136.36 ms`；20 人满员群聊（38 副本/条）最后在线设备持久化 p95：`1227.77 ms`（0 失败）；
  - 驿站 `--release` 180 秒 100 并发 / 10 封/秒稳态抽样：`completed_cycles=1800`，`lost=0`，`errors=0`，POST/GET/RECEIPT p95 = `6.90 / 2.87 / 4.59 ms`，Peak RSS **`13.08 MiB`**（15 秒不限速余量 `180.31 cycles/s`，Peak RSS `26.13 MiB`）。

### 3.2 Android 原生库、APK 与模拟器实测（exit 0）

- **3-ABI `libweiyi_ffi.so`**（`cargo-ndk 4.1.2` + NDK `26.3.11579264` + `--platform 26 --release`，6 个 C-ABI 符号 `MISSING=` 为空）：
  - `arm64-v8a`：`16,755,520` B（SHA-256 `d1aa757d7df6aa267efa3ea39a39cbdae53a80c24e876273e0d07ef82b620235`）
  - `armeabi-v7a`：`12,091,524` B（SHA-256 `93ce0bf791818329a3d452c72133481a315b585512d86a4f2c34ddb001b06d31`）
  - `x86_64`：`17,063,416` B（SHA-256 `5040e1a330b08ef8f8a4227dd2740de0e2f6e0a9bb3e30ad0418f11d94fdc45d`）
- **Release APK**（已拉回 `.gitignore` 忽略的 `dist/weiyi-release.apk`，内置三架构 `libweiyi_ffi.so`）：
  - 体积：`104,401,612` B（99.6 MiB），SHA-256：`4e0f103b147ad28e68eead5a8c058af8432b1919f3cb46e1d4a8adbf887bf7d6`
- **Debug APK**：体积 `205,445,327` B，SHA-256：`27523bc9ef449dd15e17baa5f7f257219bdf24b14227b3e3a6887a0d24e5620d`
- **Android 14（API 34 `x86_64`）WHPX 模拟器实测通过**：APK 安装成功 → 无锁屏阻断且拒绝静默降级 → `FLAG_SECURE` 实测拦截非 root `screencap` → 开启 PIN 后经真实 `libweiyi_ffi.so` + Android Keystore 创建身份 → `/data/data/im.weiyi.android/no_backup/weiyi_data/weiyi.db` 首 16 字节为随机 SQLCipher 加密盐且全目录金丝雀明文 0 命中 → `am force-stop` 后冷启 725 ms 自动恢复主界面、零崩溃。

---

## 4. 尚未验证项与明确缺口（严禁误判为已完成）

1. **实体 ARM64 多真机联调（第三档 B — 未测）**：当前无物理连接 Android 手机，尚未在实体真机上实测 StrongBox/TEE 硬件密钥库、实体摄像头扫描邀请二维码、不同 OEM 后台保活/Doze、多手机真实蜂窝/Wi-Fi 跨网单聊与群聊。
2. **Linux `1 vCPU / 512 MiB` 容器 30 分钟稳态压测（未满 1800 秒）**：当前 `--release` 压测在 Windows 宿主机回环实跑 180 秒；需在目标 Linux 容器环境执行 1800 秒连续压测并留存 `docker stats` 曲线。
3. **5 名非技术真实用户盲测（第四档 — 未测）**：待真机联调通过后开展。
4. **正式对外发布签名 Keystore**：对外分发前需替换 `apps/weiyi_android/android/app/build.gradle.kts` 中的 debug 签名回退为正式离线 Release Keystore。

---

## 5. 下一步可执行操作清单

### 5.1 提交至已配置的代码托管远端（交接后立即可做）

```bash
# 1. 复查待提交文件清单（确认无 .env.local、无 dist/*.apk、无 *.so/*.db）
git status

# 2. 创建首个开源提交；本文件不伪造仓库 URL，推送前先配置维护者实际提供的远端
git add .
git commit -m "feat: OpenChat Rust core relay FFI and Java Android shell"
# 按实际托管平台文档推送，推送后再以 CI 运行记录为准
```

### 5.2 实体 Android 真机安装与双机联调

新主客户端的包必须先由负责人实际生成并记录校验信息，未生成时不得直接使用 `dist/` 历史 APK 作为新验收包：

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

```bash
# 1. 部署双 HTTPS 自托管驿站 N1 / N2（配置真实域名 TLS 证书与 deploy/.env）
docker compose --env-file deploy/.env -f deploy/docker-compose.yml up -d
./deploy/scripts/self-check.sh "$N1_URL"
./deploy/scripts/self-check.sh "$N2_URL"

# 2. 仅安装上一步实际生成并记录的 APK；不要把 dist/ 历史包当成新主客户端验收包
adb -s "$DEVICE_A" install -r /tmp/openchat-preview.apk
adb -s "$DEVICE_B" install -r /tmp/openchat-preview.apk

# 3. 执行真机联调清单：锁屏门禁 -> 建号 -> 在“我 -> 驿站管理”配置自托管 N1/N2 -> 扫码加友 -> 飞行模式离线补收 -> 建群/移除成员后新文不可读验证
```

### 5.3 Linux `1 vCPU / 512 MiB` 30 分钟正式稳态压测

参见 `deploy/CAPACITY_BENCHMARK.md` 第 2.2 节，使用 `./deploy/scripts/run-bench.sh --duration-secs 1800 --workers 100 --mailboxes 100 --target-rate-per-sec 10 --payload-bytes 1024` 并同步记录 `docker stats`。

### 5.4 驿站回滚入口

若节点升级出现异常，严格按 `deploy/ROLLBACK.md` 执行 `./deploy/scripts/rollback.sh docker relay-n1 "$PREVIOUS_GOOD_TAG" "$N1_URL"`，回滚期间严禁删除密文数据卷。
