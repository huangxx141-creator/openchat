<div align="center">

<img src="apps/openchat_ios/Resources/Assets.xcassets/AppIcon.appiconset/OpenChat.png" alt="OpenChat Icon" width="76" />

# OpenChat

**Децентрализованный текстовый мессенджер по приглашениям со сквозным шифрованием (1-на-1 и группы до 20 участников)**  
*Общее ядро на Rust (OpenMLS + HPKE + SQLCipher) · Без Flutter и WebView · 5.03 МиБ Android и 4.41 МиБ iOS*

[简体中文](README.md) · [English](README.en.md) · **Русский** · [日本語](README.ja.md)

[![OpenChat CI](https://github.com/huangxx141-creator/openchat/actions/workflows/ci.yml/badge.svg)](https://github.com/huangxx141-creator/openchat/actions/workflows/ci.yml)
[![OpenChat iOS](https://github.com/huangxx141-creator/openchat/actions/workflows/ios.yml/badge.svg)](https://github.com/huangxx141-creator/openchat/actions/workflows/ios.yml)
[![Pre-Release](https://img.shields.io/github/v/release/huangxx141-creator/openchat?include_prereleases&color=17675E)](https://github.com/huangxx141-creator/openchat/releases/tag/v0.2.1-preview)
[![License: MIT](https://img.shields.io/badge/License-MIT-17675E.svg)](LICENSE)
[![E2E: OpenMLS RFC 9420](https://img.shields.io/badge/E2E-OpenMLS%20RFC%209420-17675E.svg)](docs/adr-001-protocol.md)

<br />

<img src="docs/assets/openchat-preview.gif" alt="OpenChat Android & iOS Technical Preview" width="840" />

[Скачать тестовые сборки](https://github.com/huangxx141-creator/openchat/releases/tag/v0.2.1-preview) · [Спецификация и индекс](OPENCHAT.md) · [Самохостинг реле](deploy/README.md) · [Модель угроз](docs/threat-model.md) · [Инструкция iOS](apps/openchat_ios/README.md)

</div>

---

> **Предупреждение о статусе технического превью**: OpenChat `v1.1` (Android `0.2.1` / iOS `0.1.0`) — это **техническое превью без независимого стороннего криптографического аудита**. Несмотря на отказ от самописных криптопримитивов и использование проверенных реализаций (`OpenMLS`, `SQLCipher`, `ed25519-dalek`, `hmac`, `sha2`, `rustls`), проект ещё не прошёл полевую приёмку на нескольких физических телефонах в разных сетях и не предназначен для сценариев с угрозой жизни и безопасности. Один аккаунт привязан ровно к одному активному устройству (Android или iPhone) **без облачного восстановления**. Перед запуском изучите [SECURITY.md](SECURITY.md) и [docs/threat-model.md](docs/threat-model.md).

---

## Назначение проекта: зачем создан OpenChat

Большинство современных мессенджеров требуют номер телефона, выгружают адресную книгу, жёстко привязывают пользователя к единственной облачной инфраструктуре владельца и превращают обычную переписку в комбайн с лентами новостей, публичными каналами, рекламными SDK и тяжёлыми кроссплатформенными движками на сотни мегабайт.

**OpenChat создан ради двух чётких инженерных и практических целей:**

1. **Минималистичная текстовая связь для круга знакомых без привязки к центральным серверам**:
   - **Без номера телефона, адресной книги и единого реестра аккаунтов**: ключи личности (`Ed25519`) и учётные данные устройства генерируются локально на телефоне. Добавление контакта происходит по одноразовому подписанному коду приглашения или компактному QR-коду (`weiyi:v1:invite:`) с обязательной сверкой отпечатка безопасности.
   - **Строго две функции в единой поставке**:
     1. **Личный чат 1-на-1** поверх полноценной двухэлементной группы **OpenMLS (RFC 9420 / RFC 9750)**.
     2. **Малый групповой чат (до 20 аккаунтов, включая владельца и ожидающие приглашения)** на базе настоящей многопользовательской группы **OpenMLS TreeKEM** — сообщение шифруется один раз на группу и рассылается по зафиксированному в момент отправки снимку получателей `RecipientSnapshot` (никакой имитации группы через N личных чатов). Новые участники не могут расшифровать старую переписку до вступления, а удалённые или вышедшие участники теряют доступ к сообщениям новых эпох.
   - **Реальная децентрализация и заменяемые «немые» HTTPS-реле**: любые рекомендованные узлы можно полностью удалить. Пользователь или небольшая команда может поднять два собственных HTTPS-узла (`N1` / `N2`, от 1 vCPU / 512 МиБ ОЗУ) для 7-дневной офлайн-доставки и отказоустойчивости. Реле принимает только 6 внешних полей конверта (`version`, `delivery_id`, `mailbox_handle`, `expires_at_ms`, `payload_len`, `ciphertext_b64`), разделяет мандаты `Read` / `Write` / `Ack`, никогда не продлевает исходный 7-дневный TTL и после подтверждения оставляет пустую метку-надгробие (`tombstone`) до истечения срока, исключая повторное «воскрешение» удалённого шифротекста.

2. **Проверяемый инженерный эталон лёгкого и отказоустойчивого мобильного E2E-клиента**:
   - **Атомарность при сбоях и падениях процесса**: состояние `StorageProvider` протокола OpenMLS и прикладные таблицы (`Message`, `Outbox`, `InboxDedup`, `RecipientSnapshot`) хранятся в **одной зашифрованной БД SQLCipher** и фиксируются **в одной транзакции**. Аварийное завершение до отправки, до записи или до ACK на реле не приводит к рассинхронизации криптографического храповика (ratchet), потере сообщений или дублированию непрочитанных.
   - **Единое ядро на Rust + тонкие нативные оболочки ~5 МиБ (без Flutter и WebView)**: логика экранов, состояния и обработка QR в памяти (`qrcode` + `quircs`) реализованы в Rust (`crates/weiyi-ffi/src/mobile/`), а платформенный слой минимален: **Java + Android SDK + Android Keystore** на Android (`apps/openchat_android/`, ~5.03 МиБ ARM64 APK) и **Swift + UIKit + iOS Keychain** на iPhone (`apps/openchat_ios/`, ~5.03 МиБ архив для симулятора / 4.35 МиБ неподписанный архив для устройства).

---

## Чего в проекте нет и честные границы безопасности

- **Сознательно исключено из объёма проекта (жёсткие красные линии)**:
  - **Никаких лент («Моментов» / Stories)** — ни в интерфейсе, ни в схеме БД, ни в API.
  - **Никакого медиа-комбайна**: нет картинок, файлов, голосовых сообщений, аудио- и видеозвонков, переводов/кошельков, мини-приложений, рейтингов и встроенного браузера / перехода по внешним URL из приглашений.
  - **Никаких механик слежки за вниманием**: нет отчётов о прочтении (только счётчик сохранения на устройствах участников вида `X/Y`), индикаторов набора текста, статуса «в сети», публичного поиска групп и облачной мультиустройственности.
- **Честные границы метаданных и платформ**:
  - **Не анонимная сеть**: реле не видит открытый текст, имена и внутренние квитанции и не пишет IP/идентификаторы в логи по умолчанию, однако наблюдатель сети или оператор реле видит `mailbox_handle`, `payload_len` и тайминги веерной рассылки (луковой маршрутизации / микснета в v1.1 нет).
  - **Доставленные сообщения нельзя стереть удалённо**: блокировка контакта, исключение из группы или очистка локальной истории не удаляют уже расшифрованные записи на устройстве собеседника.
  - **Различия защиты экрана ОС**: на Android включён `FLAG_SECURE`; в iOS нет публичного API для запрета обычных системных скриншотов (iOS-клиент закрывает окно защитным экраном при сворачивании и записи/трансляции экрана, а при уходе в фон закрывает дескриптор SQLCipher).

---

## Архитектура и структура репозитория

| Путь | Назначение |
| --- | --- |
| `crates/weiyi-protocol/` | Общие контракты на чистом Rust: 6-польный внешний конверт, раздельные мандаты `Read`/`Write`/`Ack`, жёсткий TTL 7 дней, HPKE-рукопожатие контактов, подписанные приглашения и защита маршрутов от отката |
| `crates/weiyi-relay/` | Автономный HTTPS-сервер реле (`axum` + `rustls` + SQLite WAL, tombstone-защита от повторов, квоты диска, логи без PII, встроенный генератор нагрузки) |
| `crates/weiyi-core/` | Доменное ядро клиента (`OpenMLS` + атомарные транзакции `SQLCipher`, конечные автоматы, синхронизация с двумя реле, инъекция сбоев) |
| `crates/weiyi-ffi/` | C-ABI / JNI мост (`include/weiyi_ffi.h`, `include/openchat_ios.h`), фоновый поток ввода-вывода, QR-кодек в памяти и общие мобильные представления (`src/mobile/`) |
| `crates/weiyi-e2e/` | Матрица сквозной приёмки `T01`–`T13` (независимые процессы + два HTTPS-реле + реальные падения дочернего процесса), E2E-тест iOS C-ABI и бенчмарки |
| `apps/openchat_android/` | Основной клиент Android (`0.2.1`, Java + Android SDK 36 + NDK r26d), мост к Keystore, сканер QR по яркости кадра и сборщик APK |
| `apps/openchat_ios/` | Основной клиент iPhone (`0.1.0`, iOS 16+ Swift / UIKit), хранилище Keychain с требованием код-пароля, сканер Y-плоскости `CVPixelBuffer`, проект Xcode и тесты XCTest |
| `apps/weiyi_android/` | Исторический эталонный клиент на Flutter (сохранён только для регрессионного сравнения, не участвует в сборке актуальных Rust APK) |
| `deploy/` | Пакет развёртывания двух HTTPS-узлов `N1`/`N2` (`Dockerfile`, `docker-compose.yml`, `systemd`, самопроверка TLS, регламент отката и нагрузочные скрипты) |
| `docs/` | Границы продукта, модель угроз, ADR-001, диаграммы состояний, замороженный контракт `/v1`, реестр лицензий и отчёты верификации |

---

## Быстрая сборка и проверка

### 1. Rust Workspace (модульные тесты, пробы M0, матрица T01–T13 и iOS C-ABI E2E)

Требования: Rust `stable`, компилятор C и `perl` (для сборки OpenSSL в составе `bundled-sqlcipher-vendored-openssl`; на Windows MSVC также нужны NASM и Strawberry Perl).

```bash
# Полный прогон всех 72 тестов рабочего пространства
cargo test --workspace --locked --features weiyi-e2e/ios-bridge -- --test-threads=1

# Сборка релизного бинарника реле
cargo build --release -p weiyi-relay --bin weiyi-relay
```

### 2. Нативный клиент Android (`apps/openchat_android/`)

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

### 3. Нативный клиент iPhone (`apps/openchat_ios/`)

Требования: macOS с установленным Xcode (`iphoneos` и `iphonesimulator` SDK) и таргеты Rust (`aarch64-apple-ios`, `aarch64-apple-ios-sim`). Подробная инструкция: [apps/openchat_ios/README.md](apps/openchat_ios/README.md).

```bash
bash scripts/lint-ios.sh
bash apps/openchat_ios/qa/bridge-smoke.sh
bash apps/openchat_ios/qa/bridge-e2e.sh
```

### 4. Развёртывание двух собственных HTTPS-реле (`N1` / `N2`)

```bash
cargo run --release -p weiyi-relay --bin weiyi-relay -- gen-secret
docker compose -f deploy/docker-compose.yml up -d
./deploy/scripts/self-check.sh https://relay-n1.example.org
./deploy/scripts/self-check.sh https://relay-n2.example.org
```

### 5. Проверка чистоты клона репозитория

```bash
bash scripts/check-clean-clone.sh
```

---

## Навигация по документации и лицензия

- **Главный паспорт сдачи, статус и полный индекс файлов**: [OPENCHAT.md](OPENCHAT.md)
- **Жёсткие инженерные правила репозитория**: [AGENTS.md](AGENTS.md)
- **Архитектура, модель угроз и протокол**: [docs/scope.md](docs/scope.md) · [docs/threat-model.md](docs/threat-model.md) · [docs/adr-001-protocol.md](docs/adr-001-protocol.md) · [docs/state-machines.md](docs/state-machines.md) · [docs/api-contract.md](docs/api-contract.md)
- **Сборка и защита данных на iOS**: [apps/openchat_ios/README.md](apps/openchat_ios/README.md)
- **Эксплуатация реле и откат**: [deploy/README.md](deploy/README.md) · [deploy/HOME_PRIVATE_NETWORK.md](deploy/HOME_PRIVATE_NETWORK.md) · [deploy/ROLLBACK.md](deploy/ROLLBACK.md)
- **Политика безопасности и участие в разработке**: [SECURITY.md](SECURITY.md) · [CONTRIBUTING.md](CONTRIBUTING.md)
- **Лицензия**: исходный код распространяется по лицензии [MIT License](LICENSE). Полные тексты лицензий сторонних пакетов (включая `MPL-2.0`) приведены в [docs/licenses-and-deps.md](docs/licenses-and-deps.md), [apps/openchat_android/src/main/assets/THIRD_PARTY_NOTICES.txt](apps/openchat_android/src/main/assets/THIRD_PARTY_NOTICES.txt) и [apps/openchat_ios/Resources/THIRD_PARTY_NOTICES.txt](apps/openchat_ios/Resources/THIRD_PARTY_NOTICES.txt).
