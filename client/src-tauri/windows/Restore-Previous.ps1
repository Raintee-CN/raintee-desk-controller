#Requires -Version 5.1
# Run this installed script after closing Desktop, MCP, CLI and SSH.
# It restores only application files and never starts a restored executable.
[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Assert-LingKongDirectory([string]$Path) {
    $dir = [IO.DirectoryInfo]::new($Path)
    while ($null -ne $dir) {
        if (-not $dir.Exists -or ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Unsafe directory.'
        }
        $dir = $dir.Parent
    }
}

function Assert-LingKongFile([string]$Path) {
    $file = [IO.FileInfo]::new($Path)
    if (-not $file.Exists -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Missing or unsafe file.'
    }
    return $file.Length
}

# Use the framework API even when Windows PowerShell is launched with a
# restricted module path and cannot load the Get-FileHash cmdlet.
function Get-LingKongDigest([string]$Path) {
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        $f = [IO.File]::Open($Path, 'Open', 'Read', 'Read')
        try { return [Convert]::ToBase64String($sha.ComputeHash($f)) }
        finally { $f.Dispose() }
    } finally { $sha.Dispose() }
}

$lock = $null
$items = @()
$committed = $false
$recovered = $true
$clean = $true
$failure = 'Run the installed copy of Restore-Previous.ps1 in a regular installation directory.'
try {
    $root = [IO.Path]::GetFullPath($PSScriptRoot)
    if ($root -eq [IO.Path]::GetPathRoot($root)) { throw 'Unsafe root.' }
    Assert-LingKongDirectory $root
    [void](Assert-LingKongFile $PSCommandPath)

    # Share the installer's CREATE_NEW / DELETE_ON_CLOSE exclusion protocol.
    $failure = 'Another update is running or this installation is not writable.'
    $lock = [IO.FileStream]::new([IO.Path]::Combine($root, '.lingkong-update.lock'),
        [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None,
        4096, [IO.FileOptions]::DeleteOnClose)

    $failure = 'No complete, safe LingKong backup is available. Nothing was restored.'
    $backup = [IO.Path]::Combine($root, 'previous')
    Assert-LingKongDirectory $backup
    $marker = [IO.Path]::Combine($backup, '.complete')
    $length = Assert-LingKongFile $marker
    if ($length -gt 128) { throw 'Invalid backup marker.' }
    # Match hooks.nsh. Old portable backups have an empty marker and new
    # portable backups use a tag. Neither should become a managed install.
    $version = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($marker))
    $managed = $length -ne 0 -and $version -cne 'portable-ssh'
    if ($managed -and $version -cnotmatch '\A[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?(?:\r?\n)?\z') {
        throw 'Invalid backup version.'
    }
    $withSSH = $length -ne 0 -and $version.TrimEnd() -cne '0.8.0'
    $helper = [IO.Path]::Combine($backup, 'lingkong-ssh.exe')
    if (-not $withSSH -and ([IO.File]::Exists($helper) -or [IO.Directory]::Exists($helper))) {
        throw 'Unexpected SSH helper in legacy backup.'
    }

    # Staging and undo paths stay on the same volume. Only fixed names are
    # accepted from previous. No paths are ever taken from file contents.
    $prefix = '.lk-restore-' + [guid]::NewGuid().ToString('N') + '-'
    $names = @('lingkong.exe', 'lingkong-mcp.exe', 'lingkong-cli.exe', 'WebView2Loader.dll', 'lingkong-ssh.exe', '.lingkong-installed')
    foreach ($name in $names) {
        $isMarker = $name -eq '.lingkong-installed'
        $source = if ($isMarker) { $marker } else { [IO.Path]::Combine($backup, $name) }
        # Non-published files still participate in probe and undo. They
        # disappear on success and come back if the transaction fails.
        $publish = if ($isMarker) { $managed } elseif ($name -eq 'lingkong-ssh.exe') { $withSSH } else { $true }
        if ($publish -and (Assert-LingKongFile $source) -le 0) { throw 'Empty backup.' }
        $items += [pscustomobject]@{
            Source = $source
            Target = [IO.Path]::Combine($root, $name)
            Stage = [IO.Path]::Combine($root, $prefix + $name + '.new')
            Undo = [IO.Path]::Combine($root, $prefix + $name + '.old')
            Publish = $publish
            Staged = $false
            Saved = $false
            Replaced = $false
        }
    }

    $failure = 'Close LingKong Desktop, MCP, CLI and SSH, then retry. Check installation permissions.'
    foreach ($item in $items) {
        if ([IO.Directory]::Exists($item.Target)) { throw 'Unexpected directory.' }
        if ([IO.File]::Exists($item.Target)) {
            [void](Assert-LingKongFile $item.Target)
            $probe = [IO.File]::Open($item.Target, 'Open', 'ReadWrite', 'None')
            $probe.Dispose()
        }
    }

    $failure = 'Unable to stage and verify the backup. Nothing was restored.'
    foreach ($item in $items) {
        if (-not $item.Publish) { continue }
        $out = [IO.File]::Open($item.Stage, 'CreateNew', 'Write', 'None')
        $item.Staged = $true
        try {
            $source = [IO.File]::Open($item.Source, 'Open', 'Read', 'Read')
            try { $source.CopyTo($out) } finally { $source.Dispose() }
            $out.Flush($true)
        } finally { $out.Dispose() }
        if ((Get-LingKongDigest $item.Stage) -cne (Get-LingKongDigest $item.Source)) {
            throw 'Copy verification failed.'
        }
    }

    # Publish the managed marker last. Move never overwrites an existing
    # file, so a changed destination cannot redirect a write into a link.
    $failure = 'Restore failed. The original installation was put back. Close all clients and retry.'
    foreach ($item in $items) {
        if ([IO.File]::Exists($item.Target)) {
            [void](Assert-LingKongFile $item.Target)
            [IO.File]::Move($item.Target, $item.Undo)
            $item.Saved = $true
        }
        if ($item.Publish) {
            [IO.File]::Move($item.Stage, $item.Target)
            $item.Replaced = $true
            $item.Staged = $false
        }
    }
    $committed = $true
} catch {
    for ($i = $items.Count - 1; $i -ge 0; $i--) {
        $item = $items[$i]
        try {
            if ($item.Replaced) {
                [IO.File]::Move($item.Target, $item.Stage)
                $item.Staged = $true
            }
            if ($item.Saved) { [IO.File]::Move($item.Undo, $item.Target) }
        } catch { $recovered = $false }
    }
} finally {
    foreach ($item in $items) {
        try {
            if ($item.Staged) { [IO.File]::Delete($item.Stage) }
            if ($committed -and $item.Saved) { [IO.File]::Delete($item.Undo) }
        } catch { $clean = $false }
    }
    if ($null -ne $lock) { $lock.Dispose() }
}

if (-not $recovered) {
    Write-Output 'Restore interrupted. Do not launch LingKong. The previous backup is intact. Close all clients and run this script again.'
    exit 2
}
if (-not $clean) { Write-Output 'Temporary restore files could not all be removed.' }
if (-not $committed) {
    Write-Output $failure
    exit 1
}
Write-Output 'Restored all LingKong programs from the previous installation. You can now start the desktop application.'
exit 0
