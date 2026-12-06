<div align="center">

<img src="apps/openchat_ios/Resources/Assets.xcassets/AppIcon.appiconset/OpenChat.png" alt="OpenChat Icon" width="76" />

# OpenChat

**親しい知人・最大 20 名の小規模チーム向け、招待制・分散型 E2E 暗号化テキストメッセンジャー**  
*共通 Rust コア（OpenMLS + HPKE + SQLCipher） · Flutter / WebView 不使用 · 5.03 MiB Android & 4.41 MiB iOS*

[简体中文](README.md) · [English](README.en.md) · [Русский](README.ru.md) · **日本語**

[![OpenChat CI](https://github.com/huangxx141-creator/openchat/actions/workflows/ci.yml/badge.svg)](https://github.com/huangxx141-creator/openchat/actions/workflows/ci.yml)
[![OpenChat iOS](https://github.com/huangxx141-creator/openchat/actions/workflows/ios.yml/badge.svg)](https://github.com/huangxx141-creator/openchat/actions/workflows/ios.yml)
[![Pre-Release](https://img.shields.io/github/v/release/huangxx141-creator/openchat?include_prereleases&color=17675E)](https://github.com/huangxx141-creator/openchat/releases/tag/v0.2.1-preview)
[![License: MIT](https://img.shields.io/badge/License-MIT-17675E.svg)](LICENSE)
[![E2E: OpenMLS RFC 9420](https://img.shields.io/badge/E2E-OpenMLS%20RFC%209420-17675E.svg)](docs/adr-001-protocol.md)

<br />

<img src="docs/assets/openchat-preview.gif" alt="OpenChat Android & iOS Technical Preview" width="840" />

[プレビュー版をダウンロード](https://github.com/huangxx141-creator/openchat/releases/tag/v0.2.1-preview) · [仕様・索引](OPENCHAT.md) · [自己ホストリレー](deploy/README.md) · [脅威モデル](docs/threat-model.md) · [iOS ガイド](apps/openchat_ios/README.md)

</div>

---

> **技術プレビューに関するセキュリティ上の注意**: OpenChat `v1.1`（Android `0.2.1` / iOS `0.1.0`）は**第三者機関による暗号監査を受けていない技術プレビュー版**です。独自暗号の自作を厳禁し、標準化されたオープンソース実装（`OpenMLS`、`SQLCipher`、`ed25519-dalek`、`hmac`、`sha2`、`rustls`）のみを使用していますが、複数実機による公衆網越しの結合検証および非技術者ブラインドテストは未完了です。1アカウントにつき有効端末は1台（Android または iPhone）のみで、**クラウド復元機能はありません**。身体の安全に関わる高リスク環境での本番利用は避け、事前に [SECURITY.md](SECURITY.md) と [docs/threat-model.md](docs/threat-model.md) を必ずご確認ください。

---

## 開発の目的（OpenChat は何のために作られたのか）

既存の多くのチャットアプリは、電話番号の登録や連絡帳のアップロードを要求し、特定の運営会社の中央サーバーにアイデンティティと配送経路を縛り付けたうえで、タイムライン（モーメンツ）、公開チャンネル検索、広告・テレメトリ SDK、100 MiB を超える巨大な UI ランタイムで基本的なテキスト通信を覆い隠しています。

**OpenChat は、次の2つの明確な目的のために開発されました。**

1. **電話番号も公式中央サーバーも不要な、知人・少人数向けの純粋な暗号化テキスト通信ツール**:
   - **ローカル完結のアイデンティティ生成**: アカウント鍵（`Ed25519`）と端末クレデンシャルは端末内でオフライン生成されます。連絡先の追加は短命・使い切りの署名付き招待コードまたはコンパクト QR コード（`weiyi:v1:invite:`）と安全指紋（Safety Fingerprint）の照合によって行います。
   - **やることは2つだけ（同一バージョンで統合提供）**:
     1. **1対1のダイレクトチャット**: 検証済み2端末による **OpenMLS（RFC 9420 / RFC 9750）** グループ。
     2. **最大20名までの小規模グループチャット（オーナーおよび保留中の招待枠を含む）**: 本物の多人数 **OpenMLS TreeKEM** グループを使用し、1回のグループ暗号化から送信時点で凍結した宛先スナップショット（`RecipientSnapshot`）へ暗号文をファンアウトします（N個の個人チャットを繋ぎ合わせた偽装グループではありません）。新規参加者は参加前の過去ログを復号できず、退出・削除されたメンバーは新 Epoch 以降のメッセージを復号できません。
   - **完全に入れ替え可能な自己ホスト型「ダムリレー（Dumb Relay）」**: 推奨ノードは完全に削除でき、個人や小規模チームが 1 vCPU / 512 MiB 程度の VPS 2台（`N1` / `N2`）で HTTPS リレーを自己運用できます。リレーが受け取る外層封筒は6フィールド（`version`, `delivery_id`, `mailbox_handle`, `expires_at_ms`, `payload_len`, `ciphertext_b64`）のみで、`Read` / `Write` / `Ack` の権限分離トークン、延長なしの**7日間ハード有効期限**、受領削除後の再注入を防ぐ本文なし墓標（Tombstone）を備えます。

2. **クラッシュ耐性と超軽量性を実証するモバイル E2E クライアントの参照実装**:
   - **SQLCipher 同一トランザクションによるクラッシュ安全性**: OpenMLS の `StorageProvider` と業務テーブル（`Message`, `Outbox`, `InboxDedup`, `RecipientSnapshot`）を**同一の SQLCipher 暗号化データベース・同一トランザクション**でコミットします。暗号化直後・DB保存前・リレー ACK 前のどのタイミングでプロセスが強制終了しても、MLS ラチェットの分岐やメッセージ消失、未読数の重複は起きません。
   - **共通 Rust コア ＋ 約 5 MiB のネイティブ薄層シェル（Flutter / WebView 不使用）**: 画面状態・コマンド制御・メモリ内 QR エンコード/デコード（`qrcode` + `quircs`）を Rust（`crates/weiyi-ffi/src/mobile/`）に集約し、Android は **Java + Android SDK + Android Keystore**（`apps/openchat_android/`、ARM64 APK 約 5.03 MiB）、iPhone は **Swift + UIKit + iOS Keychain**（`apps/openchat_ios/`、シミュレータ ZIP 約 5.03 MiB / 未署名実機アーカイブ 4.35 MiB）で最小限に実装しています。

---

## 明確に「やらないこと」と誠実な境界

- **スコープ外（厳格に禁止している機能）**:
  - **タイムライン／モーメンツ機能は一切作らない**（画面入口・テーブル・API・将来用のプレースホルダすべて無し）。
  - **リッチメディア・肥大化機能の排除**: 画像、ファイル添付、音声メッセージ、音声/ビデオ通話、送金/ウォレット、ミニアプリ、ランキング、アプリ内ブラウザや招待内外部 URL の起動は行いません。
  - **監視的 UX の排除**: 既読通知（端末保存確認カウント `X/Y 台が受領` のみ表示）、入力中表示、オンライン状態表示、公開グループ検索、複数端末の同時オンラインやクラウド引き継ぎは提供しません。
- **メタデータと OS 制約に関する誠実な説明**:
  - **匿名通信網ではありません**: リレーは本文・表示名・内部受領証を読めず、デフォルトログにも IP や識別子を出しませんが、通信経路上やリレー上では `mailbox_handle`、`payload_len`、ファンアウトのタイミングが観測可能です（オニオンルーティング等は非搭載）。
  - **相手端末に届いた記録は遠隔消去できません**: ブロック、グループからの削除、「この端末の履歴削除」を行っても、相手端末で復号・保存済みの履歴は消えません。
  - **画面キャプチャ保護の OS 差**: Android は `FLAG_SECURE` を有効化しています。iOS には通常のシステムスクリーンショットを禁止する公開 API がないため、バックグラウンド移行時および画面収録・ミラーリング検知時にウィンドウをマスクし、SQLCipher ハンドルを閉じます。

---

## リポジトリ構成

| パス | 役割 |
| --- | --- |
| `crates/weiyi-protocol/` | 純 Rust 共通プロトコル契約層（6フィールド外層封筒、`Read`/`Write`/`Ack` トークン、7日間期限、HPKE 初回ハンドシェイク、署名付き招待・経路ロールバック防止） |
| `crates/weiyi-relay/` | 独立 HTTPS リレーサーバー（`axum` + `rustls` + SQLite WAL、復活防止 Tombstone、高水位クォータ、PII ゼロ構造化ログ、負荷試験機能） |
| `crates/weiyi-core/` | クライアント領域コア（`OpenMLS` + `SQLCipher` 同一トランザクション、状態遷移、二重リレー同期、クラッシュ障害注入） |
| `crates/weiyi-ffi/` | C-ABI / JNI ブリッジ（`include/weiyi_ffi.h`, `include/openchat_ios.h`）、非同期 I/O ワーカー、QR コーデック、共通モバイル画面層（`src/mobile/`） |
| `crates/weiyi-e2e/` | マルチプロセス＋二重 HTTPS リレー受入テストスイート（`T01`–`T13`）、実プロセスクラッシュ検証、iOS C-ABI E2E テスト、性能ベンチマーク |
| `apps/openchat_android/` | 現行 Android ネイティブ殻（`0.2.1`、Java + Android SDK 36 + NDK r26d）、Keystore 連携、輝度フレーム QR スキャナ、APK パッケージャ |
| `apps/openchat_ios/` | 現行 iPhone ネイティブ殻（`0.1.0`、iOS 16+ Swift / UIKit）、パスコード必須 Keychain、`CVPixelBuffer` Y平面 QR スキャナ、Xcode プロジェクト・XCTest |
| `apps/weiyi_android/` | 旧 Flutter 参照実装（視覚・挙動の比較回帰用として保持。現行 Rust APK のビルドには不使用） |
| `deploy/` | 二重ノード `N1`/`N2` HTTPS デプロイ一式（`Dockerfile`, `docker-compose.yml`, `systemd`, TLS 自己診断、ロールバック手順、負荷計測スクリプト） |
| `docs/` | スコープ定義、脅威モデル、ADR-001、状態遷移図、`/v1` API 契約、OSS ライセンス一覧、検証記録 |

---

## クイックビルドと検証コマンド

### 1. Rust ワークスペース全テスト（T01–T13 および iOS C-ABI E2E を含む全72項目）

```bash
cargo test --workspace --locked --features weiyi-e2e/ios-bridge -- --test-threads=1
cargo build --release -p weiyi-relay --bin weiyi-relay
```

### 2. Android クライアント（`apps/openchat_android/`）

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

### 3. iPhone クライアント（`apps/openchat_ios/`、macOS + Xcode）

詳細は [apps/openchat_ios/README.md](apps/openchat_ios/README.md) を参照してください。

```bash
bash scripts/lint-ios.sh
bash apps/openchat_ios/qa/bridge-smoke.sh
bash apps/openchat_ios/qa/bridge-e2e.sh
```

### 4. 自己ホスト型デュアル HTTPS リレー（`N1` / `N2`）

```bash
cargo run --release -p weiyi-relay --bin weiyi-relay -- gen-secret
docker compose -f deploy/docker-compose.yml up -d
./deploy/scripts/self-check.sh https://relay-n1.example.org
./deploy/scripts/self-check.sh https://relay-n2.example.org
```

### 5. クリーンクローン検査

```bash
bash scripts/check-clean-clone.sh
```

---

## ドキュメント案内・ライセンス

- **引き継ぎマスター文書・進捗・全ファイル索引**: [OPENCHAT.md](OPENCHAT.md)
- **リポジトリ協業・エンジニアリング規約**: [AGENTS.md](AGENTS.md)
- **設計・脅威モデル・プロトコル契約**: [docs/scope.md](docs/scope.md) · [docs/threat-model.md](docs/threat-model.md) · [docs/adr-001-protocol.md](docs/adr-001-protocol.md) · [docs/state-machines.md](docs/state-machines.md) · [docs/api-contract.md](docs/api-contract.md)
- **iOS ビルドとプライバシー仕様**: [apps/openchat_ios/README.md](apps/openchat_ios/README.md)
- **リレー運用・ロールバック**: [deploy/README.md](deploy/README.md) · [deploy/HOME_PRIVATE_NETWORK.md](deploy/HOME_PRIVATE_NETWORK.md) · [deploy/ROLLBACK.md](deploy/ROLLBACK.md)
- **セキュリティポリシー・コントリビューション**: [SECURITY.md](SECURITY.md) · [CONTRIBUTING.md](CONTRIBUTING.md)
- **ライセンス**: 本リポジトリのコードは [MIT License](LICENSE) の下で提供されます。サードパーティ製クレートのライセンス全文（`MPL-2.0` を含む）およびソース取得経路は [docs/licenses-and-deps.md](docs/licenses-and-deps.md)、[apps/openchat_android/src/main/assets/THIRD_PARTY_NOTICES.txt](apps/openchat_android/src/main/assets/THIRD_PARTY_NOTICES.txt)、[apps/openchat_ios/Resources/THIRD_PARTY_NOTICES.txt](apps/openchat_ios/Resources/THIRD_PARTY_NOTICES.txt) に収録されています。
