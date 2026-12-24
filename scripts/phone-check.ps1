# Check the built map app, or with -Camera the camera page, on an Android
# phone plugged in over USB (docs/phone-check.md). Run it with:
#   just phone-check           just phone-camera-check
param(
    [string]$Browser = 'app.vanadium.browser',
    [switch]$Camera
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
. (Join-Path $PSScriptRoot 'windows-tools.ps1')
$root = Split-Path -Parent $PSScriptRoot

$node = Get-PinnedNode
$adb = Get-PinnedAdb
$arguments = @('scripts/phone-check.mjs', $adb, $Browser)
if ($Camera) {
    $edge = Join-Path ${env:ProgramFiles(x86)} 'Microsoft\Edge\Application\msedge.exe'
    if (-not (Test-Path $edge)) { Stop-WithMessage 'Microsoft Edge not found.' }
    $certs = Get-CertificateDirectory '127.0.0.1'
    $arguments = @('scripts/phone-camera-check.mjs', $adb, $certs, $edge, $Browser)
}
# adb reports its own start on stderr, which must not count as an error.
$ErrorActionPreference = 'Continue'
& $adb start-server 2>&1 | Out-Null
Push-Location $root
try { & $node @arguments } finally { Pop-Location }
exit $LASTEXITCODE
