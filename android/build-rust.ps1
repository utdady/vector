$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path

if (-not $env:ANDROID_HOME) {
    $env:ANDROID_HOME = Join-Path $env:LOCALAPPDATA "Android\Sdk"
}
if (-not $env:ANDROID_NDK_HOME) {
    $ndkRoot = Join-Path $env:ANDROID_HOME "ndk"
    if (-not (Test-Path $ndkRoot)) { throw "Android NDK is not installed under $ndkRoot" }
    $ndk = Get-ChildItem $ndkRoot -Directory | Sort-Object Name -Descending | Select-Object -First 1
    if (-not $ndk) { throw "Android NDK is not installed under $ndkRoot" }
    $env:ANDROID_NDK_HOME = $ndk.FullName
}

$jni = Join-Path $root "app\src\main\jniLibs"
Push-Location $root
try {
    cargo ndk -t arm64-v8a -t x86_64 -o $jni build --release --locked
    if ($LASTEXITCODE -ne 0) { throw "cargo ndk failed with exit code $LASTEXITCODE" }
} finally {
    Pop-Location
}
