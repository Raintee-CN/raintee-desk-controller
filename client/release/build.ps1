#Requires -Version 7.2
# Windows x64. Signing is separate from compilation: no key in build scripts,
# frontend assets, the source tree, installer resources or the upload directory.
[CmdletBinding()]
param()
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$client = Split-Path -Parent $PSScriptRoot
$target = 'x86_64-pc-windows-gnu'
$root = Join-Path $client "target/$target/release"
$config = Get-Content -LiteralPath (Join-Path $client 'src-tauri/tauri.conf.json') -Raw -Encoding utf8 | ConvertFrom-Json
$version = $config.version
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Expected a stable semantic version.' }
$name = "LingKong-v$version-windows-x64-setup.exe"
$dest = Join-Path $client "target/publish/v$version"
$notes = (Get-Content -LiteralPath (Join-Path $PSScriptRoot 'notes.md') -Raw -Encoding utf8).Trim()
if (!$notes.Contains($name)) { throw 'Set the matching release notes first.' }
$pkg = Get-Content -LiteralPath (Join-Path $client 'package.json') -Raw | ConvertFrom-Json
if ($pkg.version -ne $version) { throw 'Desktop and GUI versions differ.' }
$vault = Join-Path $env:USERPROFILE '.tauri/LingKong'
$pub = [IO.File]::ReadAllText((Join-Path $vault 'updater.key.pub')).Trim()
if ($config.plugins.updater.pubkey -cne $pub) { throw 'The local public key differs from the pinned key.' }
$keyFile = Join-Path $vault 'updater.dpapi'
if (!(Test-Path -LiteralPath $keyFile -PathType Leaf)) { throw 'A local DPAPI signing key is required.' }
if ($env:TAURI_SIGNING_PRIVATE_KEY -or $env:TAURI_SIGNING_PRIVATE_KEY_PATH -or $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD) {
    throw 'Run from a clean shell without signing variables.'
}

$previousFlags = $env:CARGO_ENCODED_RUSTFLAGS
Push-Location -LiteralPath $client
try {
    $meta = & cargo metadata --no-deps --format-version 1 --locked | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or $meta.packages.Count -ne 6 -or @($meta.packages | Where-Object { $_.version -ne $version }).Count) {
        throw 'The workspace and release versions differ.'
    }
    & pnpm.cmd install --frozen-lockfile
    if ($LASTEXITCODE) { throw 'Frontend dependency installation failed.' }
    & pnpm.cmd run build
    if ($LASTEXITCODE) { throw 'Frontend build failed.' }
    $env:CARGO_ENCODED_RUSTFLAGS = @("--remap-path-prefix=$env:USERPROFILE=build-user", "--remap-path-prefix=$client=source") -join [char]31
    & cargo build --release --workspace --exclude lingkong-daemon --locked --target $target
    if ($LASTEXITCODE) { throw 'Release build failed.' }
    $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags
    if ((Get-Item -LiteralPath (Join-Path $root 'lingkong.exe')).VersionInfo.ProductVersion -ne $version) { throw 'Desktop version mismatch.' }
    Push-Location -LiteralPath (Join-Path $client 'ssh')
    try {
        if ((& go env GOOS) -ne 'windows' -or (& go env GOARCH) -ne 'amd64') {
            throw 'A Windows x64 Go toolchain is required.'
        }
        & go test -mod=readonly ./...
        if ($LASTEXITCODE) { throw 'SSH transport tests failed.' }
        & go build -mod=readonly -buildvcs=false -trimpath -ldflags '-s -w' -o (Join-Path $root 'lingkong-ssh.exe') .
        if ($LASTEXITCODE) { throw 'SSH helper build failed.' }
    } finally { Pop-Location }
    $resources = @{'windows/Restore-Previous.ps1' = 'Restore-Previous.ps1'}
    foreach ($file in 'lingkong-mcp.exe','lingkong-cli.exe','lingkong-ssh.exe','WebView2Loader.dll') {
        if (!(Test-Path -LiteralPath (Join-Path $root $file) -PathType Leaf)) { throw "Missing $file" }
        # Tauri's Windows GNU bundler includes the WebView2 loader itself.
        if ($file -ne 'WebView2Loader.dll') { $resources["../target/$target/release/$file"] = $file }
    }
    # Bundle the explicit resource list, then sign the final renamed installer.
    $bundle = @{bundle=@{resources=$resources;createUpdaterArtifacts=$false}} | ConvertTo-Json -Depth 6 -Compress
    & cargo tauri bundle --ci --target $target --bundles nsis --config $bundle
    if ($LASTEXITCODE) { throw 'NSIS packaging failed.' }
    $installer = Join-Path $root "bundle/nsis/LingKong Desktop_$($version)_x64-setup.exe"
    if (!(Test-Path -LiteralPath $installer -PathType Leaf)) { throw 'NSIS installer not found.' }
    New-Item -ItemType Directory -Path $dest -Force | Out-Null
    $exe = Join-Path $dest $name
    Copy-Item -LiteralPath $installer -Destination $exe -Force
    $plain = [Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($keyFile), $null, [Security.Cryptography.DataProtectionScope]::CurrentUser)
    try {
        $env:TAURI_SIGNING_PRIVATE_KEY = [Text.Encoding]::UTF8.GetString($plain).Trim()
        & cargo tauri signer sign --password= --app-version $version $exe *> $null
        if ($LASTEXITCODE -ne 0) { throw 'Signing failed. Verify the local release key and Tauri CLI version.' }
    } finally {
        $env:TAURI_SIGNING_PRIVATE_KEY = $null
        [Array]::Clear($plain,0,$plain.Length)
    }
    $sig = [IO.File]::ReadAllText("$exe.sig").Trim()
    $manifest = [ordered]@{
        version = $version
        notes = $notes
        pub_date = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
        platforms = @{'windows-x86_64' = @{
            url = "https://github.com/Raintee-CN/raintee-desk-controller/releases/download/v$version/$name"
            signature = $sig
        }}
    }
    $manifest | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $dest 'latest.json') -Encoding utf8NoBOM
    $hashes = foreach ($entry in @($name, "$name.sig", 'latest.json')) {
        $hash = (Get-FileHash -LiteralPath (Join-Path $dest $entry) -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $entry"
    }
    $hashes | Set-Content -LiteralPath (Join-Path $dest 'SHA256SUMS.txt') -Encoding ascii
    & (Join-Path $PSScriptRoot 'verify.ps1') -Directory $dest
    Write-Host "Verified release files in $dest"
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags
    Pop-Location
}
