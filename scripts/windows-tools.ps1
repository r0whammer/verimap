# Pinned tools for the Windows phone scripts. Dot-source this file. Each tool
# is downloaded once into .cache\ and used only if its hash matches.

# Keep in step with Node in the Nix shell (flake.lock). The hash is the
# win-x64.zip line of https://nodejs.org/dist/v<version>/SHASUMS256.txt.
$nodeVersion = '24.18.1'
$nodeSha256 = 'ec56b84a7551893ab2324ebdfdc4ab974a63b4781162600b68a1293cc3e53765'
# Google publishes SHA-1 only (repository2-3.xml: 7fea85bc...6e5a). This is the
# SHA-256 of the file that matched it.
$adbVersion = '37.0.3'
$adbSha256 = '89d108360a3bf2924d3bea837239edaccc22fd6ff5befd3787c4348a9fe4f09d'

function Stop-WithMessage([string]$Message) {
    Write-Host "phone: $Message" -ForegroundColor Red
    exit 1
}

# Unpacks $Url and moves $Item from the archive to $Target.
function Install-PinnedArchive([string]$Name, [string]$Url, [string]$Sha256, [string]$Item, [string]$Target) {
    if (Test-Path $Target) { return }
    $parent = Split-Path -Parent $Target
    New-Item -ItemType Directory -Force $parent | Out-Null
    $temp = Join-Path $parent ('download-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory $temp | Out-Null
    try {
        Write-Host "Downloading $Name (once)..."
        $zip = Join-Path $temp 'archive.zip'
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        Invoke-WebRequest -UseBasicParsing $Url -OutFile $zip
        if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne $Sha256) {
            Stop-WithMessage "The $Name download does not match its pinned hash. Nothing was installed."
        }
        Expand-Archive $zip (Join-Path $temp 'out')
        Move-Item (Join-Path $temp "out\$Item") $Target
    } finally {
        Remove-Item -Recurse -Force $temp -ErrorAction SilentlyContinue
    }
}

function Get-PinnedNode {
    $exe = Join-Path $root ".cache\windows-node\v$nodeVersion\node.exe"
    $name = "node-v$nodeVersion-win-x64"
    Install-PinnedArchive "Node $nodeVersion for Windows" `
        "https://nodejs.org/dist/v$nodeVersion/$name.zip" $nodeSha256 "$name\node.exe" $exe
    $exe
}

function Get-PinnedAdb {
    $dir = Join-Path $root ".cache\platform-tools\$adbVersion\platform-tools"
    Install-PinnedArchive "Android platform tools $adbVersion" `
        "https://dl.google.com/android/repository/platform-tools_r$adbVersion-win.zip" $adbSha256 'platform-tools' $dir
    Join-Path $dir 'adb.exe'
}

function Get-Edge {
    $edge = Join-Path ${env:ProgramFiles(x86)} 'Microsoft\Edge\Application\msedge.exe'
    if (-not (Test-Path $edge)) { Stop-WithMessage 'Microsoft Edge not found.' }
    $edge
}

function Get-WifiAddress {
    # The address on the interface that carries normal traffic.
    $route = Get-NetRoute -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue |
        Sort-Object { $_.RouteMetric + $_.InterfaceMetric } | Select-Object -First 1
    if (-not $route) { return $null }
    Get-NetIPAddress -InterfaceIndex $route.InterfaceIndex -AddressFamily IPv4 |
        Select-Object -First 1 -ExpandProperty IPAddress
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

function Assert-PrivateAddress([string]$Ip) {
    if ($Ip -notmatch '^(10\.|172\.(1[6-9]|2\d|3[01])\.|192\.168\.|127\.0\.0\.1$)[\d.]*$') {
        Stop-WithMessage "No private Wi-Fi address found (got '$Ip'). Pass one: just phone-test 192.168.x.y"
    }
}

# Windows blocks Node until its first prompt is answered, and keeps the block
# if the prompt was missed. An answer also covers only the kind of network in
# use then, and Windows does not ask again on the other kind. In both cases the
# phone page never loads.
function Assert-NodeAllowed([string]$Node, [string]$Ip) {
    if ($Ip -eq '127.0.0.1') { return }
    # Windows stores the path in lower case, and -Program compares exact case.
    $rules = @(Get-NetFirewallApplicationFilter | Where-Object { $_.Program -eq $Node } |
        Get-NetFirewallRule | Where-Object { $_.Enabled -eq 'True' -and $_.Direction -eq 'Inbound' })
    if (-not $rules) { return } # Windows will ask.
    $network = Get-NetIPAddress -IPAddress $Ip -ErrorAction SilentlyContinue |
        ForEach-Object { Get-NetConnectionProfile -InterfaceIndex $_.InterfaceIndex -ErrorAction SilentlyContinue } |
        Select-Object -First 1 -ExpandProperty NetworkCategory
    $category = if ("$network" -like 'Domain*') { 'Domain' } else { "$network" }
    $here = @($rules | Where-Object { "$($_.Profile)" -eq 'Any' -or -not $category -or "$($_.Profile)" -match $category })
    $blocked = -not $here -or ($here | Where-Object { $_.Action -eq 'Block' })
    if ($blocked) {
        Write-Host "Windows Firewall blocks this Node on $category networks, so a phone cannot connect. To allow it, run this" -ForegroundColor Yellow
        Write-Host 'once in PowerShell as administrator, then start again:' -ForegroundColor Yellow
        Write-Host "  Get-NetFirewallApplicationFilter | Where-Object Program -eq '$Node' | Get-NetFirewallRule | Set-NetFirewallRule -Action Allow -Profile Private,Public"
        exit 1
    }
}
