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

# Keep in step with Node in the Nix shell (flake.lock). The hash is the
# win-x64.zip line of https://nodejs.org/dist/v<version>/SHASUMS256.txt.
$nodeVersion = '24.18.1'
$nodeSha256 = 'ec56b84a7551893ab2324ebdfdc4ab974a63b4781162600b68a1293cc3e53765'
$root = Split-Path -Parent $PSScriptRoot

function Stop-WithMessage([string]$Message) {
    Write-Host "phone-test: $Message" -ForegroundColor Red
    exit 1
}

function Get-WifiAddress {
    # The address on the interface that carries normal traffic.
    $route = Get-NetRoute -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue |
        Sort-Object { $_.RouteMetric + $_.InterfaceMetric } | Select-Object -First 1
    if (-not $route) { return $null }
    Get-NetIPAddress -InterfaceIndex $route.InterfaceIndex -AddressFamily IPv4 |
        Select-Object -First 1 -ExpandProperty IPAddress
}

function Get-PinnedNode {
    $dir = Join-Path $root ".cache\windows-node\v$nodeVersion"
    $exe = Join-Path $dir 'node.exe'
    if (Test-Path $exe) { return $exe }
    $name = "node-v$nodeVersion-win-x64"
    $temp = Join-Path $root (".cache\windows-node\download-" + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Force $temp | Out-Null
    try {
        Write-Host "Downloading Node $nodeVersion for Windows (once)..."
        $zip = Join-Path $temp 'node.zip'
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        Invoke-WebRequest -UseBasicParsing "https://nodejs.org/dist/v$nodeVersion/$name.zip" -OutFile $zip
        if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne $nodeSha256) {
            Stop-WithMessage 'The Node download does not match its pinned hash. Nothing was installed.'
        }
        Expand-Archive $zip (Join-Path $temp 'out')
        New-Item -ItemType Directory -Force $dir | Out-Null
        Move-Item (Join-Path $temp "out\$name\node.exe") $exe
        return $exe
    } finally {
        Remove-Item -Recurse -Force $temp -ErrorAction SilentlyContinue
    }
}

function Get-OpenSsl {
    $git = Get-Command git.exe -ErrorAction SilentlyContinue
    $found = @()
    if ($git) {
        $base = Split-Path -Parent (Split-Path -Parent $git.Source)
        $found += Join-Path $base 'mingw64\bin\openssl.exe'
        $found += Join-Path (Split-Path -Parent $base) 'mingw64\bin\openssl.exe'
    }
    $found += Join-Path $env:ProgramFiles 'Git\mingw64\bin\openssl.exe'
    $found | Where-Object { Test-Path $_ } | Select-Object -First 1
}

# One directory per address, so moving between networks keeps earlier
# certificates (and the phone's acceptance of them) valid.
function Get-CertificateDirectory([string]$Address) {
    $dir = Join-Path $env:USERPROFILE ".config\verimap\$Address"
    $cert = Join-Path $dir 'lan.pem'
    $key = Join-Path $dir 'lan-key.pem'
    if ((Test-Path $cert) -and (Test-Path $key)) {
        $loaded = New-Object Security.Cryptography.X509Certificates.X509Certificate2 $cert
        if ($loaded.NotAfter -gt (Get-Date).AddDays(1)) { return $dir }
    }
    $openssl = Get-OpenSsl
    if (-not $openssl) { Stop-WithMessage 'OpenSSL not found. Install Git for Windows, which includes it.' }
    New-Item -ItemType Directory -Force $dir | Out-Null
    # OpenSSL reports progress on stderr, which must not count as an error.
    $ErrorActionPreference = 'Continue'
    & $openssl req -x509 -newkey rsa:2048 -nodes -days 30 -subj "/CN=VeriMap LAN $Address" `
        -addext "subjectAltName=IP:$Address" -addext 'basicConstraints=critical,CA:FALSE' `
        -addext 'extendedKeyUsage=serverAuth' -keyout $key -out $cert 2>&1 | Out-Null
    if ($LASTEXITCODE -ne 0) { Stop-WithMessage 'OpenSSL could not create the certificate.' }
    Write-Host "Created a self-signed certificate for $Address (30 days)."
    $dir
}

if (-not $Ip) { $Ip = Get-WifiAddress }
if ($Ip -notmatch '^(10\.|172\.(1[6-9]|2\d|3[01])\.|192\.168\.|127\.0\.0\.1$)[\d.]*$') {
    Stop-WithMessage "No private Wi-Fi address found (got '$Ip'). Pass one: just phone-test 192.168.x.y"
}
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
# Windows blocks Node until its first prompt is answered, and keeps the block
# if the prompt was missed. Then the phone page never loads.
$blocked = Get-NetFirewallApplicationFilter -Program $node -ErrorAction SilentlyContinue |
    Get-NetFirewallRule | Where-Object { $_.Enabled -eq 'True' -and $_.Action -eq 'Block' }
if ($blocked -and $Ip -ne '127.0.0.1') {
    Write-Host 'Windows Firewall blocks this Node, so a phone cannot connect. To allow it, run this' -ForegroundColor Yellow
    Write-Host 'once in PowerShell as administrator, then start again:' -ForegroundColor Yellow
    Write-Host "  Get-NetFirewallApplicationFilter -Program '$node' | Get-NetFirewallRule | Set-NetFirewallRule -Action Allow"
    exit 1
}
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
