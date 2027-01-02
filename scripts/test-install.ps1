# Mock downloads and stop at extraction to avoid changing the user PATH.
$ErrorActionPreference = "Stop"
$env:KARDYN_VERSION = "v0.0.0"
function Invoke-RestMethod($Uri) {
    if ($scenario -ne "latest" -or $Uri -ne "https://api.github.com/repos/kardynlabs/kardyn-engine/releases/latest") {
        throw "Unexpected release endpoint"
    }
    return @{ tag_name = "v0.0.0" }
}
function Invoke-WebRequest($Uri, $OutFile, [switch]$UseBasicParsing) {
    if ($Uri -notlike "*/releases/download/$expectedTag/kardyn-$expectedTag-*-pc-windows-msvc.zip*") {
        throw "Unexpected release tag"
    }
    if ($Uri -notlike "*.sha256") {
        Set-Content $OutFile "fixture"
    } elseif ($scenario -eq "missing") {
        throw "missing checksum"
    } elseif ($scenario -eq "incorrect") {
        Set-Content $OutFile "wrong"
    } else {
        Set-Content $OutFile (Get-FileHash ($OutFile -replace '\.sha256$', '') -Algorithm SHA256).Hash
    }
}
function Expand-Archive {
    throw "reached extraction"
}
foreach ($scenario in "missing", "incorrect", "valid", "default", "v1.0.0-beta", "v1.0.0-rc", "v1.0.0-rc.2", "v1.0.0", "latest") {
    $expectedTag = if ($scenario.StartsWith("v1.")) { $scenario } else { "v0.0.0" }
    $env:KARDYN_VERSION = if ($scenario -eq "latest") { "latest" } else { $expectedTag }
    if ($scenario -eq "default") {
        $expectedTag = "v0.29.0"
        Remove-Item Env:KARDYN_VERSION
    }
    $expected = switch ($scenario) {
        "missing" { "missing checksum" }
        "incorrect" { "SHA-256 checksum mismatch*" }
        "valid" { "reached extraction" }
        "default" { "reached extraction" }
        "v1.0.0-beta" { "reached extraction" }
        "v1.0.0-rc" { "reached extraction" }
        "v1.0.0-rc.2" { "reached extraction" }
        "v1.0.0" { "reached extraction" }
        "latest" { "reached extraction" }
        default { throw "Unknown installer test scenario: $scenario" }
    }
    try {
        & "$PSScriptRoot/../install.ps1"
        throw "installer unexpectedly completed"
    } catch {
        if ($_.Exception.Message -notlike $expected) { throw }
    }
}
