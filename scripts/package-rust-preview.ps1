param([Parameter(Mandatory=$true)][string]$Root, [string]$Slot, [string]$Run)
$ErrorActionPreference='Stop'
if($Slot -notmatch '^[a-zA-Z0-9_-]+$' -or $Run -notmatch '^oc[0-9_]+$'){throw 'Invalid slot/run'}
$tmp=Join-Path $Root 'tmp'
$stage=Join-Path $tmp $Run
New-Item -ItemType Directory $stage -ErrorAction Stop | Out-Null
try {
    $env:JAVA_HOME=Join-Path $Root 'tools/jdk17'
    $env:ANDROID_HOME=Join-Path $Root 'android-sdk'
    $env:TEMP=$tmp; $env:TMP=$tmp
    $env:PATH="$env:JAVA_HOME/bin;$env:PATH"
    & tar.exe -xzf "$tmp/$Run.tgz" -C $stage
    if($LASTEXITCODE -ne 0){throw 'Source extraction failed'}
    $strip=Join-Path $env:ANDROID_HOME 'ndk/26.3.11579264/toolchains/llvm/prebuilt/windows-x86_64/bin/llvm-strip.exe'
    foreach($abi in 'arm64-v8a','universal'){
        & python.exe "$stage/build_preview.py" --jni "$Root/android_jnilibs_$Slot" --strip $strip --debug-keystore "$Root/android_user_home/debug.keystore" --out "$tmp/$Run-$abi.apk" --abi $abi
        if($LASTEXITCODE -ne 0){throw "APK build failed: $abi"}
        (Get-FileHash "$tmp/$Run-$abi.apk" -Algorithm SHA256).Hash
    }
} finally {
    Remove-Item -LiteralPath $stage -Recurse -Force
}
