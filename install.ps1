$ErrorActionPreference = "Stop"

$Repo = "youhanasheriff/kardyn"
$DefaultVersion = "v0.6.1"
$Version = if ($env:KARDYN_VERSION) { $env:KARDYN_VERSION } else { $DefaultVersion }
$InstallDir = if ($env:KARDYN_INSTALL_DIR) { $env:KARDYN_INSTALL_DIR } else { Join-Path $HOME ".kardyn\bin" }

if ($Version -eq "latest") {
    $Release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases?per_page=1"
    $Version = $Release[0].tag_name
    if (-not $Version) {
        throw "Could not resolve latest release tag from GitHub."
    }
}

$Arch = switch ([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()) {
    "X64" { "x86_64" }
    "Arm64" { "aarch64" }
    default { throw "Unsupported Windows architecture. Build from source with: cargo install --git https://github.com/$Repo kardyn-cli" }
}

$Triple = "$Arch-pc-windows-msvc"
$ArchiveBase = "kardyn-$Version-$Triple"
$ArchiveName = "$ArchiveBase.zip"
$BaseUrl = "https://github.com/$Repo/releases/download/$Version"
$ArchiveUrl = "$BaseUrl/$ArchiveName"
$ShaUrl = "$ArchiveUrl.sha256"

Write-Host "Installing Kardyn $Version ($Triple)..."

$TmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("kardyn-install-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null

try {
    $ArchivePath = Join-Path $TmpDir $ArchiveName
    $ShaPath = Join-Path $TmpDir "$ArchiveName.sha256"

    try {
        Invoke-WebRequest -Uri $ArchiveUrl -OutFile $ArchivePath -UseBasicParsing
    } catch {
        throw "No prebuilt Windows binary found for $Triple in release $Version ($ArchiveUrl).`nInstall from source instead:`n  cargo install --git https://github.com/$Repo kardyn-cli"
    }

    try {
        Invoke-WebRequest -Uri $ShaUrl -OutFile $ShaPath -UseBasicParsing
        $ExpectedSha = ((Get-Content $ShaPath -First 1) -split '\s+')[0].ToLowerInvariant()
        $ActualSha = (Get-FileHash -Path $ArchivePath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($ExpectedSha -ne $ActualSha) {
            throw "SHA-256 checksum mismatch for $ArchiveName."
        }
        Write-Host "Verified SHA-256 checksum."
    } catch {
        if ($_.Exception.Message -like "*checksum mismatch*") {
            throw
        }
    }

    Expand-Archive -Path $ArchivePath -DestinationPath $TmpDir -Force
    $BinSrc = Join-Path $TmpDir "$ArchiveBase\kardyn.exe"
    if (-not (Test-Path $BinSrc)) {
        throw "Archive did not contain expected binary $ArchiveBase\kardyn.exe."
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    $BinDst = Join-Path $InstallDir "kardyn.exe"
    Copy-Item -Path $BinSrc -Destination $BinDst -Force

    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    if (-not $UserPath) { $UserPath = "" }
    if (($UserPath -split ';') -notcontains $InstallDir) {
        $NewPath = if ($UserPath.Trim().Length -gt 0) { "$UserPath;$InstallDir" } else { $InstallDir }
        [Environment]::SetEnvironmentVariable("Path", $NewPath, "User")
        $env:Path = "$env:Path;$InstallDir"
        Write-Host "Added $InstallDir to your user PATH."
    }

    Write-Host "Installed Kardyn to $BinDst"
    & $BinDst --version
} finally {
    Remove-Item -Recurse -Force -Path $TmpDir -ErrorAction SilentlyContinue
}
