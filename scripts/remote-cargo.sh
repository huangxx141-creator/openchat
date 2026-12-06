#!/usr/bin/env bash
# OpenChat 远端 Windows 构建机 Cargo / cargo-ndk 调度脚本（v4：脱敏 + 可复现冷构建）
# 用法：
#   scripts/remote-cargo.sh <slot> <cargo-args...>
#   scripts/remote-cargo.sh <slot> --verify-android-so
# 配置来源：环境变量或仓库根目录未追踪的 .env.local（参考 .env.local.example）：
#   WEIYI_REMOTE_HOST        必填，SSH 目标主机别名或 user@host
#   WEIYI_REMOTE_BUILD_ROOT  可选，远端构建根目录，默认 D:\weiyi_build
#   WEIYI_ANDROID_NDK_VERSION 可选，Android NDK 版本号，默认 26.3.11579264
# 说明：
#   1. 全部同步源码、CARGO_HOME、CARGO_TARGET_DIR、TEMP/TMP 均锁定在 WEIYI_REMOTE_BUILD_ROOT 下，绝不污染系统盘。
#   2. 使用本地临时 tar.gz + UTF-8(BOM) .ps1 经 scp (SFTP) 传输，再以 ssh -n 执行 powershell -File，
#      彻底规避 Windows OpenSSH ConPTY stdin EOF 挂起与命令行 8191 长度上限。
#   3. 远程解压后使用 robocopy /MIR /FFT 保留未修改文件时间戳（mtime），保证普通增量构建稳定。
#   4. 自动注入 Cargo、cargo-ndk、NASM、便携版 Strawberry Perl、Android NDK GNU make 与 LLVM bin 到 PATH。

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
  echo "用法: $0 <slot> <cargo-args...>" >&2
  echo "示例: $0 proto test --manifest-path crates/weiyi-protocol/Cargo.toml" >&2
  echo "示例: $0 ndk --verify-android-so" >&2
  exit 2
fi

SLOT="$1"
shift

if [[ ! "$SLOT" =~ ^[A-Za-z0-9_-]+$ ]]; then
  echo "错误: slot 名称仅允许字母、数字、下划线与连字符，收到: $SLOT" >&2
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
REMOTE_TAR_WIN="${REMOTE_TMP_WIN}\\src_${SLOT}_${RUN_ID}.tar.gz"
REMOTE_TAR_UNIX="${REMOTE_ROOT_UNIX}/tmp/src_${SLOT}_${RUN_ID}.tar.gz"
REMOTE_PS1_WIN="${REMOTE_TMP_WIN}\\run_${SLOT}_${RUN_ID}.ps1"
REMOTE_STAGING_WIN="${REMOTE_ROOT}\\staging\\${SLOT}_${RUN_ID}"
REMOTE_STAGING_UNIX="${REMOTE_ROOT_UNIX}/staging/${SLOT}_${RUN_ID}"
REMOTE_SLOT_WIN="${REMOTE_ROOT}\\slots\\${SLOT}"

if [[ ! -d "${REPO_ROOT}/crates" ]]; then
  echo "错误: 未找到 ${REPO_ROOT}/crates 目录" >&2
  exit 2
fi

LOCAL_TMP="$(mktemp -d "${TMPDIR:-/tmp}/weiyi-rc.XXXXXX")"
trap 'rm -rf "${LOCAL_TMP}"' EXIT

LOCAL_TAR="${LOCAL_TMP}/src_${SLOT}_${RUN_ID}.tar.gz"
LOCAL_PS1="${LOCAL_TMP}/run_${SLOT}_${RUN_ID}.ps1"

SYNC_ITEMS=()
[[ -f "${REPO_ROOT}/Cargo.toml" ]] && SYNC_ITEMS+=("Cargo.toml")
[[ -f "${REPO_ROOT}/Cargo.lock" ]] && SYNC_ITEMS+=("Cargo.lock")
[[ -d "${REPO_ROOT}/.cargo" ]] && SYNC_ITEMS+=(".cargo")
SYNC_ITEMS+=("crates")
SYNC_ITEMS+=("scripts/openssl-android-x86.cmd")
SYNC_ITEMS+=("deploy/config/relay-n1.toml" "deploy/config/relay-n2.toml")

VERIFY_SO_MODE="0"
if [[ "${1:-}" == "--verify-android-so" ]]; then
  VERIFY_SO_MODE="1"
else
  COPYFILE_DISABLE=1 tar \
    -C "${REPO_ROOT}" \
    --exclude='target' \
    --exclude='*/target' \
    --exclude='.DS_Store' \
    --exclude='._*' \
    --exclude='*.db' \
    --exclude='*.db-wal' \
    --exclude='*.db-shm' \
    -czf "${LOCAL_TAR}" "${SYNC_ITEMS[@]}"
fi

python3 - "${LOCAL_PS1}" "${SLOT}" "${REMOTE_ROOT}" "${REMOTE_TAR_WIN}" "${REMOTE_TAR_UNIX}" "${REMOTE_STAGING_WIN}" "${REMOTE_STAGING_UNIX}" "${REMOTE_SLOT_WIN}" "${REMOTE_PS1_WIN}" "${NDK_VERSION}" "${VERIFY_SO_MODE}" "$@" <<'PY'
import base64
import json
import os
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
verify_so_mode = sys.argv[11] == "1"
cargo_args = sys.argv[12:]

forwarded_env = {}
allow_exact = {
    "RUST_LOG",
    "RUST_BACKTRACE",
    "RUSTFLAGS",
    "CARGO_TERM_COLOR",
    "NEXTEST_PROFILE",
    "MAKEFLAGS",
    "OPENSSL_STATIC",
    "OPENSSL_SRC_PERL",
    "PERL",
    "PERL5LIB",
}
allow_prefixes = (
    "WEIYI_BENCH_",
    "CC_",
    "CXX_",
    "AR_",
    "CFLAGS_",
    "CXXFLAGS_",
    "CARGO_TARGET_",
    "ANDROID_NDK_",
)
for k, v in os.environ.items():
    if k.startswith("WEIYI_REMOTE_"):
        continue
    if k in allow_exact or any(k.startswith(p) for p in allow_prefixes):
        forwarded_env[k] = v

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
    "verify_so_mode": verify_so_mode,
    "cargo_args": cargo_args,
    "forwarded_env": forwarded_env,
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
$slot = $cfg.slot
$ndkVersion = $cfg.ndk_version

$cargoHome = Join-Path $remoteRoot 'cargo_home'
$cargoHomeBin = Join-Path $cargoHome 'bin'
$targetDir = Join-Path $remoteRoot ('target_' + $slot)
$tmpDir = Join-Path $remoteRoot 'tmp'
$androidSdk = Join-Path $remoteRoot 'android-sdk'
$androidNdk = Join-Path $androidSdk ('ndk\\' + $ndkVersion)
$ndkPrebuiltBin = Join-Path $androidNdk 'prebuilt\\windows-x86_64\\bin'
$ndkLlvmBin = Join-Path $androidNdk 'toolchains\\llvm\\prebuilt\\windows-x86_64\\bin'
$jdkHome = Join-Path $remoteRoot 'tools\\jdk17'
$strawberryPerlBin = Join-Path $remoteRoot 'tools\\strawberry-perl\\perl\\bin'
$jniLibsRoot = Join-Path $remoteRoot ('android_jnilibs_' + $slot)

foreach ($d in @($remoteRoot, $cargoHome, $targetDir, $tmpDir, $slotDir, $jniLibsRoot)) {{
    if (-not (Test-Path $d)) {{
        New-Item -ItemType Directory -Force -Path $d | Out-Null
    }}
}}

if (-not $cfg.verify_so_mode) {{
    if (-not (Test-Path $stagingWin)) {{
        New-Item -ItemType Directory -Force -Path $stagingWin | Out-Null
    }}
    try {{
        & tar.exe -xzf $tarUnix -C $stagingUnix
        $tarRc = $LASTEXITCODE
        if ($tarRc -ne 0) {{
            Write-Error ('tar 解压失败，退出码: ' + $tarRc)
            exit $tarRc
        }}

        & robocopy $stagingWin $slotDir /MIR /FFT /R:2 /W:1 /NP /NFL /NDL /NJH /NJS | Out-Null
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
}}

try {{
    # 全部缓存、构建产物与临时文件强制锁定在 WEIYI_REMOTE_BUILD_ROOT 下，严禁写系统盘
    $env:CARGO_HOME = $cargoHome
    $env:CARGO_TARGET_DIR = $targetDir
    $env:TEMP = $tmpDir
    $env:TMP = $tmpDir
    if (Test-Path $androidSdk) {{
        $env:ANDROID_HOME = $androidSdk
        $env:ANDROID_SDK_ROOT = $androidSdk
    }}
    if (Test-Path $androidNdk) {{
        $env:ANDROID_NDK_HOME = $androidNdk
        $env:ANDROID_NDK_ROOT = $androidNdk
    }}
    if (Test-Path $jdkHome) {{
        $env:JAVA_HOME = $jdkHome
    }}
    if (-not $env:RUST_BACKTRACE) {{
        $env:RUST_BACKTRACE = '1'
    }}

    # 透传白名单环境变量
    foreach ($prop in $cfg.forwarded_env.PSObject.Properties) {{
        Set-Item -Path ('Env:' + $prop.Name) -Value ([string]$prop.Value)
    }}

    # 动态探测 Cargo、NASM、Git（无硬编码私密用户名）
    $cargoBin = Join-Path $env:USERPROFILE '.cargo\\bin'
    $gitCmd = Get-Command git -ErrorAction SilentlyContinue
    $gitUsrBin = $null
    if ($gitCmd) {{
        $gitBase = Split-Path -Parent (Split-Path -Parent $gitCmd.Source)
        $candUsr = Join-Path $gitBase 'usr\\bin'
        if (Test-Path $candUsr) {{ $gitUsrBin = $candUsr }}
    }}

    $nasmCandidates = @(
        'D:\\tools\\nasm\\nasm.exe',
        'C:\\Program Files\\NASM\\nasm.exe',
        'C:\\Program Files (x86)\\NASM\\nasm.exe',
        (Join-Path $env:LOCALAPPDATA 'bin\\NASM\\nasm.exe')
    )
    $nasmExe = $nasmCandidates | Where-Object {{ $_ -and (Test-Path $_) }} | Select-Object -First 1
    if (-not $nasmExe) {{
        $nasmCmd = Get-Command nasm -ErrorAction SilentlyContinue
        if ($nasmCmd) {{ $nasmExe = $nasmCmd.Source }}
    }}

    $isNdk = ($cfg.cargo_args.Count -gt 0 -and ([string]$cfg.cargo_args[0] -eq 'ndk'))

    # 组装 PATH：Android NDK 模式将 NDK GNU make/LLVM 置于 Strawberry Perl 之前；MSVC 模式保持 Strawberry Perl 优先
    $pathParts = New-Object System.Collections.Generic.List[string]
    if (Test-Path $cargoHomeBin) {{ $pathParts.Add($cargoHomeBin) }}
    if (Test-Path $cargoBin) {{ $pathParts.Add($cargoBin) }}
    if ($nasmExe) {{ $pathParts.Add((Split-Path -Parent $nasmExe)) }}
    if ($isNdk) {{
        $spaceFreeGitBin = Join-Path $remoteRoot 'tools\\git_usr\\bin'
        if ($gitUsrBin -and ($gitUsrBin -match ' ') -and (-not (Test-Path $spaceFreeGitBin))) {{
            $junction = Split-Path -Parent $spaceFreeGitBin
            if (-not (Test-Path $junction)) {{
                New-Item -ItemType Junction -Path $junction -Target (Split-Path -Parent $gitUsrBin) | Out-Null
            }}
        }}
        if (Test-Path (Join-Path $spaceFreeGitBin 'perl.exe')) {{ $gitUsrBin = $spaceFreeGitBin }}
        if (Test-Path $ndkPrebuiltBin) {{ $pathParts.Add($ndkPrebuiltBin) }}
        if (Test-Path $ndkLlvmBin) {{ $pathParts.Add($ndkLlvmBin) }}
        if (Test-Path (Join-Path $jdkHome 'bin')) {{ $pathParts.Add((Join-Path $jdkHome 'bin')) }}
        if ($gitUsrBin) {{ $pathParts.Add($gitUsrBin) }}
        $pathParts.Add($env:PATH)
    }} else {{
        if (Test-Path $strawberryPerlBin) {{ $pathParts.Add($strawberryPerlBin) }}
        if (Test-Path $ndkPrebuiltBin) {{ $pathParts.Add($ndkPrebuiltBin) }}
        if (Test-Path $ndkLlvmBin) {{ $pathParts.Add($ndkLlvmBin) }}
        if (Test-Path (Join-Path $jdkHome 'bin')) {{ $pathParts.Add((Join-Path $jdkHome 'bin')) }}
        $pathParts.Add($env:PATH)
        if ($gitUsrBin) {{ $pathParts.Add($gitUsrBin) }}
    }}
    $env:PATH = ($pathParts -join ';')

    if ($isNdk) {{
        # OpenSSL's Makefile is executed by the MSYS shell.  A native
        # backslash path such as D:\\... is interpreted as an escape and
        # becomes an invalid compiler command; publish slash-normalized tool
        # paths to cargo-ndk and cc for deterministic cold builds.
        $clang = (Join-Path $ndkLlvmBin 'clang.exe') -replace '\\\\', '/'
        $llvmAr = (Join-Path $ndkLlvmBin 'llvm-ar.exe') -replace '\\\\', '/'
        $llvmRanlib = (Join-Path $ndkLlvmBin 'llvm-ranlib.exe') -replace '\\\\', '/'
        foreach ($target in @('aarch64-linux-android','armv7-linux-androideabi','x86_64-linux-android')) {{
            Set-Item -Path ('Env:CC_' + $target) -Value $clang
            Set-Item -Path ('Env:AR_' + $target) -Value $llvmAr
            Set-Item -Path ('Env:RANLIB_' + $target) -Value $llvmRanlib
        }}
        # Do not point openssl-sys at another slot's build output.  Each slot
        # resolves the locked openssl-src version from Cargo.lock and builds it
        # for the current target, which keeps cold builds reproducible.
        $usingGitPerl = $false
        if ($gitUsrBin) {{
            $msysPerlExe = Join-Path $gitUsrBin 'perl.exe'
            if (Test-Path $msysPerlExe) {{
                $usingGitPerl = $true
                if (-not $env:OPENSSL_SRC_PERL) {{ $env:OPENSSL_SRC_PERL = 'perl' }}
                if (-not $env:PERL) {{ $env:PERL = 'perl' }}
            }}
        }}
        $strawberryLibWin = Join-Path $remoteRoot 'tools\\strawberry-perl\\perl\\lib'
        if ($usingGitPerl -and (Test-Path $strawberryLibWin)) {{
            # Keep Git Perl's MSYS path semantics for Configure, but supply
            # the missing documentation and MakeMaker modules. Adding the
            # whole Strawberry lib would mix its Config.pm (5.42) with Git
            # Perl (5.38) and abort before Configure starts.
            $opensslModulesWin = Join-Path $remoteRoot 'tools\\openssl_perl_modules'
            New-Item -ItemType Directory -Force -Path $opensslModulesWin | Out-Null
            foreach ($module in @('Pod', 'Locale', 'ExtUtils')) {{
                $srcModule = Join-Path $strawberryLibWin $module
                $dstModule = Join-Path $opensslModulesWin $module
                if ((Test-Path $srcModule) -and (-not (Test-Path $dstModule))) {{
                    Copy-Item -Recurse -Force $srcModule $dstModule
                }}
            }}
            $opensslModulesPosix = (($opensslModulesWin -replace '\\\\', '/') -replace '^([A-Za-z]):', '/$1').ToLowerInvariant()
            $env:PERL5LIB = $opensslModulesPosix
        }}
    }} else {{
        $strawberryPerlExe = Join-Path $strawberryPerlBin 'perl.exe'
        if ((Test-Path $strawberryPerlExe) -and (-not $env:PERL)) {{
            $env:PERL = $strawberryPerlExe
        }}
    }}

    if ($cfg.verify_so_mode) {{
        $llvmNm = Join-Path $ndkLlvmBin 'llvm-nm.exe'
        if (-not (Test-Path $llvmNm)) {{
            Write-Error ('未找到 llvm-nm.exe: ' + $llvmNm)
            exit 1
        }}
        $required = @(
            'Java_im_weiyi_android_KeystoreBridge_nativeOpenCore',
            'Java_im_weiyi_android_MainActivity_nativeStep',
            'Java_im_weiyi_android_MainActivity_nativeClose',
            'Java_im_weiyi_android_QrHardware_nativeModules',
            'Java_im_weiyi_android_QrHardware_nativeRead',
            'weiyi_ffi_version',
            'weiyi_core_init',
            'weiyi_core_dispatch_json',
            'weiyi_core_poll_events_json',
            'weiyi_core_free_string',
            'weiyi_core_shutdown'
        )
        $soFiles = Get-ChildItem -Path $jniLibsRoot -Filter 'libweiyi_ffi.so' -Recurse -ErrorAction SilentlyContinue
        if (-not $soFiles) {{
            Write-Error ('在 ' + $jniLibsRoot + ' 下未找到任何 libweiyi_ffi.so')
            exit 1
        }}
        $failed = $false
        foreach ($abi in @('arm64-v8a', 'armeabi-v7a', 'x86_64')) {{
            if (-not (Test-Path (Join-Path $jniLibsRoot ($abi + '\\libweiyi_ffi.so')))) {{ $failed = $true }}
        }}
        foreach ($so in $soFiles) {{
            $abi = Split-Path -Leaf $so.DirectoryName
            $hash = (Get-FileHash -Algorithm SHA256 -Path $so.FullName).Hash.ToLowerInvariant()
            $syms = (& $llvmNm -D --defined-only $so.FullName) -join "`n"
            $missing = @()
            foreach ($sym in $required) {{
                if ($syms -notmatch ('\\b' + [regex]::Escape($sym) + '\\b')) {{
                    $missing += $sym
                }}
            }}
            Write-Output ('ABI=' + $abi + ' SIZE=' + $so.Length + ' SHA256=' + $hash + ' MISSING=' + ($missing -join ','))
            if ($missing.Count -gt 0) {{
                $failed = $true
            }}
        }}
        if ($failed) {{ exit 1 }}
        exit 0
    }}

    $cargoExe = Join-Path $cargoBin 'cargo.exe'
    if (-not (Test-Path $cargoExe)) {{
        $cargoExe = 'cargo'
    }}

    Set-Location $slotDir
    $cargoArgs = @($cfg.cargo_args)
    for ($i = 0; $i -lt $cargoArgs.Count; $i++) {{
        if ($cargoArgs[$i] -eq '@slot-jni') {{ $cargoArgs[$i] = $jniLibsRoot }}
    }}
    $ErrorActionPreference = 'Continue'
    if ($isNdk) {{
        # cargo-ndk emits Windows backslash paths into the OpenSSL Makefile;
        # MSYS interprets those backslashes as escapes.  Drive the three
        # Android targets directly so cc/openssl receive slash paths while
        # rustc still gets the target linker explicitly.
        $targets = New-Object System.Collections.Generic.List[string]
        $buildArgs = New-Object System.Collections.Generic.List[string]
        $platform = 26
        $profile = 'release'
        for ($i = 1; $i -lt $cargoArgs.Count; $i++) {{
            $arg = [string]$cargoArgs[$i]
            if ($arg -ceq '-t' -or $arg -ceq '--target') {{
                $i++
                $value = [string]$cargoArgs[$i]
                $targets.Add(@{{ 'arm64-v8a' = 'aarch64-linux-android'; 'armeabi-v7a' = 'armv7-linux-androideabi'; 'x86_64' = 'x86_64-linux-android' }}[$value])
                continue
            }}
            if ($arg -ceq '-P' -or $arg -ceq '--platform') {{ $i++; $platform = [int]$cargoArgs[$i]; continue }}
            if ($arg -ceq '-o' -or $arg -ceq '--output-dir') {{ $i++; continue }}
            $buildArgs.Add($arg)
            if ($arg -eq '--profile' -and ($i + 1) -lt $cargoArgs.Count) {{ $profile = [string]$cargoArgs[$i + 1] }}
            elseif ($arg -eq '--release') {{ $profile = 'release' }}
        }}
        if ($targets.Count -eq 0) {{ throw 'cargo-ndk target list is empty' }}
        $defaultConfigurePerl = $env:OPENSSL_SRC_PERL
        foreach ($target in $targets) {{
            if ($target -eq 'x86_64-linux-android') {{
                $env:OPENSSL_SRC_PERL = Join-Path $slotDir 'scripts/openssl-android-x86.cmd'
            }} else {{
                $env:OPENSSL_SRC_PERL = $defaultConfigurePerl
            }}
            $abi = @{{ 'aarch64-linux-android' = 'arm64-v8a'; 'armv7-linux-androideabi' = 'armeabi-v7a'; 'x86_64-linux-android' = 'x86_64' }}[$target]
            $targetEnv = $target.ToUpperInvariant().Replace('-', '_')
            $clangSlash = (Join-Path $ndkLlvmBin 'clang.exe') -replace '\\\\', '/'
            $arSlash = (Join-Path $ndkLlvmBin 'llvm-ar.exe') -replace '\\\\', '/'
            $ranlibSlash = (Join-Path $ndkLlvmBin 'llvm-ranlib.exe') -replace '\\\\', '/'
            Set-Item -Path ('Env:CC_' + $target) -Value $clangSlash
            Set-Item -Path ('Env:AR_' + $target) -Value $arSlash
            Set-Item -Path ('Env:RANLIB_' + $target) -Value $ranlibSlash
            Set-Item -Path ('Env:CFLAGS_' + $target) -Value ('--target=' + $target + $platform)
            Set-Item -Path ('Env:CARGO_TARGET_' + $targetEnv + '_LINKER') -Value $clangSlash
            Set-Item -Path ('Env:CARGO_TARGET_' + $targetEnv + '_RUSTFLAGS') -Value ('-C link-arg=--target=' + $target + $platform + ' -C link-arg=-Wl,-z,max-page-size=16384 -C link-arg=-Wl,-z,common-page-size=16384')
            Write-Output ('Building Android target ' + $target + ' with cold OpenSSL')
            & $cargoExe @buildArgs '--target' $target
            if ($LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }}
            $built = Join-Path $targetDir ($target + '\\' + $profile + '\\libweiyi_ffi.so')
            if (-not (Test-Path $built)) {{ throw ('Missing Android FFI output: ' + $built) }}
            $abiDir = Join-Path $jniLibsRoot $abi
            New-Item -ItemType Directory -Force -Path $abiDir | Out-Null
            Copy-Item -Force $built (Join-Path $abiDir 'libweiyi_ffi.so')
        }}
        $exitCode = 0
    }} else {{
        & $cargoExe @cargoArgs
        $exitCode = $LASTEXITCODE
    }}
    if ($null -eq $exitCode) {{ $exitCode = 0 }}
    exit $exitCode
}} finally {{
    if (Test-Path $selfPs1) {{
        Remove-Item -Force -ErrorAction SilentlyContinue $selfPs1
    }}
}}
"""

with open(out_path, "wb") as f:
    f.write(b"\xef\xbb\xbf" + ps_script.encode("utf-8"))
PY

if [[ "${VERIFY_SO_MODE}" == "1" ]]; then
  scp -q -o BatchMode=yes -o ConnectTimeout=15 \
    "${LOCAL_PS1}" "${REMOTE_HOST}:${REMOTE_ROOT_UNIX}/tmp/"
else
  scp -q -o BatchMode=yes -o ConnectTimeout=15 \
    "${LOCAL_TAR}" "${LOCAL_PS1}" "${REMOTE_HOST}:${REMOTE_ROOT_UNIX}/tmp/"
fi

exec ssh -n -o BatchMode=yes -o ConnectTimeout=15 "${REMOTE_HOST}" \
  "powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -OutputFormat Text -File ${REMOTE_PS1_WIN}"
