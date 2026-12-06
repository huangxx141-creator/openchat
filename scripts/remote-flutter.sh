#!/usr/bin/env bash
# OpenChat 远端 Windows 构建机 Flutter / Android Gradle 调度脚本
# 用法：
#   scripts/remote-flutter.sh <slot> [选项...] <flutter-args...>
# 可选选项（位于 <slot> 之后、<flutter-args...> 之前）：
#   --sync-jnilibs   将远端 <BUILD_ROOT>\android_jnilibs_<slot>\* 同步进 android/app/src/main/jniLibs/
#   --pull-lock      命令成功后把远端 apps/weiyi_android/pubspec.lock 拉回本机仓库
#   --pull-goldens   命令成功后把远端 apps/weiyi_android/screenshots/*.png 拉回本机仓库
#   --inspect-apk    命令成功后校验输出 APK 体积、SHA-256 及内置 lib/*/libweiyi_ffi.so 架构清单
#   --pull-apk       命令成功后将 Release APK 拉回本机 dist/weiyi-release.apk（已 .gitignore）
# 配置来源：环境变量或仓库根目录未追踪的 .env.local（参考 .env.local.example）

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

if [[ -f "${REPO_ROOT}/.env.local" ]]; then
  set -a
  # shellcheck disable=SC1091
  source "${REPO_ROOT}/.env.local"
  set +a
fi

if [[ $# -lt 2 ]]; then
  echo "用法: $0 <slot> [--sync-jnilibs] [--pull-lock] [--pull-goldens] [--inspect-apk] [--pull-apk] <flutter-args...>" >&2
  echo "示例: $0 ui --pull-lock pub get" >&2
  echo "示例: $0 ui test" >&2
  echo "示例: $0 apk --sync-jnilibs --inspect-apk build apk --release" >&2
  exit 2
fi

SLOT="$1"
shift

if [[ ! "$SLOT" =~ ^[A-Za-z0-9_-]+$ ]]; then
  echo "错误: slot 名称仅允许字母、数字、下划线与连字符，收到: $SLOT" >&2
  exit 2
fi

SYNC_JNILIBS=0
PULL_LOCK=0
PULL_GOLDENS=0
INSPECT_APK=0
PULL_APK=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --sync-jnilibs) SYNC_JNILIBS=1; shift ;;
    --pull-lock) PULL_LOCK=1; shift ;;
    --pull-goldens) PULL_GOLDENS=1; shift ;;
    --inspect-apk) INSPECT_APK=1; shift ;;
    --pull-apk) PULL_APK=1; shift ;;
    --) shift; break ;;
    *) break ;;
  esac
done

if [[ $# -lt 1 ]]; then
  echo "错误: 缺少 <flutter-args...>" >&2
  exit 2
fi

if [[ -z "${WEIYI_REMOTE_HOST:-}" ]]; then
  echo "错误: 未配置 WEIYI_REMOTE_HOST。请复制 .env.local.example 为 .env.local 并填写远端构建机 SSH 主机。" >&2
  exit 2
fi

REMOTE_HOST="${WEIYI_REMOTE_HOST}"
REMOTE_ROOT="${WEIYI_REMOTE_BUILD_ROOT:-D:\\weiyi_build}"
if [[ "${REMOTE_ROOT}" =~ ^([A-Za-z]:)([^\\/].*)$ ]]; then
  REMOTE_ROOT="${BASH_REMATCH[1]}\\${BASH_REMATCH[2]}"
fi
REMOTE_ROOT_UNIX="${REMOTE_ROOT//\\//}"
NDK_VERSION="${WEIYI_ANDROID_NDK_VERSION:-26.3.11579264}"
RUN_ID="$$_$(date +%s)_${RANDOM}"
REMOTE_TMP_WIN="${REMOTE_ROOT}\\tmp"
REMOTE_TAR_WIN="${REMOTE_TMP_WIN}\\flutter_${SLOT}_${RUN_ID}.tar.gz"
REMOTE_TAR_UNIX="${REMOTE_ROOT_UNIX}/tmp/flutter_${SLOT}_${RUN_ID}.tar.gz"
REMOTE_PS1_WIN="${REMOTE_TMP_WIN}\\run_flutter_${SLOT}_${RUN_ID}.ps1"
REMOTE_STAGING_WIN="${REMOTE_ROOT}\\staging\\flutter_${SLOT}_${RUN_ID}"
REMOTE_STAGING_UNIX="${REMOTE_ROOT_UNIX}/staging/flutter_${SLOT}_${RUN_ID}"
REMOTE_SLOT_WIN="${REMOTE_ROOT}\\slots\\flutter_${SLOT}"
REMOTE_APP_UNIX="${REMOTE_ROOT_UNIX}/slots/flutter_${SLOT}/apps/weiyi_android"
REMOTE_GOLDENS_TAR_UNIX="${REMOTE_ROOT_UNIX}/tmp/goldens_${SLOT}_${RUN_ID}.tar.gz"

if [[ ! -d "${REPO_ROOT}/apps/weiyi_android" ]]; then
  echo "错误: 未找到 ${REPO_ROOT}/apps/weiyi_android 目录" >&2
  exit 2
fi

LOCAL_TMP="$(mktemp -d "${TMPDIR:-/tmp}/weiyi-rf.XXXXXX")"
trap 'rm -rf "${LOCAL_TMP}"' EXIT

LOCAL_TAR="${LOCAL_TMP}/flutter_${SLOT}_${RUN_ID}.tar.gz"
LOCAL_PS1="${LOCAL_TMP}/run_flutter_${SLOT}_${RUN_ID}.ps1"

SYNC_ITEMS=("apps/weiyi_android")
[[ -f "${REPO_ROOT}/crates/weiyi-ffi/include/weiyi_ffi.h" ]] && SYNC_ITEMS+=("crates/weiyi-ffi/include/weiyi_ffi.h")

COPYFILE_DISABLE=1 tar \
  -C "${REPO_ROOT}" \
  --exclude='apps/weiyi_android/build' \
  --exclude='apps/weiyi_android/.dart_tool' \
  --exclude='apps/weiyi_android/android/.gradle' \
  --exclude='apps/weiyi_android/android/app/src/main/jniLibs' \
  --exclude='apps/weiyi_android/android/local.properties' \
  --exclude='.DS_Store' \
  --exclude='._*' \
  --exclude='*.apk' \
  --exclude='*.aab' \
  --exclude='*.jks' \
  --exclude='*.keystore' \
  --exclude='*.weiyi-provision.json' \
  --exclude='key.properties' \
  --exclude='.env*' \
  -czf "${LOCAL_TAR}" "${SYNC_ITEMS[@]}"

python3 - "${LOCAL_PS1}" "${SLOT}" "${REMOTE_ROOT}" "${REMOTE_TAR_WIN}" "${REMOTE_TAR_UNIX}" "${REMOTE_STAGING_WIN}" "${REMOTE_STAGING_UNIX}" "${REMOTE_SLOT_WIN}" "${REMOTE_PS1_WIN}" "${NDK_VERSION}" "${SYNC_JNILIBS}" "${PULL_GOLDENS}" "${INSPECT_APK}" "${REMOTE_GOLDENS_TAR_UNIX}" "$@" <<'PY'
import base64
import json
import sys

out_path = sys.argv[1]
slot = sys.argv[2]
remote_root = sys.argv[3]
remote_tar_win = sys.argv[4]
remote_tar_unix = sys.argv[5]
remote_staging_win = sys.argv[6]
remote_staging_unix = sys.argv[7]
remote_slot_win = sys.argv[8]
remote_ps1_win = sys.argv[9]
ndk_version = sys.argv[10]
sync_jnilibs = sys.argv[11] == "1"
pull_goldens = sys.argv[12] == "1"
inspect_apk = sys.argv[13] == "1"
remote_goldens_tar_unix = sys.argv[14]
flutter_args = sys.argv[15:]

payload = {
    "slot": slot,
    "remote_root": remote_root,
    "remote_tar_win": remote_tar_win,
    "remote_tar_unix": remote_tar_unix,
    "remote_staging_win": remote_staging_win,
    "remote_staging_unix": remote_staging_unix,
    "remote_slot_win": remote_slot_win,
    "remote_ps1_win": remote_ps1_win,
    "ndk_version": ndk_version,
    "sync_jnilibs": sync_jnilibs,
    "pull_goldens": pull_goldens,
    "inspect_apk": inspect_apk,
    "remote_goldens_tar_unix": remote_goldens_tar_unix,
    "flutter_args": flutter_args,
}
payload_b64 = base64.b64encode(json.dumps(payload, ensure_ascii=False).encode("utf-8")).decode("ascii")

ps_script = f"""$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$OutputEncoding = [System.Text.UTF8Encoding]::new($false)

$cfgJson = [System.Text.Encoding]::UTF8.GetString([System.Convert]::FromBase64String('{payload_b64}'))
$cfg = ConvertFrom-Json -InputObject $cfgJson

$remoteRoot = $cfg.remote_root
$tarWin = $cfg.remote_tar_win
$tarUnix = $cfg.remote_tar_unix
$stagingWin = $cfg.remote_staging_win
$stagingUnix = $cfg.remote_staging_unix
$slotDir = $cfg.remote_slot_win
$selfPs1 = $cfg.remote_ps1_win
$appDir = Join-Path $slotDir 'apps\\weiyi_android'

$tmpDir = Join-Path $remoteRoot 'tmp'
$flutterHome = Join-Path $remoteRoot 'tools\\flutter'
$flutterBin = Join-Path $flutterHome 'bin'
$jdkHome = Join-Path $remoteRoot 'tools\\jdk17'
$androidSdk = Join-Path $remoteRoot 'android-sdk'
$androidNdk = Join-Path $androidSdk ('ndk\\' + $cfg.ndk_version)
$pubCache = Join-Path $remoteRoot 'pub_cache'
$gradleHome = Join-Path $remoteRoot 'gradle_home'
$androidUserHome = Join-Path $remoteRoot 'android_user_home'
$avdHome = Join-Path $remoteRoot 'avd'
$jniLibsSrc = Join-Path $remoteRoot ('android_jnilibs_' + $cfg.slot)
$jniLibsDst = Join-Path $appDir 'android\\app\\src\\main\\jniLibs'

foreach ($d in @($remoteRoot, $tmpDir, $slotDir, $stagingWin, $pubCache, $gradleHome, $androidUserHome, $avdHome)) {{
    if (-not (Test-Path $d)) {{
        New-Item -ItemType Directory -Force -Path $d | Out-Null
    }}
}}

try {{
    & tar.exe -xzf $tarUnix -C $stagingUnix
    $tarRc = $LASTEXITCODE
    if ($tarRc -ne 0) {{
        Write-Error ('tar 解压失败，退出码: ' + $tarRc)
        exit $tarRc
    }}

    # 保留增量缓存目录（build / .dart_tool / .gradle / jniLibs）与生成的 local.properties
    & robocopy $stagingWin $slotDir /MIR /FFT /XD build .dart_tool .gradle jniLibs /XF local.properties /R:2 /W:1 /NP /NFL /NDL /NJH /NJS | Out-Null
    $rc = $LASTEXITCODE
    if ($rc -ge 8) {{
        Write-Error ('robocopy 同步失败，退出码: ' + $rc)
        exit $rc
    }}
}} finally {{
    if (Test-Path $stagingWin) {{
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $stagingWin
    }}
    if (Test-Path $tarWin) {{
        Remove-Item -Force -ErrorAction SilentlyContinue $tarWin
    }}
}}

try {{
    if (-not (Test-Path (Join-Path $flutterBin 'flutter.bat'))) {{
        Write-Error ('远端尚未部署 Flutter SDK: ' + $flutterBin)
        exit 1
    }}

    # 全部缓存、SDK、Gradle、Pub 与临时文件强制锁定在 WEIYI_REMOTE_BUILD_ROOT 下（绝不写 C: 盘）
    $env:TEMP = $tmpDir
    $env:TMP = $tmpDir
    $env:PUB_CACHE = $pubCache
    $env:GRADLE_USER_HOME = $gradleHome
    $env:ANDROID_HOME = $androidSdk
    $env:ANDROID_SDK_ROOT = $androidSdk
    $env:ANDROID_NDK_HOME = $androidNdk
    $env:ANDROID_NDK_ROOT = $androidNdk
    $env:ANDROID_USER_HOME = $androidUserHome
    $env:ANDROID_AVD_HOME = $avdHome
    $env:JAVA_HOME = $jdkHome
    $env:FLUTTER_SUPPRESS_ANALYTICS = 'true'
    $env:CI = 'true'

    $pathParts = New-Object System.Collections.Generic.List[string]
    $pathParts.Add($flutterBin)
    $pathParts.Add((Join-Path $jdkHome 'bin'))
    $pathParts.Add((Join-Path $androidSdk 'platform-tools'))
    $pathParts.Add((Join-Path $androidSdk 'cmdline-tools\\latest\\bin'))
    $pathParts.Add($env:PATH)
    $env:PATH = ($pathParts -join ';')

    # 自动生成远端 android/local.properties（指向 D 盘 Flutter 与 Android SDK）
    $androidDir = Join-Path $appDir 'android'
    if (Test-Path $androidDir) {{
        $sdkEsc = $androidSdk.Replace('\\', '\\\\')
        $flEsc = $flutterHome.Replace('\\', '\\\\')
        $localProps = "sdk.dir=$sdkEsc`r`nflutter.sdk=$flEsc`r`n"
        [System.IO.File]::WriteAllText((Join-Path $androidDir 'local.properties'), $localProps, [System.Text.UTF8Encoding]::new($false))
    }}

    if ($cfg.sync_jnilibs) {{
        if (-not (Test-Path $jniLibsSrc)) {{
            Write-Error ('未找到远端 jniLibs 目录: ' + $jniLibsSrc)
            exit 1
        }}
        New-Item -ItemType Directory -Force -Path $jniLibsDst | Out-Null
        & robocopy $jniLibsSrc $jniLibsDst /MIR /FFT /R:2 /W:1 /NP /NFL /NDL /NJH /NJS | Out-Null
        if ($LASTEXITCODE -ge 8) {{
            Write-Error ('同步 jniLibs 失败，退出码: ' + $LASTEXITCODE)
            exit $LASTEXITCODE
        }}
        Write-Output '==> 已合入远端三架构 libweiyi_ffi.so:'
        Get-ChildItem -Path $jniLibsDst -Filter '*.so' -Recurse | ForEach-Object {{
            Write-Output ('  ' + $_.FullName + ' (' + $_.Length + ' bytes)')
        }}
    }}

    Set-Location $appDir
    $flutterArgs = @($cfg.flutter_args)
    $ErrorActionPreference = 'Continue'
    & (Join-Path $flutterBin 'flutter.bat') --no-version-check @flutterArgs
    $exitCode = $LASTEXITCODE
    if ($null -eq $exitCode) {{ $exitCode = 0 }}
    if ($exitCode -ne 0) {{
        exit $exitCode
    }}

    $ErrorActionPreference = 'Stop'
    if ($cfg.pull_goldens) {{
        $shotsDir = Join-Path $appDir 'screenshots'
        if (Test-Path $shotsDir) {{
            & tar.exe -czf $cfg.remote_goldens_tar_unix -C $appDir screenshots
        }}
    }}

    if ($cfg.inspect_apk) {{
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $apkDir = Join-Path $appDir 'build\\app\\outputs\\flutter-apk'
        $apks = Get-ChildItem -Path $apkDir -Filter '*.apk' -ErrorAction SilentlyContinue
        if (-not $apks) {{
            Write-Error ('未找到编译输出 APK: ' + $apkDir)
            exit 1
        }}
        Write-Output '=== APK_INSPECTION ==='
        foreach ($apk in $apks) {{
            $sha = (Get-FileHash -Algorithm SHA256 -Path $apk.FullName).Hash.ToLowerInvariant()
            Write-Output ('APK=' + $apk.Name + ' SIZE=' + $apk.Length + ' SHA256=' + $sha)
            $zip = [System.IO.Compression.ZipFile]::OpenRead($apk.FullName)
            try {{
                $soEntries = $zip.Entries | Where-Object {{ $_.FullName -like 'lib/*/libweiyi_ffi.so' }} | Sort-Object FullName
                foreach ($e in $soEntries) {{
                    Write-Output ('  SO_ENTRY=' + $e.FullName + ' UNCOMPRESSED=' + $e.Length + ' COMPRESSED=' + $e.CompressedLength)
                }}
            }} finally {{
                $zip.Dispose()
            }}
        }}
    }}

    exit 0
}} finally {{
    if (Test-Path $selfPs1) {{
        Remove-Item -Force -ErrorAction SilentlyContinue $selfPs1
    }}
}}
"""

with open(out_path, "wb") as f:
    f.write(b"\xef\xbb\xbf" + ps_script.encode("utf-8"))
PY

scp -q -o BatchMode=yes -o ConnectTimeout=15 \
  "${LOCAL_TAR}" "${LOCAL_PS1}" "${REMOTE_HOST}:${REMOTE_ROOT_UNIX}/tmp/"

ssh -n -o BatchMode=yes -o ConnectTimeout=15 "${REMOTE_HOST}" \
  "powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -OutputFormat Text -File ${REMOTE_PS1_WIN}"

if [[ "${PULL_LOCK}" == "1" ]]; then
  scp -q -o BatchMode=yes -o ConnectTimeout=15 \
    "${REMOTE_HOST}:${REMOTE_APP_UNIX}/pubspec.lock" "${REPO_ROOT}/apps/weiyi_android/pubspec.lock"
  echo "[remote-flutter] 已拉回 apps/weiyi_android/pubspec.lock"
fi

if [[ "${PULL_GOLDENS}" == "1" ]]; then
  LOCAL_GOLDENS_TAR="${LOCAL_TMP}/goldens.tar.gz"
  if scp -q -o BatchMode=yes -o ConnectTimeout=15 \
    "${REMOTE_HOST}:${REMOTE_GOLDENS_TAR_UNIX}" "${LOCAL_GOLDENS_TAR}" 2>/dev/null; then
    tar -xzf "${LOCAL_GOLDENS_TAR}" -C "${REPO_ROOT}/apps/weiyi_android"
    ssh -n -o BatchMode=yes -o ConnectTimeout=15 "${REMOTE_HOST}" \
      "powershell -NoProfile -NonInteractive -Command \"Remove-Item -Force -ErrorAction SilentlyContinue '${REMOTE_ROOT}\\tmp\\goldens_${SLOT}_${RUN_ID}.tar.gz'\""
    echo "[remote-flutter] 已拉回 screenshots/*.png 至 apps/weiyi_android/screenshots/"
  fi
fi

if [[ "${PULL_APK}" == "1" ]]; then
  mkdir -p "${REPO_ROOT}/dist"
  scp -q -o BatchMode=yes -o ConnectTimeout=15 \
    "${REMOTE_HOST}:${REMOTE_APP_UNIX}/build/app/outputs/flutter-apk/app-release.apk" \
    "${REPO_ROOT}/dist/weiyi-release.apk"
  echo "[remote-flutter] 已拉回 Release APK 至 dist/weiyi-release.apk（未入 Git）"
fi
