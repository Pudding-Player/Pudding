[CmdletBinding()]
param(
    [ValidateSet('Build', 'Check')][string]$Action = 'Check',
    [string[]]$Plugin = @()
)
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$output = Join-Path $root 'dist\plugins'
$pluginManifestPath = '.pudding-plugin/manifest.json'
$pluginIconPath = '.pudding-plugin/icon.png'
$utf8 = [Text.UTF8Encoding]::new($false)
$lock = Get-Content -LiteralPath (Join-Path $root 'scripts/bridges.lock.json') -Raw -Encoding UTF8 | ConvertFrom-Json
# Standalone adapters are the lock entries delivered outside the installer (bundled = false).
# Any of them may already be in dist\plugins; only the enabled ones are built or shipped now.
$standalone = @($lock.bridges | Where-Object { $_.bundled -eq $false })
$shippable = @($standalone | Where-Object { $_.enabled -ne $false })
$binaries = @{}
foreach ($bridge in $standalone) { $binaries[$bridge.id] = @($bridge.binaries) }
if (-not $Plugin.Count) {
    $Plugin = @($shippable | ForEach-Object { $_.id })
}
foreach ($id in $Plugin) {
    if ($id -notin @($shippable | ForEach-Object { $_.id })) { throw "Not an enabled standalone adapter: $id" }
}

function Get-Sha256([string]$Path) {
    $stream = [IO.File]::OpenRead($Path)
    $algorithm = [Security.Cryptography.SHA256]::Create()
    try { return [BitConverter]::ToString($algorithm.ComputeHash($stream)).Replace('-', '').ToLowerInvariant() }
    finally { $algorithm.Dispose(); $stream.Dispose() }
}

function Assert-NoLink([string]$Path) {
    $cursor = [IO.Path]::GetFullPath($Path)
    while ($cursor.StartsWith($root + '\', [StringComparison]::OrdinalIgnoreCase)) {
        if ((Test-Path -LiteralPath $cursor) -and ((Get-Item -LiteralPath $cursor -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Redirected package path: $cursor"
        }
        $cursor = [IO.Path]::GetDirectoryName($cursor)
    }
}

function Get-PluginManifestFile([string]$Directory) {
    $current = Join-Path $Directory $pluginManifestPath
    Assert-NoLink $current
    return $current
}

function Assert-PluginIcon([string]$Path) {
    Assert-NoLink $Path
    $item = Get-Item -LiteralPath $Path -Force
    if ($item.PSIsContainer -or $item.Length -gt 128 * 1024) {
        throw "Invalid plugin icon or icon exceeds the desktop limit: $Path"
    }
    $bytes = [IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -lt 8 -or [BitConverter]::ToString($bytes, 0, 8) -ne '89-50-4E-47-0D-0A-1A-0A') {
        throw "Plugin icon is not a PNG: $Path"
    }
}

function Assert-AdapterManifest($Manifest, [string]$Id, [string]$Path) {
    if ($Manifest.schemaVersion -ne 2 -or $Manifest.id -cne $Id -or
        $Manifest.version -isnot [string] -or [string]::IsNullOrWhiteSpace($Manifest.version) -or
        $Manifest.entry.run -isnot [string] -or [string]::IsNullOrWhiteSpace($Manifest.entry.run)) {
        throw "Invalid v2 plugin manifest: $Path"
    }
}

function Get-PackageAsset([string]$Source, [string]$Name) {
    if ($Name -notmatch '^[A-Za-z0-9_-]+\.(?:md|ps1|json)$' -or
        $Name -in @('bridge-package.json', 'config.json', 'bridge.config.json')) {
        throw "Unsafe plugin asset: $Name"
    }
    $path = Join-Path $Source $Name
    Assert-NoLink $path
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "Missing plugin asset: $path" }
    return $path
}

function Assert-VersionMetadata([string]$Path, $Manifest) {
    $release = Get-Content -LiteralPath $Path -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($release.id -cne $Manifest.id -or $release.version -cne $Manifest.version -or
        $release.releaseUrl -notmatch '^https?://[^/]+/') {
        throw "Invalid plugin version metadata: $Path"
    }
}

function Assert-Package([string]$Directory, [string]$Id) {
    Assert-NoLink $Directory
    $metadataPath = Join-Path $Directory 'bridge-package.json'
    Assert-NoLink $metadataPath
    $metadata = Get-Content -LiteralPath $metadataPath -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($metadata.schemaVersion -ne 1 -or $metadata.id -ne $Id -or $metadata.platform -ne 'win-x64' -or $metadata.published -ne $false) {
        throw "Invalid adapter package metadata: $Directory"
    }
    $expected = @('bridge-package.json')
    foreach ($file in $metadata.files) {
        if ($file.path -notmatch '^[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*$' -or ($file.path.Split('/') | Where-Object { $_ -in @('.', '..') }) -or $file.path -in $expected) {
            throw "Unsafe or duplicate package entry: $($file.path)"
        }
        $path = Join-Path $Directory $file.path
        Assert-NoLink $path
        if (-not (Test-Path -LiteralPath $path -PathType Leaf) -or (Get-Item -LiteralPath $path).Length -ne $file.size -or (Get-Sha256 $path) -ne $file.sha256) {
            throw "Adapter package hash mismatch: $path"
        }
        $expected += $file.path
    }
    foreach ($item in Get-ChildItem -LiteralPath $Directory -Recurse -Force) {
        Assert-NoLink $item.FullName
        $relative = $item.FullName.Substring($Directory.Length + 1).Replace('\','/')
        if ($item.PSIsContainer) {
            if (-not @($expected | Where-Object { $_.StartsWith($relative + '/') }).Count) { throw "Unknown package directory: $relative" }
        } elseif ($relative -notin $expected) { throw "Unknown package file: $relative" }
    }
    $manifest = Get-Content -LiteralPath (Get-PluginManifestFile $Directory) -Raw -Encoding UTF8 | ConvertFrom-Json
    Assert-AdapterManifest $manifest $Id $Directory
    if ($manifest.version -ne $metadata.version) { throw "Adapter version mismatch: $Directory" }
    if ($pluginIconPath -in $expected) {
        Assert-PluginIcon (Join-Path $Directory $pluginIconPath)
    }
    if ('version.json' -in $expected) {
        Assert-VersionMetadata (Join-Path $Directory 'version.json') $manifest
    }
    $expectedBinaries = @($binaries[$Id])
    if (-not $expectedBinaries.Count) { throw "Unknown adapter package: $Id" }
    foreach ($name in $expectedBinaries) {
        $path = Join-Path $Directory "bridge\$name"
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "Missing adapter binary: $path" }
        $hash = (Get-Content -LiteralPath "$path.sha256" -Raw).Split(' ')[0]
        if ($hash -ne (Get-Sha256 $path)) { throw "Binary checksum mismatch: $path" }
    }
    Write-Host "Adapter package verified: $Id $($metadata.version)"
}

if ($Action -eq 'Check') {
    if (-not (Test-Path -LiteralPath $output)) { exit 0 }
    foreach ($directory in Get-ChildItem -LiteralPath $output -Force) {
        if (-not $directory.PSIsContainer -or $directory.Name -notin $binaries.Keys) { throw "Unexpected adapter distribution item: $($directory.FullName)" }
        Assert-Package $directory.FullName $directory.Name
    }
    exit 0
}

foreach ($id in $Plugin) {
    $source = Join-Path $root "bridges/$id/plugins/$id"
    $manifestPath = Get-PluginManifestFile $source
    $manifest = Get-Content -LiteralPath $manifestPath -Raw -Encoding UTF8 | ConvertFrom-Json
    Assert-AdapterManifest $manifest $id $manifestPath
    $directory = Join-Path $output $id
    if (Test-Path -LiteralPath $directory) { Assert-Package $directory $id }
    $files = @{}
    $files[$pluginManifestPath] = $manifestPath
    $icon = Join-Path $source $pluginIconPath
    if (Test-Path -LiteralPath $icon) {
        Assert-PluginIcon $icon
        $files[$pluginIconPath] = $icon
    }
    $deliveryPath = Join-Path $source 'bridge/delivery.json'
    Assert-NoLink $deliveryPath
    $delivery = Get-Content -LiteralPath $deliveryPath -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($delivery.files -isnot [array]) { throw "Invalid plugin asset list: $deliveryPath" }
    foreach ($asset in $delivery.files) {
        if ($asset -isnot [string] -or $files.ContainsKey($asset)) { throw "Invalid or duplicate plugin asset: $asset" }
        $files[$asset] = Get-PackageAsset $source $asset
        if ($asset -eq 'version.json') { Assert-VersionMetadata $files[$asset] $manifest }
    }
    Assert-NoLink (Join-Path $source 'skills')
    foreach ($file in Get-ChildItem -LiteralPath (Join-Path $source 'skills') -Recurse -File) {
        if ($file.Extension -ne '.md') { throw "Unsupported skill package file: $($file.FullName)" }
        $files[$file.FullName.Substring($source.Length + 1).Replace('\','/')] = $file.FullName
    }
    foreach ($name in $binaries[$id]) {
        $path = Join-Path $root "target\bridge\$id\$name"
        Assert-NoLink $path
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "Build adapter first: $path" }
        $nativeSource = Get-ChildItem -LiteralPath (Join-Path $source 'bridge') -Recurse -File |
            Where-Object { $_.Extension -in @('.cpp', '.hpp', '.h', '.rc', '.cmd') } |
            Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1
        if ($nativeSource -and (Get-Item -LiteralPath $path).LastWriteTimeUtc -lt $nativeSource.LastWriteTimeUtc) {
            throw "Native payload predates source; rebuild adapter before packaging: $path"
        }
        $files["bridge/$name"] = $path
    }
    $generated = @{}
    foreach ($name in $binaries[$id]) {
        $hash = Get-Sha256 $files["bridge/$name"]
        $generated["bridge/$name.sha256"] = "$hash  $name`n"
    }
    $expected = @($files.Keys) + @($generated.Keys) + @('bridge-package.json')
    if (Test-Path -LiteralPath $directory) {
        foreach ($item in Get-ChildItem -LiteralPath $directory -Recurse -File -Force) {
            $relative = $item.FullName.Substring($directory.Length + 1).Replace('\','/')
            if ($relative -notin $expected) { throw "Obsolete adapter entry requires reviewed cleanup: $($item.FullName)" }
        }
    }
    New-Item -ItemType Directory -Path $directory -Force | Out-Null
    foreach ($relative in $files.Keys) {
        $destination = Join-Path $directory $relative
        Assert-NoLink $files[$relative]
        Assert-NoLink $destination
        New-Item -ItemType Directory -Path ([IO.Path]::GetDirectoryName($destination)) -Force | Out-Null
        Copy-Item -LiteralPath $files[$relative] -Destination $destination -Force
    }
    foreach ($relative in $generated.Keys) {
        [IO.File]::WriteAllText((Join-Path $directory $relative), $generated[$relative], $utf8)
    }
    $entries = @(foreach ($file in Get-ChildItem -LiteralPath $directory -Recurse -File -Force | Sort-Object FullName) {
        if ($file.Name -eq 'bridge-package.json') { continue }
        [ordered]@{path=$file.FullName.Substring($directory.Length + 1).Replace('\','/'); size=$file.Length; sha256=(Get-Sha256 $file.FullName)}
    })
    $metadata = [ordered]@{schemaVersion=1; id=$id; version=$manifest.version; platform='win-x64'; published=$false; files=$entries}
    [IO.File]::WriteAllText((Join-Path $directory 'bridge-package.json'), (($metadata | ConvertTo-Json -Depth 8) + "`n"), $utf8)
    Assert-Package $directory $id
}
exit 0
