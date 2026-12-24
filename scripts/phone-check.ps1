# Check the built map app on an Android phone plugged in over USB
# (docs/phone-check.md). Run it with: just phone-check
param([string]$Browser = 'app.vanadium.browser')
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
. (Join-Path $PSScriptRoot 'windows-tools.ps1')
$root = Split-Path -Parent $PSScriptRoot

$node = Get-PinnedNode
$adb = Get-PinnedAdb
# adb reports its own start on stderr, which must not count as an error.
$ErrorActionPreference = 'Continue'
& $adb start-server 2>&1 | Out-Null
Push-Location $root
try { & $node 'scripts/phone-check.mjs' $adb $Browser } finally { Pop-Location }
exit $LASTEXITCODE
