# Start the live phone server from Windows and open the guided phone test
# (docs/phone-test.md). WSL's default NAT network is not reachable from a
# phone, so this runs the server with a pinned Windows build of Node.
#
#   just phone-test                    or, without just:
#   powershell -ExecutionPolicy Bypass -File scripts\phone-test.ps1
#
# It binds one private address, never a wildcard. Node goes to .cache\ after
# its hash is checked, and certificates to ~\.config\verimap\<address>\. It
# does not change the firewall: Windows asks the first time.
param(
    [string]$Ip = $env:VERIMAP_LAN_IP,
    [ValidateRange(1, 65535)][int]$Port = 4173,
    [switch]$NoBrowser
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

. (Join-Path $PSScriptRoot 'windows-tools.ps1')
$root = Split-Path -Parent $PSScriptRoot

if (-not $Ip) { $Ip = Get-WifiAddress }
Assert-PrivateAddress $Ip
$wasm = Join-Path $root 'web\src\wasm\verimap_core_bg.wasm'
if (-not ((Test-Path $wasm) -and (Test-Path (Join-Path $root 'web\public\cesium\Cesium.js')))) {
    Stop-WithMessage 'The app is not built yet. Run "just build" in the WSL Nix shell first.'
}
$newest = Get-ChildItem (Join-Path $root 'crates') -Recurse -Filter *.rs |
    Sort-Object LastWriteTime | Select-Object -Last 1
if ($newest.LastWriteTime -gt (Get-Item $wasm).LastWriteTime) {
    Write-Host 'Note: Rust sources are newer than the built core. Run "just wasm" in the WSL Nix shell if they changed.' -ForegroundColor Yellow
}

$node = Get-PinnedNode
Assert-NodeAllowed $node $Ip
$certs = Get-CertificateDirectory $Ip
$cert = New-Object Security.Cryptography.X509Certificates.X509Certificate2 (Join-Path $certs 'lan.pem')
$sha = [Security.Cryptography.SHA256]::Create()
$print = [BitConverter]::ToString($sha.ComputeHash($cert.RawData)).Replace('-', ':')
$url = "https://${Ip}:$Port/live.html?test=1"
Write-Host ''
Write-Host "Guided phone test: $url"
Write-Host '  Both browsers warn once about the self-signed certificate. Its SHA-256 fingerprint:'
Write-Host "  $print"
Write-Host '  If Windows asks about Node.js, allow it on the kind of network you are using now.'
Write-Host '  Press Ctrl+C to stop.'
Write-Host ''

$server = Start-Process $node -NoNewWindow -PassThru -WorkingDirectory $root -ArgumentList @(
    'scripts/live-server.mjs', $Ip, $Port, "`"$certs`"")
$null = $server.Handle # Keeps ExitCode readable after the process ends.
try {
    for ($i = 0; $i -lt 50 -and -not $server.HasExited; $i++) {
        $client = New-Object Net.Sockets.TcpClient
        try { $client.Connect($Ip, $Port); break } catch { Start-Sleep -Milliseconds 200 } finally { $client.Dispose() }
    }
    if (-not $server.HasExited -and -not $NoBrowser) { Start-Process $url }
    $server.WaitForExit()
    if ($server.ExitCode) { Stop-WithMessage "The server stopped (exit $($server.ExitCode)). Is port $Port already in use?" }
} finally {
    if (-not $server.HasExited) { $server.Kill() }
}
