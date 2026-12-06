<div align="center">

<img src="apps/openchat_ios/Resources/Assets.xcassets/AppIcon.appiconset/OpenChat.png" alt="OpenChat Icon" width="76" />

# OpenChat

**Invite-only, decentralized E2E encrypted 1:1 & ≤20-member text messenger**  
*Shared Rust Core (OpenMLS + HPKE + SQLCipher) · Zero Flutter / Zero WebView · 5.03 MiB Android & 4.41 MiB iOS*

[简体中文](README.md) · **English** · [Русский](README.ru.md) · [日本語](README.ja.md)

[![OpenChat CI](https://github.com/huangxx141-creator/openchat/actions/workflows/ci.yml/badge.svg)](https://github.com/huangxx141-creator/openchat/actions/workflows/ci.yml)
[![OpenChat iOS](https://github.com/huangxx141-creator/openchat/actions/workflows/ios.yml/badge.svg)](https://github.com/huangxx141-creator/openchat/actions/workflows/ios.yml)
[![Pre-Release](https://img.shields.io/github/v/release/huangxx141-creator/openchat?include_prereleases&color=17675E)](https://github.com/huangxx141-creator/openchat/releases/tag/v0.2.1-preview)
[![License: MIT](https://img.shields.io/badge/License-MIT-17675E.svg)](LICENSE)
[![E2E: OpenMLS RFC 9420](https://img.shields.io/badge/E2E-OpenMLS%20RFC%209420-17675E.svg)](docs/adr-001-protocol.md)

<br />

<img src="docs/assets/openchat-preview.gif" alt="OpenChat Android & iOS Technical Preview" width="840" />

[Download Preview Builds](https://github.com/huangxx141-creator/openchat/releases/tag/v0.2.1-preview) · [Specs & Index](OPENCHAT.md) · [Self-Host Dual Relays](deploy/README.md) · [Threat Model](docs/threat-model.md) · [iOS Guide](apps/openchat_ios/README.md)

</div>

---

> **Technical Preview Security Notice**: OpenChat `v1.1` (Android `0.2.1` / iOS `0.1.0`) is an **unaudited technical preview**. While it strictly relies on standardized open-source cryptography (`OpenMLS`, `SQLCipher`, `ed25519-dalek`, `hmac`, `sha2`, `rustls`) and forbids custom cryptographic primitives, it has **not** undergone an independent third-party cryptographic audit or multi-handset field acceptance across public mobile networks. Each account is bound to a single active device (Android or iPhone) with **no cloud recovery**. Read [SECURITY.md](SECURITY.md) and [docs/threat-model.md](docs/threat-model.md) before testing or self-hosting.

---

## Why OpenChat Exists (Project Purpose)

Most modern chat apps force users into a false choice between usability and sovereignty: they demand phone numbers, upload address books, lock identity and routing to a single vendor's cloud, and bury basic text messaging underneath social feeds, public channels, ad/telemetry SDKs, and 100+ MiB cross-platform UI runtimes.

**OpenChat is built for two concrete purposes:**

1. **A focused, server-independent private text tool for people you already know**:
   - **No phone numbers, no central account registry, no address-book scraping**: Identities (`Ed25519`) and device credentials are generated locally on your phone. Contacts connect via short-lived, single-use signed invite codes or compact QR codes (`weiyi:v1:invite:`) after verifying safety fingerprints.
   - **Exactly two product capabilities — delivered together**:
     1. **1-on-1 Direct Chat** backed by a 2-device **OpenMLS (RFC 9420 / RFC 9750)** group.
     2. **Small Group Chat (up to 20 accounts, including owner and pending invites)** backed by a real multi-member **OpenMLS TreeKEM** group — encrypted once per message and fanned out according to a send-time frozen `RecipientSnapshot` (never faked by stitching together N pairwise chats). New members cannot decrypt pre-join history; removed or departed members cannot decrypt post-epoch messages.
   - **True decentralization with replaceable "dumb" relays**: Built-in recommended nodes can be completely deleted. Users or small teams can run two tiny self-hosted HTTPS relays (`N1` / `N2`, starting at 1 vCPU / 512 MiB RAM) for 7-day offline catch-up and single-node failover. Relays see only a 6-field outer envelope (`version`, `delivery_id`, `mailbox_handle`, `expires_at_ms`, `payload_len`, `ciphertext_b64`), enforce separated `Read` / `Write` / `Ack` capability tokens, never extend the original 7-day TTL, and write bodyless tombstones upon acknowledgement to prevent replay resurrection.

2. **A verifiable systems-engineering reference for lightweight, crash-safe mobile E2E clients**:
   - **Crash-atomic state transitions**: Both the OpenMLS `StorageProvider` and application tables (`Message`, `Outbox`, `InboxDedup`, `RecipientSnapshot`) live inside the **same SQLCipher database** and commit in a **single atomic transaction**. Crashing before send, before storage, or before relay ACK never forks the MLS ratchet, drops messages, or duplicates unread counts.
   - **Shared Rust core + ~5 MiB native thin shells (zero Flutter, zero WebView)**: Business state, QR encoding/decoding (`qrcode` + `quircs`), and page view-models live in Rust (`crates/weiyi-ffi/src/mobile/`), while platform shells stay minimal and native — **Java + Android SDK + Android Keystore** on Android (`apps/openchat_android/`, ~5.03 MiB ARM64 APK) and **Swift + UIKit + iOS Keychain** on iPhone (`apps/openchat_ios/`, ~5.03 MiB Simulator ZIP / 4.35 MiB unsigned device archive).

---

## Explicit Non-Goals & Honest Boundaries

- **Deliberately out of scope (hard redlines)**:
  - **No social feed / "Moments"** (no UI entry, no schema, no API, no roadmap placeholder).
  - **No media or feature bloat**: no images, files, voice notes, audio/video calls, red-packets/payments, mini-programs, badges/leaderboards, or in-app browser / external URL launching.
  - **No surveillance UX**: no read receipts (only device-persistence counts such as `X/Y member devices received`), no typing indicators, no online presence, no public group search, and no multi-device cloud sync.
- **Honest metadata & platform boundaries**:
  - **Not an anonymity network**: Relays cannot read plaintext, sender nicknames, or inner receipts, and logs redact IPs/identifiers by default, but transport observers and relays can still observe `mailbox_handle`, `payload_len`, and fan-out timing (no onion routing or mixnet in v1.1).
  - **Delivered messages cannot be remotely erased**: Blocking a contact, removing a group member, or deleting local history does not delete already-decrypted messages on the peer's device.
  - **Platform screenshot difference**: Android enforces `FLAG_SECURE`; iOS provides no public API to block ordinary system screenshots (the iOS client masks the window during app-switcher backgrounding and screen recording/mirroring, and closes the SQLCipher handle on background).

---

## Architecture & Repository Layout

```mermaid
flowchart TB
    AND["Android Native Shell (Java, apps/openchat_android)"]
    AKS["AndroidKeyStore + DEVICE_CREDENTIAL"]
    IOS["iPhone Native Shell (Swift/UIKit, apps/openchat_ios)"]
    IKC["iOS Keychain (WhenPasscodeSetThisDeviceOnly) + LocalAuthentication"]
    FFI["C-ABI / JNI + Shared Mobile Presentation (crates/weiyi-ffi)"]
    CORE["Rust Domain Core (crates/weiyi-core)"]
    MLS["OpenMLS (RFC 9420/9750) 2-Device Direct & <=20-Member Group"]
    DB["SQLCipher Full-DB Encryption (Atomic MLS + App Transactions)"]
    PROTO["Shared Wire & Capability Contract (crates/weiyi-protocol)"]
    N1["Self-Hosted HTTPS Relay N1 (crates/weiyi-relay, SQLite WAL)"]
    N2["Self-Hosted HTTPS Relay N2 (crates/weiyi-relay, SQLite WAL)"]

    AND --> AKS
    AND --> FFI
    IOS --> IKC
    IOS --> FFI
    FFI --> CORE
    CORE --> MLS
    CORE --> DB
    CORE -.Shared DTOs / Tokens.-> PROTO
    N1 -.Shared DTOs / Tokens.-> PROTO
    N2 -.Shared DTOs / Tokens.-> PROTO
    CORE -- "HTTPS + Read/Write/Ack Tokens (6-field opaque envelope)" --> N1
    CORE -- "HTTPS + Read/Write/Ack Tokens (dual-relay failover)" --> N2
```

| Path | Responsibility |
| --- | --- |
| `crates/weiyi-protocol/` | Pure-Rust wire DTOs (strict 6-field outer envelope), `Read`/`Write`/`Ack` capability tokens, 7-day TTL bounds, HPKE contact handshake, signed invites & anti-rollback routes |
| `crates/weiyi-relay/` | Standalone HTTPS ciphertext relay (`axum` + `rustls` + SQLite WAL, anti-resurrection tombstones, high-water quota, zero-PII logging, built-in load generator) |
| `crates/weiyi-core/` | Client domain core (`OpenMLS` + `SQLCipher` atomic transactions, state machines, dual-relay sync, route anti-rollback, crash fault injection) |
| `crates/weiyi-ffi/` | C-ABI / JNI bindings (`include/weiyi_ffi.h`, `include/openchat_ios.h`), background I/O worker, in-memory QR codec, and shared mobile presentation (`src/mobile/`) |
| `crates/weiyi-e2e/` | Multi-process / dual-HTTPS-relay acceptance suite (`T01`–`T13`), real crash worker tests, iOS C-ABI E2E test, and performance benchmarks |
| `apps/openchat_android/` | Primary Android client (`0.2.1`, Java + Android SDK 36 + NDK r26d), Keystore bridge, camera luminance QR scanner, and reproducible APK builder |
| `apps/openchat_ios/` | Primary iPhone client (`0.1.0`, iOS 16+ Swift / UIKit), passcode-bound Keychain vault, `CVPixelBuffer` Y-plane QR scanner, Xcode project, and XCTest suite |
| `apps/weiyi_android/` | Historical Flutter reference client retained only for visual/behavioral comparison (not used to build current Rust APKs) |
| `deploy/` | Dual-node `N1`/`N2` HTTPS deployment (`Dockerfile`, `docker-compose.yml`, `systemd`, TLS health check, rollback SOP, capacity benchmark scripts) |
| `docs/` | Scope, threat model, ADR-001, state machines, frozen `/v1` API contract, third-party license inventory, and verification records |

> **Identifier Note**: Current product branding is **OpenChat**. Crate names (`weiyi-*`), binary names (`weiyi-relay`), invite prefixes (`weiyi:v1:invite:`), and `WEIYI_*` environment variables are retained for wire/storage compatibility with earlier WeiYi builds.

---

## Quick Build & Verification

### 1. Rust Workspace (Unit Tests, M0 Probes, T01–T13 & iOS C-ABI E2E)

Prerequisites: Rust `stable`, a C toolchain, and `perl` (for `bundled-sqlcipher-vendored-openssl`; Windows MSVC additionally requires NASM and Strawberry Perl).

```bash
# Run all 72 workspace tests (including T01-T13, multi-client onboarding, and iOS C-ABI E2E)
cargo test --workspace --locked --features weiyi-e2e/ios-bridge -- --test-threads=1

# Build standalone release relay binary
cargo build --release -p weiyi-relay --bin weiyi-relay
```

### 2. Android Native Client (`apps/openchat_android/`)

Prerequisites: OpenJDK 17, Python 3, Android SDK Platform 36, Build Tools `36.0.0`, NDK `26.3.11579264`, Rust targets (`aarch64-linux-android`, `armv7-linux-androideabi`, `x86_64-linux-android`), and `cargo-ndk`.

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

### 3. iPhone Native Client (`apps/openchat_ios/`)

Prerequisites: macOS with Apple Xcode (`iphoneos` & `iphonesimulator` SDKs) and Rust targets (`aarch64-apple-ios`, `aarch64-apple-ios-sim`). Full details in [apps/openchat_ios/README.md](apps/openchat_ios/README.md).

```bash
bash scripts/lint-ios.sh
bash apps/openchat_ios/qa/bridge-smoke.sh
bash apps/openchat_ios/qa/bridge-e2e.sh
```

### 4. Self-Hosted Dual HTTPS Relays (`N1` / `N2`)

```bash
cargo run --release -p weiyi-relay --bin weiyi-relay -- gen-secret
# Configure TLS certificates and deploy/config/relay-n1.toml + relay-n2.toml per deploy/README.md
docker compose -f deploy/docker-compose.yml up -d
./deploy/scripts/self-check.sh https://relay-n1.example.org
./deploy/scripts/self-check.sh https://relay-n2.example.org
```

### 5. Clean-Clone Repository Hygiene Check

```bash
bash scripts/check-clean-clone.sh
```

---

## Documentation & License

- **Master Handoff, Progress & Complete File Index**: [OPENCHAT.md](OPENCHAT.md)
- **Engineering Hard Rules**: [AGENTS.md](AGENTS.md)
- **Scope, Threat Model & Protocol ADR**: [docs/scope.md](docs/scope.md) · [docs/threat-model.md](docs/threat-model.md) · [docs/adr-001-protocol.md](docs/adr-001-protocol.md) · [docs/state-machines.md](docs/state-machines.md) · [docs/api-contract.md](docs/api-contract.md)
- **iOS Build & Privacy Guide**: [apps/openchat_ios/README.md](apps/openchat_ios/README.md)
- **Self-Hosted Relay Operations**: [deploy/README.md](deploy/README.md) · [deploy/HOME_PRIVATE_NETWORK.md](deploy/HOME_PRIVATE_NETWORK.md) · [deploy/ROLLBACK.md](deploy/ROLLBACK.md)
- **Security Policy & Contributing**: [SECURITY.md](SECURITY.md) · [CONTRIBUTING.md](CONTRIBUTING.md)
- **License**: Released under the [MIT License](LICENSE). Third-party dependency notices and `MPL-2.0` source channels are documented in [docs/licenses-and-deps.md](docs/licenses-and-deps.md), [apps/openchat_android/src/main/assets/THIRD_PARTY_NOTICES.txt](apps/openchat_android/src/main/assets/THIRD_PARTY_NOTICES.txt), and [apps/openchat_ios/Resources/THIRD_PARTY_NOTICES.txt](apps/openchat_ios/Resources/THIRD_PARTY_NOTICES.txt).
