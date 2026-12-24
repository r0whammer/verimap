# Builds the Android app on Windows, and installs and starts it on one phone.
#   .\install.ps1 -Serial <serial from "adb devices">
#   .\install.ps1 -BuildOnly
#   .\install.ps1 -Serial <serial> -Scans C:\scans\room-300k.ply
# Needs ANDROID_HOME (with NDK 28.2.13676358) and JAVA_HOME (17 or newer).
param(
    [string]$Serial,
    [string[]]$Scans = @(),
    [switch]$BuildOnly
)
$ErrorActionPreference = 'Stop'
$package = 'io.github.r0whammer.verimap'
$target = 'aarch64-linux-android'

function Invoke-Checked([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program failed with exit code $LASTEXITCODE" }
}

foreach ($name in 'ANDROID_HOME', 'JAVA_HOME') {
    if (-not (Test-Path "env:$name")) { throw "Set $name first." }
}
$tools = Join-Path $env:ANDROID_HOME 'ndk\28.2.13676358\toolchains\llvm\prebuilt\windows-x86_64\bin'
if (-not (Test-Path $tools)) { throw "NDK 28.2.13676358 is missing: $tools" }
if (-not $BuildOnly -and -not $Serial) { throw 'Choose a phone with -Serial, or use -BuildOnly.' }

# Same lowest Android version as minSdk in app/build.gradle.kts.
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = "$tools\${target}30-clang.cmd"
$env:CC_aarch64_linux_android = "$tools\${target}30-clang.cmd"
$env:CXX_aarch64_linux_android = "$tools\${target}30-clang++.cmd"
$env:AR_aarch64_linux_android = "$tools\llvm-ar.exe"

Push-Location $PSScriptRoot
try {
    Invoke-Checked 'cargo' @('build', '--locked', '--release', '--target', $target, '-p', 'verimap-android')
    $libraries = 'app\src\main\jniLibs\arm64-v8a'
    New-Item -ItemType Directory -Force $libraries | Out-Null
    $output = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { '..\target' }
    Copy-Item "$output\$target\release\libverimap_android.so" $libraries -Force
    Invoke-Checked '.\gradlew.bat' @('--quiet', 'assembleDebug')
    $apk = Resolve-Path 'app\build\outputs\apk\debug\app-debug.apk'
    Write-Host "Built $apk"
    if ($BuildOnly) { return }

    $adb = Join-Path $env:ANDROID_HOME 'platform-tools\adb.exe'
    Invoke-Checked $adb @('-s', $Serial, 'install', '-r', "$apk")
    # The first start creates the scan folder. The app looks into it again each
    # time Open is chosen.
    Invoke-Checked $adb @('-s', $Serial, 'shell', 'am', 'start', '-W', '-n', "$package/.MainActivity")
    $folder = "/sdcard/Android/data/$package/files/scans"
    foreach ($scan in $Scans) {
        $view = [IO.Path]::ChangeExtension($scan, '.view.json')
        if (Test-Path $view) { Invoke-Checked $adb @('-s', $Serial, 'push', $view, "$folder/") }
        Invoke-Checked $adb @('-s', $Serial, 'push', $scan, "$folder/")
    }
}
finally { Pop-Location }
