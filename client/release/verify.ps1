#Requires -Version 7.2
# Verify with the same Tauri Updater plugin, key and version policy as Desktop.
[CmdletBinding()]
param([string]$Directory)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$client = Split-Path -Parent $PSScriptRoot
$version = (Get-Content -LiteralPath (Join-Path $client 'package.json') -Raw -Encoding utf8 | ConvertFrom-Json).version
if (!$Directory) { $Directory = Join-Path $client "target/publish/v$version" }
$Directory = (Resolve-Path -LiteralPath $Directory).Path
$exe = "LingKong-v$version-windows-x64-setup.exe"
$expected = @($exe, "$exe.sig", 'latest.json')
$lines = Get-Content -LiteralPath (Join-Path $Directory 'SHA256SUMS.txt') -Encoding ascii
if ($lines.Count -ne $expected.Count) { throw 'Unexpected checksums.' }
foreach ($name in $expected) {
    $sum = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $Directory $name)).Hash.ToLowerInvariant()
    if ("$sum  $name" -cnotin $lines) { throw "Checksum mismatch for $name" }
}
$before = $env:LINGKONG_VERIFY_DIR
Push-Location -LiteralPath $client
try {
    $env:LINGKONG_VERIFY_DIR = $Directory
    $report = & cargo test --locked -p lingkong --bin lingkong updates::tests::verify_real_package -- --ignored --exact
    $result = $LASTEXITCODE
    $report | Write-Output
    if ($result -ne 0 -or !($report -match 'test result: ok\. 1 passed;')) { throw 'Tauri updater verification failed.' }
} finally {
    $env:LINGKONG_VERIFY_DIR = $before
    Pop-Location
}
