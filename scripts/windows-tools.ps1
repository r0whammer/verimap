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
