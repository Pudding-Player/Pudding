<#
.SYNOPSIS
    Packs target\setup\staging into the two files the installer embeds.

.DESCRIPTION
    Writes target\setup\payload.bin (every file's bytes concatenated in path
    order, compressed as a raw DEFLATE stream) and target\setup\payload.json
    (the manifest, same order). pudding-setup reads both with
    include_bytes!, inflates the stream with flate2 and cuts it up by the
    manifest.

    user\ is left out on purpose: a development machine keeps real model keys
    there. *.log is left out as well. A bridge.config.json in the delivery
    folder holds the token issued on this machine, so it is never whitelisted;
    the empty bridge.config.example.json ships beside the bridge provider and
    is listed by Get-ProductFiles like every other product file.

    Comments are ASCII only: Windows PowerShell reads a .ps1 without a BOM
    using the system ANSI code page, which would garble anything else.

.PARAMETER Source
    Product folder to pack. Defaults to ..\target\setup\staging.

.PARAMETER Output
    Folder for payload.bin and payload.json. Defaults to ..\target\setup.

.PARAMETER BridgeDirectory
    Optional compiled bridge directory to embed without replacing a running product.
    Only the native files named in bridges.lock.json are taken from it; manifests,
    skills and the empty config template always come from staging.

.PARAMETER Executable
    Optional built application to embed without replacing a running product.
    Plugin files always come from the formal source directory.
#>
[CmdletBinding()]
param(
    [string]$Source,
    [string]$Output,
    [string]$Executable,
    [string]$BridgeDirectory
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'product-files.ps1')
& node (Join-Path $PSScriptRoot 'bridges.mjs') verify
if ($LASTEXITCODE -ne 0) { throw 'Bridge build verification failed' }

# Defaults are resolved here, not in the param block: $PSScriptRoot is not set
# yet while parameters are being bound.
if (-not $Source) { $Source = Join-Path $PSScriptRoot '..\target\setup\staging' }
if (-not $Output) { $Output = Join-Path $PSScriptRoot '..\target\setup' }

$productFiles = @(Get-ProductFiles)
$allowedFiles = @($productFiles.Relative)

function Test-Included([string]$relative) {
    return $relative -in $allowedFiles
}

$source = (Resolve-Path -LiteralPath $Source).Path
$output = [System.IO.Path]::GetFullPath($Output)
[System.IO.Directory]::CreateDirectory($output) | Out-Null

# Relative paths use forward slashes; the sort keeps repeated runs identical.
$prefix = $source.TrimEnd('\', '/') + [System.IO.Path]::DirectorySeparatorChar
$files = @(
    Get-ChildItem -LiteralPath $source -Recurse -File |
        ForEach-Object {
            [pscustomobject]@{
                Path = $_.FullName.Substring($prefix.Length).Replace('\', '/')
                Full = $_.FullName
                Size = $_.Length
            }
        } |
        Where-Object { Test-Included $_.Path } |
        Sort-Object -Property Path
)

if ($files.Count -ne $allowedFiles.Count -or @($allowedFiles | Where-Object { $_ -notin $files.Path }).Count) {
    throw 'Staging does not contain the complete product whitelist'
}
if ($Executable) {
    $built = Get-Item -LiteralPath (Resolve-Path -LiteralPath $Executable).Path
    if ($built.PSIsContainer) { throw 'Executable must be a file' }
    foreach ($file in $files) {
        if ($file.Path -eq 'pudding.exe') {
            $file.Full = $built.FullName
            $file.Size = $built.Length
        }
    }
}

if ($BridgeDirectory) {
    $compiledBridge = (Resolve-Path -LiteralPath $BridgeDirectory).Path
    # Product path -> file name inside the compiled bridge directory. Every bundled plugin is laid
    # out under plugins\<id>\ (native files in bridge\, a declared provider beside it). The old
    # global bridge\ root is no longer mapped: payload is a standard plugin for every bridge, and
    # data from older installs is handled by the installer's own compatibility step, not here.
    $compiledNames = @{}
    $lock = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'bridges.lock.json') -Raw | ConvertFrom-Json
    foreach ($bridge in @($lock.bridges | Where-Object { $_.bundled -and $_.enabled -ne $false })) {
        $providerExecutable = if ($bridge.PSObject.Properties['provider']) { $bridge.provider.executable } else { $null }
        foreach ($name in @($bridge.binaries)) {
            $compiledNames["plugins/$($bridge.id)/$(if ($name -eq $providerExecutable) { '' } else { 'bridge/' })$name"] = $name
        }
    }

    foreach ($file in $files) {
        $name = $compiledNames[$file.Path]
        if ($name) {
            $compiled = Get-Item -LiteralPath (Join-Path $compiledBridge $name)
            $file.Full = $compiled.FullName
            $file.Size = $compiled.Length
        }
    }
}

if ($files.Count -eq 0) {
    throw "nothing to pack: $source is empty"
}

$payload = Join-Path $output 'payload.bin'
$stream = [System.IO.File]::Create($payload)
try {
    # CompressionMode::Compress over the raw file stream is a bare DEFLATE
    # stream: no zip container and no gzip header.
    $deflate = [System.IO.Compression.DeflateStream]::new(
        $stream, [System.IO.Compression.CompressionMode]::Compress, $true)
    try {
        foreach ($file in $files) {
            $input = [System.IO.File]::OpenRead($file.Full)
            try { $input.CopyTo($deflate) } finally { $input.Dispose() }
        }
    }
    finally { $deflate.Dispose() }
}
finally { $stream.Dispose() }

$json = [System.Text.StringBuilder]::new()
[void]$json.Append('[')
for ($index = 0; $index -lt $files.Count; $index++) {
    if ($index -gt 0) { [void]$json.Append(',') }
    $escaped = $files[$index].Path.Replace('\', '\\').Replace('"', '\"')
    [void]$json.Append('{"path":"' + $escaped + '","size":' + $files[$index].Size + '}')
}
[void]$json.Append(']')

$manifest = Join-Path $output 'payload.json'
[System.IO.File]::WriteAllText($manifest, $json.ToString(), [System.Text.UTF8Encoding]::new($false))

$raw = ($files | Measure-Object -Property Size -Sum).Sum
$packed = (Get-Item -LiteralPath $payload).Length
Write-Host ("packed {0} files: {1:N0} bytes -> {2:N0} bytes" -f $files.Count, $raw, $packed)
Write-Host "  $payload"
Write-Host "  $manifest"
