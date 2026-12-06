# OpenChat 技术预览版联合验收报告

> 本文件保存原 Flutter 技术预览的验收记录。当前 Rust 客户端、最新 APK 与本轮证据见 [OpenChat 主任务书](../OPENCHAT.md)。

## 2026-12-06 品牌更名与覆盖升级

当前测试包 `dist/OpenChat-0.1.0-test-2.apk`（205957799 字节，SHA-256 `eb8815f41e86dd73e82371032c0856c6b00d103380f258b4343b4611c60c6acb`）。APK 名称为 `OpenChat`，应用 ID 仍为 `im.weiyi.android.preview`，版本 `0.1.0-test`，versionCode 从 1 升为 2，签名证书不变。三架构核心库与本轮编译并去除符号后的文件逐字节一致。

Rust 工作区 53 项与 Flutter 42 项全部通过，Flutter 静态分析无问题；重新渲染并检查了亮、暗两张建号页截图。Android 14 x86_64 模拟器中先安装上一版并建号，再覆盖安装此包：冷启动后直接进入消息页，安全指纹与升级前一致。系统设置内原通知渠道的名称已变为「OpenChat 新消息提醒」。以下保留此前构建的原名、文件名与数据，不作为新包的真机联调证明。

## 2026-12-06 单聊与群聊返工复验

- `cargo test --workspace --locked -- --test-threads=1`：53 项通过，0 失败、0 忽略。含 T01–T13、真实性能套件与三个独立客户端进程经公开 FFI 使用两个 HTTPS 驿站的单聊/群聊验收。`flutter test`：42 项通过；`flutter analyze` 无问题。
- 三项“群不存在”来自共享测试步骤过早读取新成员数据库。成员发完接受后关闭进程，群主提交，再打开成员进程：接收前本地无群，一次接收 Welcome 后即有群。另已验证双站不可达时仅存群草稿、群路由恢复后原消息仅送达一次且已取消消息不复活。
- 本次交付：`weiyi-chat-preview-20261206-d8ca1392-debug.apk`，205957859 字节，SHA-256 `d8ca13921aa94cb0286beaa3b605ffb330aa0411dd37a78185e8ac53bd142ccc`。包名 `im.weiyi.android.preview`，Android 8.0 起；v2 调试签名，非正式发行包。包内三种 ABI 的核心库均与本轮输出去符号后逐字节一致，7 个入口完整。
- Android 14 x86_64 模拟器：独立包安装、创建本机身份和回到会话首页均通过；强制停止、冷启动后本机安全指纹一致。没有将多进程证据计作实体多机验收，也未进行用户盲测。构建期间扫码插件有 NDK 版本提示；实体摄像头扫码未测。

**历史基线说明（2026-12-06）：本文下列数据属于返工前构建；不能作为返工版本或实体多机聊天的通过证明。原名为 release 的 APK 使用调试证书。**

> **验收角色**：独立验收测试工程师与质量守门员（Verifier）
> **验收范围**：M0 架构与密码学双探针 → M1 驿站后端与部署 → M2 客户端核心与 C-ABI FFI → M3 端到端矩阵 T01–T13、量化性能实测、三架构 Android NDK 交叉编译、Flutter 分析/测试/高清截图、Android Release/Debug APK 打包、Android 14 模拟器真包闭环与开源发布脱敏终检。

---

## 1. 测试基线与环境声明

| 项目 | 实测记录 |
| --- | --- |
| 仓库状态 | `git init` 已初始化（尚未创建初始提交），仓库内可追踪非忽略文件共 **163** 项（含 `Cargo.lock`、`apps/weiyi_android/pubspec.lock` 与 11 张 Golden PNG 截图） |
| 依赖锁文件 | Rust 根目录 `Cargo.lock`（5 个工作区 crate，366 个锁定包，零 `rusqlite`/`libsqlite3-sys` 链接冲突）；Flutter `apps/weiyi_android/pubspec.lock`（36 个锁定包） |
| 开源许可基线 | 全部核心与传递依赖均已登记于 `docs/licenses-and-deps.md`，均为宽松开源许可（`MIT` / `Apache-2.0` / `BSD-3-Clause` / `ISC` / `Zlib`），无 GPL/AGPL 强传染依赖 |
| 自动化编译与验收宿主机 | 独立 Windows 11 x64 构建测试机（Intel Core i5-12490F 6C/12T，31.82 GiB RAM，NVMe SSD，通过未入 Git 的 `.env.local` 配置远端调度脚本 `scripts/remote-cargo.sh` 与 `scripts/remote-flutter.sh` 执行） |
| Rust 工具链 | `rustc 1.94.1` / `cargo 1.94.1`（`stable-x86_64-pc-windows-msvc`），已安装 `aarch64-linux-android`、`armv7-linux-androideabi`、`x86_64-linux-android` 目标与 `cargo-ndk 4.1.2` |
| Flutter / Android 工具链 | Flutter `3.50.2`（`channel stable`，Dart `3.14.2`）、OpenJDK `17.0.21.1+2`（Temurin）、Android SDK `platform-tools 37.0.3`、`platforms;android-34` / `android-36`、`build-tools;34.0.0` / `36.0.0`、Android NDK `26.3.11579264`、Gradle `9.5.0`、AGP `9.3.1`、Kotlin `2.4.20` |
| Android 模拟器环境 | Android Emulator + WHPX（`10.0.26300`）+ `system-images;android-34;default;x86_64`（Android 14 / API 34，`sdk_phone64_x86_64`） |
| 实体 Android 真机 | **无物理连接真机**（`adb devices` 仅使用本机 WHPX 模拟器，未执行实体多真机联调） |
| 产品范围红线核查 | **通过**：全仓代码、协议、数据库、FFI、Android UI 与 11 张渲染截图均严格仅含单聊与群聊（最多 20 人），零朋友圈/动态/语音/图片/文件/红包/音视频通话/已读回执/群主转让/多端同步/云端找回/公开群搜索 |

---

## 2. 四档完成证据（严禁跨档冒充）

| 证据档位 | 类别 | 当前结论 | 真实证据与诚实边界 |
| --- | --- | --- | --- |
| **第一档** | 代码与自动化 | **全部通过** | Rust 工作区 **43/43** 测试通过（0 warnings，exit 0）；Flutter `analyze` **0 issues**、`test` **36/36** 通过（含 11 项 Golden 像素比对）；3-ABI Android Release `libweiyi_ffi.so` 编译与 6 符号核验 exit 0；Android Release/Debug APK 编译与解包验签 exit 0；7/7 Shell 脚本 `bash -n`、CI YAML、9 组 API JSON 契约与全仓 PII 零命中审计全部通过 |
| **第二档** | 模拟多进程与双驿站环境 | **全部通过（驿站稳态压测为 180 秒缩短抽样）** | `crates/weiyi-e2e` 真实运行独立双 HTTPS `weiyi-relay`（N1/N2，独立数据目录、独立签名密钥、真实 TLS）、独立 SQLCipher DB 文件、独立 OpenMLS 状态机及真实 `weiyi_crash_worker` 子进程崩溃重启，**T01–T13 13/13 全过**；`--release` 100 并发/10 封/秒稳态抽样跑满 180 秒（0 丢失、Peak RSS 13.08 MiB），但**未在 Linux 1 vCPU/512 MiB 容器内跑满 30 分钟标称门槛** |
| **第三档（A）** | Android 14 模拟器单机真包闭环 | **已实测通过（仅限单机 x86_64 模拟器）** | 在 WHPX 硬件加速的 Android 14（API 34 `x86_64`）模拟器中成功安装真实 Release APK，实测通过 `FLAG_SECURE` 截屏拦截、无锁屏硬门禁（拒静默降级）、开启 PIN 后经真实 `libweiyi_ffi.so` + Android Keystore 创建身份、`/data/data/im.weiyi.android/no_backup/weiyi_data/weiyi.db` SQLCipher 加密落盘（金丝雀明文 0 命中）及 `am force-stop` 冷启持久化恢复 |
| **第三档（B）** | 实体 Android ARM64 真机与多设备联调 | **未测（缺物理真机）** | 尚未在两台以上实体 Android ARM64 手机上验证 StrongBox/TEE 硬件密钥库、实体摄像头扫码建友、不同 OEM 后台 Doze/断网切网、真机多端真实跨网单聊/群聊与 `deploy/` 生产域名双节点联调 |
| **第四档** | 真实用户测试（5 名非技术用户） | **未测（待真机前置完成）** | 尚未开展 ≥5 名非技术真实用户在无说明文档条件下的盲测（冷启建号、面对面扫码加友、建群/移除/退群、弱网/飞行模式复收与文案可理解性验证） |

---

## 3. 精确构建与自动化验收执行记录

> 所有重编译、测试与模拟器命令均通过远端 Windows 构建机脚本执行（需先参照 `.env.local.example` 配置被 `.gitignore` 忽略的 `.env.local`）。

| 步骤 | 精确执行命令 | 退出码 | 实测结果摘要 |
| --- | --- | --- | --- |
| 1. 全工作区 Rust 回归（含 M0 双探针 + 协议 + 驿站 + 核心 + FFI + T01–T13） | `./scripts/remote-cargo.sh e2e test --workspace -- --skip m3_quantitative_performance_suite --test-threads=1` | `0` | **43 passed / 0 failed**，0 warnings（`weiyi-protocol` 10，`weiyi-relay` 14，`weiyi-core` 5 [M0 探针 2 + 领域 3]，`weiyi-ffi` 1，`weiyi-e2e` T01–T13 13 项耗时 165.43s） |
| 2. 客户端与双驿站量化基准套件 | `./scripts/remote-cargo.sh e2e test -p weiyi-e2e --test performance_benchmarks -- --nocapture` | `0` | **1 passed / 0 failed**，0 warnings，耗时 137.97s（10k 冷启、100×1KiB 单聊、3/20 人群聊扇出与内嵌压测，详见第 7 节） |
| 3. 驿站 `--release` 180s 标称 100 并发 / 10 封/秒稳态抽样 | `./scripts/remote-cargo.sh relay run --release -p weiyi-relay --bin weiyi-relay -- bench --duration-secs 180 --workers 100 --mailboxes 100 --target-rate-per-sec 10 --payload-bytes 1024` | `0` | 0 warnings，`completed_cycles=1800`，`10.00 envelopes/s`，`lost=0`，`errors=0`，Peak RSS `13.08 MiB`（`nominal_30min_gate_met=false`） |
| 4. 驿站 `--release` 15s 100 并发不限速余量实测 | `./scripts/remote-cargo.sh relay run --release -p weiyi-relay --bin weiyi-relay -- bench --duration-secs 15 --workers 100 --mailboxes 100 --payload-bytes 1024` | `0` | `completed_cycles=2759`，**`180.31 cycles/s`**（标称 10 封/秒的 18× 余量），`lost=0`，`errors=0`，Peak RSS `26.13 MiB` |
| 5. 三架构 Android Release `libweiyi_ffi.so` 交叉编译 | `MAKEFLAGS=-j12 ./scripts/remote-cargo.sh ndk ndk -t arm64-v8a -t armeabi-v7a -t x86_64 --platform 26 -o 'D:\weiyi_build\android_jnilibs' build --release -p weiyi-ffi --lib` | `0` | 0 warnings，3 ABI 全部编译完成，OpenSSL 3.6.3 + SQLCipher + OpenMLS 全静态内链，`DT_NEEDED` 仅 `[libdl.so, liblog.so, libm.so, libc.so]` |
| 6. 三架构 `.so` 导出符号与哈希独立复验 | `./scripts/remote-cargo.sh ndk --verify-android-so` | `0` | 3 个 ABI 均完整导出全部 6 个 C-ABI `T` 符号（`MISSING=` 为空），体积与 SHA-256 见第 5 节 |
| 7. Flutter 独立静态分析与全量测试 | `./scripts/remote-flutter.sh verify-ui analyze && ./scripts/remote-flutter.sh verify-ui test` | `0` | `analyze` **0 issues**（3.5s）；`test` **36 passed / 0 failed**（含 11 项 Golden 像素比对） |
| 8. Android Release APK 正式打包与解包验签 | `./scripts/remote-flutter.sh apk --sync-jnilibs --inspect-apk --pull-apk build apk --release --target-platform android-arm64,android-arm,android-x64` | `0` | `104,401,612` bytes（99.6 MiB），SHA-256 与内置三架构 `libweiyi_ffi.so` 经本地 `shasum -a 256` 与 `unzip -l` 独立二次核验一致 |
| 9. Android Debug APK 打包与校验 | `./scripts/remote-flutter.sh apk --sync-jnilibs --inspect-apk build apk --debug --target-platform android-arm64,android-arm,android-x64` | `0` | `205,445,327` bytes，SHA-256 `27523bc9ef449dd15e17baa5f7f257219bdf24b14227b3e3a6887a0d24e5620d`，内置三架构 `.so` |
| 10. Android 14 x86_64 模拟器真包闭环实测 | WHPX `weiyi_api34` 模拟器执行 `adb install -r app-release.apk` + 无锁屏门禁 + `FLAG_SECURE` + PIN 建号 + `weiyi.db` 加密校验 + 冷启持久化 | `0` | 全流程通过，零崩溃、零明文泄漏、冷启恢复正常（详证见第 6 节） |
| 11. 全仓脚本/CI/JSON/PII 开源发布终检 | `bash -n`（7 个 `.sh`）+ `ruby -ryaml`（`ci.yml`）+ Python 契约与全仓正则扫描 | `0` | 7/7 Shell exit 0、4 Job CI YAML exit 0、9 组 API JSON 合法、6 处 README 预览图存在、0 禁止二进制、全仓 PII/私有信息 **0 命中** |

---

## 4. 端到端联合验收矩阵（T01–T13）逐项实测结果

全部 13 项位于 `crates/weiyi-e2e/tests/acceptance_t01_t13.rs`，均以真实独立 SQLCipher 数据库文件、真实独立 OpenMLS 状态、真实双 HTTPS `weiyi-relay`（N1/N2，各自独立 SQLite WAL 与 Ed25519 密钥）运行通过：

| 用例 | 名称 | 结论 | 核心实测断言与关键证据 |
| --- | --- | --- | --- |
| **T01** | 离线重启 | **PASS** | A 离线发 10 条并经真实 `weiyi_crash_worker` 强退重启后本机保留全部 10 条“待发送”；联网同步后 B 恰好收 10 条；两端再重启记录数不变、未读不翻倍 |
| **T02** | 三个崩溃点（真实子进程强退） | **PASS** | 真实子进程 `std::process::exit(99)` 验证：(a) B 解密落库提交前崩溃 → N1/N2 副本未被清理，重启补收成功；(b) B 提交后 ACK 前崩溃 → 重启仅落一条、不重复推进 MLS 状态且补发 ACK/回执；(c) A 加密落库发送前崩溃 → 重启重投同一既定密文（相同 `delivery_id`/密文哈希），不重复推进 MLS Epoch |
| **T03** | 多副本与错误授权 | **PASS** | 仅 N1 接纳、N2 离线 → 发侧标“已寄存”而非“对方设备已收到”；N1/N2 重复投递只落一条；签收写入墓碑后重传同副本不复活；N1 `ack_token` 跨站用于 N2 或跨设备使用均返回 403/401 拒绝；单站可达仍可收件；双站均停绝不假报“已寄存” |
| **T04** | 七天硬边界 | **PASS** | 手动时钟推进至 `7d - 60s` 仍可拉取；超过 `7d` 驿站读路径立即拒读并返回 0 条，后台回收计入 `reclaim_lag_ms`；重传/重启/切换副本均不续期；本地已收历史永久可读；超期无回执消息标“未确认送达” |
| **T05** | 故障、配额与私密搜索 | **PASS** | 驿站触及高水位配额时拒收新信（507）且不挤掉旧信；客户端本地磁盘空间不足故障注入下不发送成功回执；网络抖动恢复后自动续传；未知身份/已撤销能力令牌拒写（401）；搜索仅在本地 SQLCipher 执行，向驿站请求 `/v1/search` 被拒（400） |
| **T06** | 独立网络（零官方节点） | **PASS** | 清空全部官方默认节点配置后，两名新用户仅凭自托管 HTTPS 邀请完成双向加友与单聊；停掉 N1 仍可经 N2 补收；N1/N2 同停明确报错不假装成功 |
| **T07** | 隐私金丝雀与身份变更门禁 | **PASS** | 合成唯一标记 `WEIYI_CANARY_T07_SECRET_99182`，扫描 N1/N2 脱敏日志、N1/N2 数据库密文列、未解锁 SQLCipher 磁盘文件与通知预览载荷，全部 **0 明文命中**；模拟对端身份密钥/指纹变更时自动暂停发送并要求用户重新确认 |
| **T08** | 群邀请、防转用与 20 人上限 | **PASS** | A 建群邀 B、C；B 接受仅出现一次；C 拒绝后非成员无法读群文；A 刷新邀请后 C 接受入群；D 冒用发给 C 的邀请被签名校验拒绝；18 名已加入 + 2 个待处理邀请预留占满 20 人配额后第 21 人被拒 |
| **T09** | 离线群收件与进度计数 | **PASS** | A 向 B、C 发群消息，B 在线 C 离线 → A 显示 `1/2`；C 在 7 天内回线且经 N1/N2 重复投递 → C 仅落一条、未读 +1，A 最终更新为 `2/2`（且协议层无已读回执字段） |
| **T10** | 群成员权限负例（前向/后向安全） | **PASS** | D 加入后无法解密加入前旧文；群主 A 移除 B 并提交新 Epoch Commit 后发新测试文 → A/C 正常解密，B 拿到密文无法解密，B 本地历史仍可读；普通成员 C 越权发起移除被拒且成员表不变 |
| **T11** | 群主离线与乱序 Commit 收敛 | **PASS** | 成员表稳定期间停掉群主 A，B 与 C 仍正常互发；需 A 审批的变更保持待处理；A 恢复后连续下发两笔变更，并强制令新 Epoch 应用消息早于 Commit 到达 C → 正确缓存并待 Commit 到达后收敛一致，无双“成功”冲突 |
| **T12** | 退群、单聊隔离与草稿隔离 | **PASS** | C 发起退群立即本地禁发，正式生效后无法解密新群文；B 在单聊拉黑 A 后不退出共同群聊且不删除 A 已存记录；单聊与群聊草稿互不串写 |
| **T13** | 零官方节点三方单聊与群聊 | **PASS** | 三客户端零官方节点从零完成 A/B 单聊、A/B/C 建群与三方互发；停掉 N1 且 N2 有副本时离线成员正常补收；双站均停绝不假报成功 |

---

## 5. Android 三架构原生库与 APK 产物核验清单

### 5.1 Rust `libweiyi_ffi.so`（Android NDK `26.3.11579264`，API 26+，Release）

所有 3 个 ABI 均经 `llvm-nm -D --defined-only` 验证完整导出 `crates/weiyi-ffi/include/weiyi_ffi.h` 声明的全部 6 个 C-ABI `T` 符号（`weiyi_ffi_version`、`weiyi_core_init`、`weiyi_core_dispatch_json`、`weiyi_core_poll_events_json`、`weiyi_core_free_string`、`weiyi_core_shutdown`），`llvm-readelf -d` 确认 `DT_NEEDED` 仅依赖系统库 `[libdl.so, liblog.so, libm.so, libc.so]`（OpenSSL 3.6.3、SQLCipher、OpenMLS 全静态内链）：

| ABI | 交叉编译未 strip 产物大小（bytes） | 未 strip 产物 SHA-256 | 打包进 Release APK 后大小（bytes） | 6 个 C-ABI 符号 |
| --- | --- | --- | --- | --- |
| `arm64-v8a` | `16,755,520` | `d1aa757d7df6aa267efa3ea39a39cbdae53a80c24e876273e0d07ef82b620235` | `12,751,560` | 6/6 OK |
| `armeabi-v7a` | `12,091,524` | `93ce0bf791818329a3d452c72133481a315b585512d86a4f2c34ddb001b06d31` | `8,891,952` | 6/6 OK |
| `x86_64` | `17,063,416` | `5040e1a330b08ef8f8a4227dd2740de0e2f6e0a9bb3e30ad0418f11d94fdc45d` | `14,254,928` | 6/6 OK |

### 5.2 Android APK 产物与 Flutter 11 张 Golden 截图

| 产物 | 位置（Git 状态） | 体积（bytes） | SHA-256 | 关键校验 |
| --- | --- | --- | --- | --- |
| Release APK（通用三架构） | `dist/weiyi-release.apk`（`.gitignore` 忽略，不入 Git） | `104,401,612`（99.6 MiB） | `4e0f103b147ad28e68eead5a8c058af8432b1919f3cb46e1d4a8adbf887bf7d6` | 含 `arm64-v8a` / `armeabi-v7a` / `x86_64` 三套 `libweiyi_ffi.so` 与 `libflutter.so`，R8 压缩与资源裁剪通过（注：测试预览打包使用 debug keystore，正式对外签名请配置独立发布 keystore） |
| Debug APK（通用三架构） | 远端构建槽输出（不入 Git） | `205,445,327` | `27523bc9ef449dd15e17baa5f7f257219bdf24b14227b3e3a6887a0d24e5620d` | 含三架构 `libweiyi_ffi.so` |
| 11 张 2× 高清 Golden PNG 截图 | `apps/weiyi_android/screenshots/*.png`（已入仓库可追踪） | 合计 ~969 KiB | 随仓库版本锁定 | 人工逐张目视核验 `01_onboarding_{light,dark}`、`02_messages_{light,dark}`、`03_direct_chat_{light,dark}`、`04_group_chat_{light,dark}`、`05_group_details_{light,dark}`、`06_group_chat_360dp_200pct_light`，中文清晰无缺字、亮暗色对比符合 Hex 规范、360dp + 200% 字体缩放零溢出、零范围外入口 |

---

## 6. Android 14（API 34 `x86_64`）WHPX 模拟器真包实测闭环

> **重要边界说明**：以下实测基于 WHPX 硬件加速的 Android 14（API 34 `x86_64`，`sdk_phone64_x86_64`）模拟器安装真实 Release APK（`im.weiyi.android`）完成，属于 **Android 模拟器单机闭环验证**，不替代物理 ARM64 手机硬件（StrongBox/TEE、实体摄像头、OEM Doze 与双真机联调）。

| 验证项 | 实测操作与客观观察 | 结果 |
| --- | --- | --- |
| 1. Release APK 安装 | `adb install -r app-release.apk` → `Performing Streamed Install / Success`（exit 0） | **PASS** |
| 2. `FLAG_SECURE` 防截屏实测 | `dumpsys window windows` 捕获主窗口 `Window{... im.weiyi.android/im.weiyi.android.MainActivity}` 属性明确包含 `fl=LAYOUT_IN_SCREEN SECURE ...`；非 root shell 下执行 `adb shell screencap -p /sdcard/sec_test.png` 返回 `rc=1` 且文件为 `0 bytes`，SurfaceFlinger 实测拦截截屏 | **PASS** |
| 3. 无系统安全锁屏硬门禁 | 未设 PIN 冷启（`TotalTime: 733 ms`，`PID=2554`），`uiautomator dump` 显示应用阻止建号并渲染中文提示「需要先开启系统安全锁屏 / 检测到当前设备未设置系统锁屏（密码、图案或生物识别）。微驿不会静默降级为弱保护，请先在系统设置中开启安全锁屏后再继续。」及「前往系统安全设置」「已开启，重新检测」按钮，零静默降级 | **PASS** |
| 4. 开启 PIN 锁屏解锁建号 | `locksettings set-pin 1234` 后冷启（`TotalTime: 692 ms`），自动放行进入「创建本机身份」引导页，展示昵称输入框（`还可输入 32 个字符`）与「创建本机身份」按钮及技术预览不提供云端找回声明 | **PASS** |
| 5. 真实 `libweiyi_ffi.so` + Android Keystore + SQLCipher 建号落盘 | 在模拟器点击输入框键入唯一金丝雀昵称 `WeiYiEmuCanary99` 并点击「创建本机身份」→ 应用经 `base.apk` `r-xp` 内存映射加载真实 `libweiyi_ffi.so`（`useLegacyPackaging=false`），顺利进入固定三底栏主界面（「消息」/「联系人」/「我」，右上角「＋」语义为「新建单聊、发起群聊或扫一扫」）；切至「我」标签页渲染出真实 Ed25519 安全指纹 `9191-858D-189C-2ADE-DFA9-FF3C-E81E-A737`、防截屏开启与通知隐藏正文开启状态 | **PASS** |
| 6. `no_backup` 加密目录与 SQLCipher 磁盘零明文校验 | 检查 `/data/data/im.weiyi.android/no_backup/`：生成 `weiyi_wrapped_sqlcipher_key.json`（`202` B，`0600`）与 `weiyi_data/weiyi.db`（`4096` B）、`weiyi.db-wal`（`593,312` B）、`weiyi.db-shm`（`32,768` B）；`weiyi.db` 文件头前 16 字节为随机加密盐 `b8 2e b7 47 77 1f df 74 03 e3 85 ee 21 d0 8c 14`（非 `SQLite format 3`）；全量递归扫描 `/data/data/im.weiyi.android` 搜寻 `WeiYiEmuCanary99` 返回 **`FULL_DATA_DIR_ZERO_PLAINTEXT`**（0 命中） | **PASS** |
| 7. 强退冷启持久化恢复 | 执行 `am force-stop im.weiyi.android` 后再次冷启（`TotalTime: 725 ms`）：自动经 Android Keystore 解包主密钥并解密 `weiyi.db`，直接跳过引导页恢复至三底栏主界面；全程 `logcat` 零 `AndroidRuntime:E` / 零 `UnsatisfiedLinkError` | **PASS** |

---

## 7. 量化性能实测数据与诚实差异声明

> **硬件与口径声明**：
> 1. 所有性能数据均采自同一台 Windows 11 x64 构建测试机（Intel Core i5-12490F 6C/12T，31.82 GiB RAM，NVMe SSD，本地回环网络）。
> 2. 下列第 7.1 节客户端/群聊扇出指标运行于 `cargo test` 默认 `dev` 配置（未开 `--release` 优化，属于保守下界）；第 7.2 节驿站 100 并发/10 封/秒稳态与不限速余量压测运行于 `--release` 优化二进制。
> 3. **与任务书标称 30 分钟门槛的差异**：第 7.2 节 `--release` 驿站稳态抽样时长为 **180 秒**（JSON 中 `nominal_30min_gate_met=false`），且运行于宿主机 Windows 回环，**未施加 Linux `1 vCPU / 512 MiB` cgroup 限制**；Linux 容器级 30 分钟（1800 秒）正式稳态压测命令已就绪于 `deploy/CAPACITY_BENCHMARK.md`。

### 7.1 客户端冷启、单聊与群聊扇出实测（`performance_benchmarks`，`dev` 配置，0 失败）

| 指标项 | 样本规模 | 实测 p50 | 实测 p95 | 实测 p99 | 失败数 / 关键观测 |
| --- | --- | --- | --- | --- | --- |
| 10,000 条 SQLCipher 本地文字消息冷启到首屏可读 | 预置 10,000 条，重复冷启 15 次 | `1.39 ms` | **`2.70 ms`** | `4.14 ms` | 0 失败（远低于 1.5s 预期门槛） |
| 100 × 1 KiB 单聊发送本地加密落库 | 100 条 | `5.04 ms` | **`6.74 ms`** | `8.59 ms` | 0 失败（含 MLS 加密 + 同库事务落盘） |
| 100 × 1 KiB 单聊对端设备持久化（双 HTTPS 驿站 N1/N2） | 100 条 | `61.47 ms` | **`76.86 ms`** | `94.25 ms` | 0 失败（含双站投递、对端拉取、解密、落库与回执） |
| 3 人真实 OpenMLS 群聊扇出 | 20 轮 × 2 收件人 × 2 驿站 = **4 副本/条** | 发侧落库 `4.29 ms`；最后设备 `122.40 ms` | 发侧落库 `5.57 ms`；最后设备 **`136.36 ms`** | 发侧落库 `6.24 ms`；最后设备 `137.04 ms` | 0 失败（真实多成员 OpenMLS 群，非 N 个私聊拼接） |
| 20 人真实 OpenMLS 群聊满额扇出 | 5 轮 × 19 收件人 × 2 驿站 = **38 副本/条** | 发侧落库 `4.46 ms`；最后设备 `1132.79 ms` | 发侧落库 `5.04 ms`；最后设备 **`1227.77 ms`** | 发侧落库 `5.04 ms`；最后设备 `1227.77 ms` | 0 失败（38 份加密副本并行送达全部 19 名在线成员并落盘） |

### 7.2 独立驿站 `weiyi-relay` `--release` 并发压测实测

| 场景 | 配置与时长 | 吞吐量 | POST / GET / RECEIPT p95 | Peak RSS / Final RSS | 队列峰值 / 丢失 / 错误 / 回收滞后 |
| --- | --- | --- | --- | --- | --- |
| **标称速率稳态抽样（缩短版）** | `100` 并发、`100` 邮箱、`1 KiB` 负载、限速 `10 封/秒`、**`180.004 s`**（未满 30 分钟门槛） | `10.00 envelopes/s`（`1,800` 完整闭环） | `6.90 ms` / `2.87 ms` / `4.59 ms` | **`13.08 MiB`** / `12.34 MiB`（180s 无泄漏上涨，`< 512 MiB`） | 峰值 `1` 封（`1,024 B`）、丢失 `0`、错误 `0`、拒收 `0`、`max_reclaim_lag_ms=0` |
| **100 并发不限速吞吐余量** | `100` 并发、`100` 邮箱、`1 KiB` 负载、全速、**`15.302 s`** | **`180.31 cycles/s`**（`2,759` 闭环，标称 10 封/秒的 18× 余量） | `281.09 ms` / `296.97 ms` / `289.69 ms` | **`26.13 MiB`** / `24.28 MiB` | 峰值 `82` 封（`83,968 B`）、丢失 `0`、错误 `0`、拒收 `0`、`max_reclaim_lag_ms=0` |

---

## 8. 任务书三个核心问题的实测明确回答

1. **离线的人能否补收？**
   - **能（在 7 天寄存硬边界内已实测验证）。**
   - 依据：单聊（T01、T03、T04）与群聊（T09、T13）中，收件方断网/离线期间，加密信封由双方约定驿站（N1/N2）寄存最多 7 天；收件方在 7 天到期前 1 分钟内上线均可从任一可达驿站补收、解密并落库（T04），多站重复副本仅落库一条且未读计数不翻倍（T03、T09），群消息发侧进度从 `1/2` 准确推进至 `2/2`（T09）。超过 7 天硬边界后驿站读路径立即拒读，不再续期，本地标“未确认送达”，而收件方本地已存历史消息仍永久可读（T04）。

2. **移除的人能否读到新消息？**
   - **不能（已通过真实 OpenMLS TreeKEM Epoch 演进实测验证）。**
   - 依据：M0 探针 B（`m0_probe_b_openmls_three_members_forward_secrecy_removal_and_restart`）与 T10（`t10_group_permissions_pre_join_unreadable_removal_pcs_and_non_owner_denied`）实测证明：群主移除成员 B 并提交新 Epoch Commit 后发送的新群消息，A 与 C 可正常解密；即使将新消息密文直接投递给被移除的 B，OpenMLS 解密也严格拒绝，B 无法读取任何移除后的新消息（后向安全），且 B 本地既有的旧历史记录仍保持可读；同时新加入成员 D 也无法解密加入前的旧消息（前向安全），普通成员越权移除会被拒绝且不改变成员表。

3. **官方节点停掉后还可不可以聊？**
   - **可以（零官方节点独立网络已通过 T06 与 T13 端到端实测验证）。**
   - 依据：T06（单聊）与 T13（三客户端单聊 + 群聊）在完全清空全部官方推荐节点与推送网关配置后，仅凭邀请口令中携带的自托管 HTTPS 驿站地址（N1/N2）从零完成加友、单聊、建群与三方互发；停掉任一自托管节点 N1 后仍可经 N2 继续收发与离线补收；仅当全部已配置节点同时不可达时才明确报错并阻止假报“已寄存/已收到”。此外，Android 端“我 → 驿站管理”在未配置官方节点时明确提示可添加自托管 HTTPS 驿站（模拟器实测与 Widget 测试均已验证）。

---

## 9. 剩余风险与上线前必备事项

1. **实体 ARM64 真机多设备联调（第三档 B 未测）**：需在 ≥2 台不同品牌实体 Android ARM64 手机（Android 10–14）上安装 `dist/weiyi-release.apk`，实测 StrongBox/TEE 硬件密钥库、实体摄像头扫描 `weiyi:v1:invite:` 二维码、面对面建群/移除/退群、系统 Doze 省电模式与切换 Wi-Fi/5G 场景。
2. **正式发版签名 Keystore**：当前 `apps/weiyi_android/android/app/build.gradle.kts` 为便于 CI/验收自动化回退使用 debug signingConfig，公开发布 APK 前须配置独立离线妥善保管的 Release Keystore（绝不提交至 Git）。
3. **Linux `1 vCPU / 512 MiB` 容器 30 分钟正式稳态压测**：需在目标 Linux 宿主机通过 `deploy/docker-compose.yml`（已内置 `cpus: 1.0`、`mem_limit: 512m`）执行 1800 秒连续压测并采集 `docker stats` 内存曲线，补齐 30 分钟标称门槛证据。
4. **5 名非技术真实用户盲测（第四档未测）**：需在真机联调后组织 ≥5 名非技术测试者实测首屏建号、扫码加友、单聊/群聊、断网补收与错误文案理解度。
5. **Windows 交叉编译 `x86_64-linux-android` OpenSSL 3.6.3 注意事项**：Linux GitHub Actions CI（`.github/workflows/ci.yml`）在 Ubuntu 宿主机直接编译无 Windows Perl 路径问题；若在 Windows 宿主机使用 NDK r26 Clang 17.0.2 交叉编译 `x86_64` OpenSSL 3.6.3，需注意使用 MSYS2 POSIX Perl 并规避 OpenSSL `sm3/sm4-x86_64.pl` 对 Clang 17 的版本字符串判断。

---

## 10. 复现与回滚指南

### 10.1 本地或 CI 复现命令

```bash
# 1. 本地（Linux/macOS）直接运行全部 Rust 工作区测试（含 M0 探针与 T01–T13）
cargo test --workspace -- --skip m3_quantitative_performance_suite --test-threads=1

# 2. 运行量化性能基准套件
cargo test -p weiyi-e2e --test performance_benchmarks -- --nocapture

# 3. 100 并发 / 10 封/秒 稳态抽样（正式 30 分钟可将 180 改为 1800）
cargo run --release -p weiyi-relay --bin weiyi-relay -- \
  bench --duration-secs 180 --workers 100 --mailboxes 100 --target-rate-per-sec 10 --payload-bytes 1024

# 4. Linux 宿主机一键编译三架构 libweiyi_ffi.so、校验 6 符号、跑 Flutter 测试并打 Release APK
./apps/weiyi_android/scripts/build_android_release.sh

# 5. 双节点自托管部署自检（先执行 deploy/tls/generate-dev-certs.sh 生成开发证书）
./deploy/scripts/self-check.sh https://127.0.0.1:8443 --ca-cert deploy/tls/certs/ca-cert.pem
./deploy/scripts/self-check.sh https://127.0.0.1:8444 --ca-cert deploy/tls/certs/ca-cert.pem
```

> 若在同步云盘目录开发并希望卸载编译至局域网 Windows 构建机，复制 `.env.local.example` 为 `.env.local` 填入构建机参数后，使用 `./scripts/remote-cargo.sh` 与 `./scripts/remote-flutter.sh`。

### 10.2 驿站节点回滚（详见 `deploy/ROLLBACK.md`）

```bash
# 使用带校验和确认的官方回滚脚本切回上一个已知良好镜像标签（绝不删除密文卷数据）
./deploy/scripts/rollback.sh docker relay-n1 "$PREVIOUS_GOOD_TAG" "$N1_URL"
```
