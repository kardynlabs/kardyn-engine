# Mock downloads and stop at extraction to avoid changing the user PATH.
$ErrorActionPreference = "Stop"
$env:KARDYN_VERSION = "v0.0.0"
function Invoke-WebRequest($Uri, $OutFile, [switch]$UseBasicParsing) {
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
foreach ($scenario in "missing", "incorrect", "valid") {
    $expected = switch ($scenario) {
        "missing" { "missing checksum" }
        "incorrect" { "SHA-256 checksum mismatch*" }
        "valid" { "reached extraction" }
    }
    try {
        & "$PSScriptRoot/../install.ps1"
        throw "installer unexpectedly completed"
    } catch {
        if ($_.Exception.Message -notlike $expected) { throw }
    }
}
