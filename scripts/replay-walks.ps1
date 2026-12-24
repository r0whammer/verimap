# Replay saved phone tests on Windows with the pinned Node and Edge
# (docs/replay-walks.md). Run it with: just replay-walks [options]
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
. (Join-Path $PSScriptRoot 'windows-tools.ps1')
$root = Split-Path -Parent $PSScriptRoot

$node = Get-PinnedNode
$edge = Get-Edge
Push-Location $root
try { & $node 'scripts/replay-walks.mjs' $edge @args } finally { Pop-Location }
exit $LASTEXITCODE
