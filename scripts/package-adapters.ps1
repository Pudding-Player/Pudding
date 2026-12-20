[CmdletBinding()]
param(
    [ValidateSet('Build', 'Check')][string]$Action = 'Check',
    [string[]]$Plugin = @(),
    [switch]$IncludeBundled
)
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$output = Join-Path $root 'dist\plugins'
$pluginManifestPath = '.pudding-plugin/manifest.json'
. (Join-Path $PSScriptRoot 'product-files.ps1')
$utf8 = [Text.UTF8Encoding]::new($false)
$lock = Get-Content -LiteralPath (Join-Path $root 'scripts/bridges.lock.json') -Raw -Encoding UTF8 | ConvertFrom-Json
# 单独分发随包桥时复用安装器文件清单，包括根目录下的提供程序和空配置模板。
$shippable = @($lock.bridges | Where-Object {
    (!$_.PSObject.Properties['enabled'] -or $_.enabled -ne $false) -and ($IncludeBundled -or !$_.bundled)
})
$binaries = @{}
foreach ($bridge in $lock.bridges) {
    $binaries[$bridge.id] = @(foreach ($name in $bridge.binaries) {
        if ($bridge.PSObject.Properties['provider'] -and $bridge.provider.executable -eq $name) { $name } else { "bridge/$name" }
    })
}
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

function Assert-Package([string]$Directory, [string]$Id, [bool]$Upgrade = $false) {
    Assert-NoLink $Directory
    $metadataPath = Join-Path $Directory 'bridge-package.json'
    Assert-NoLink $metadataPath
    $metadata = Get-Content -LiteralPath $metadataPath -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($metadata.schemaVersion -ne 1 -or $metadata.id -ne $Id -or $metadata.platform -ne 'win-x64' -or $metadata.published -ne $false) {
        throw "Invalid adapter package metadata: $Directory"
    }
    $expected = @('bridge-package.json')
    $manifestPath = Get-PluginManifestFile $Directory
    $pluginIconPath = Get-PuddingPluginIcon $Directory
    foreach ($file in $metadata.files) {
        if (($file.path -cne $pluginIconPath -and $file.path -notmatch '^[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*$') -or ($file.path.Split('/') | Where-Object { $_ -in @('.', '..') }) -or $file.path -in $expected) {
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
    $manifest = Get-Content -LiteralPath $manifestPath -Raw -Encoding UTF8 | ConvertFrom-Json
    Assert-AdapterManifest $manifest $Id $Directory
    if ($manifest.version -ne $metadata.version) { throw "Adapter version mismatch: $Directory" }
    if ($pluginIconPath -and $pluginIconPath -cnotin $expected) { throw "Missing icon checksum: $pluginIconPath" }
    if ('version.json' -in $expected) {
        Assert-VersionMetadata (Join-Path $Directory 'version.json') $manifest
    }
    $expectedBinaries = @($binaries[$Id])
    if ($Upgrade) {
        # 先按旧包自己的完整清单核验，允许本次增加提供者；最终包仍按当前锁文件核验。
        $expectedBinaries = @($metadata.files | Where-Object { $_.path -match '\.(exe|dll)$' } | ForEach-Object { $_.path })
    }
    if (-not $expectedBinaries.Count) { throw "Unknown adapter package: $Id" }
    foreach ($name in $expectedBinaries) {
        $path = Join-Path $Directory $name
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
    if (Test-Path -LiteralPath $directory) { Assert-Package $directory $id $true }
    $files = @{}
    $files[$pluginManifestPath] = $manifestPath
    $pluginIconPath = Get-PuddingPluginIcon $source
    if ($pluginIconPath) { $files[$pluginIconPath] = Join-Path $source $pluginIconPath }
    $item = $shippable | Where-Object id -eq $id
    if ($item.bundled) {
        $prefix = "plugins/$id/"
        foreach ($product in Get-ProductFiles) {
            if ($product.Relative.StartsWith($prefix, [StringComparison]::Ordinal)) {
                $files[$product.Relative.Substring($prefix.Length)] = $product.Source
            }
        }
        $assetNames = @('README.md', 'version.json')
        # 独立包保留清单声明的诊断入口；安装器只使用产品文件清单。
        $deliveryPath = Join-Path $source 'bridge/delivery.json'
        if (Test-Path -LiteralPath $deliveryPath -PathType Leaf) {
            Assert-NoLink $deliveryPath
            $delivery = Get-Content -LiteralPath $deliveryPath -Raw -Encoding UTF8 | ConvertFrom-Json
            if ($delivery.files -isnot [array]) { throw "Invalid plugin asset list: $deliveryPath" }
            $assetNames += $delivery.files
        }
        $assets = $assetNames | Select-Object -Unique | Where-Object { !$files.ContainsKey($_) }
    } else {
        $deliveryPath = Join-Path $source 'bridge/delivery.json'
        Assert-NoLink $deliveryPath
        $delivery = Get-Content -LiteralPath $deliveryPath -Raw -Encoding UTF8 | ConvertFrom-Json
        if ($delivery.files -isnot [array]) { throw "Invalid plugin asset list: $deliveryPath" }
        $assets = $delivery.files
        if ($item.PSObject.Properties['provider']) {
            $template = Join-Path $root "$($item.path)/$($item.provider.template)"
            Assert-NoLink $template
            if (-not (Test-Path -LiteralPath $template -PathType Leaf)) { throw "Missing provider template: $template" }
            $files['bridge/bridge.config.example.json'] = $template
        }
    }
    foreach ($asset in $assets) {
        if ($asset -isnot [string] -or $files.ContainsKey($asset)) { throw "Invalid or duplicate plugin asset: $asset" }
        $files[$asset] = Get-PackageAsset $source $asset
    }
    if ($files.ContainsKey('version.json')) { Assert-VersionMetadata $files['version.json'] $manifest }
    Assert-NoLink (Join-Path $source 'skills')
    foreach ($file in Get-ChildItem -LiteralPath (Join-Path $source 'skills') -Recurse -File) {
        if ($pluginIconPath -and $file.FullName -eq $files[$pluginIconPath]) { continue }
        if ($file.Extension -ne '.md') { throw "Unsupported skill package file: $($file.FullName)" }
        $files[$file.FullName.Substring($source.Length + 1).Replace('\','/')] = $file.FullName
    }
    foreach ($name in $binaries[$id]) {
        $path = Join-Path $root "target\bridge\$id\$([IO.Path]::GetFileName($name))"
        Assert-NoLink $path
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "Build adapter first: $path" }
        if ($item.bundled) {
            if (!$files[$name] -or [IO.Path]::GetFullPath($files[$name]) -ne $path) { throw "Bundled file mismatch: $name" }
            continue
        }
        $nativeSource = Get-ChildItem -LiteralPath (Join-Path $source 'bridge') -Recurse -File |
            Where-Object { $_.Extension -in @('.cpp', '.hpp', '.h', '.rc', '.cmd') } |
            Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1
        if ($item.PSObject.Properties['provider'] -and $name -eq $item.provider.executable) {
            $providerSource = Join-Path (Join-Path $root $item.path) (Split-Path -Parent $item.provider.build)
            Assert-NoLink $providerSource
            # Rust 提供者通过 IPC 装载独立 DLL，不编译 C++ 桥；两份载荷各自校验输入时间。
            if (Test-Path -LiteralPath (Join-Path $providerSource 'Cargo.toml') -PathType Leaf) { $nativeSource = $null }
            $providerInputs = @(Get-ChildItem -LiteralPath $providerSource -Recurse -File |
                Where-Object { $_.Extension -in @('.rs', '.toml', '.lock', '.cmd', '.cpp', '.hpp', '.h', '.json') } |
                Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1)
            $nativeSource = @($nativeSource) + $providerInputs + @((Get-Item -LiteralPath $manifestPath), (Get-Item -LiteralPath (Join-Path $source 'bridge/tools.json'))) |
                Where-Object { $_ } | Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1
        }
        if ($nativeSource -and (Get-Item -LiteralPath $path).LastWriteTimeUtc -lt $nativeSource.LastWriteTimeUtc) {
            throw "Native payload predates source; rebuild adapter before packaging: $path"
        }
        $files[$name] = $path
    }
    $generated = @{}
    foreach ($name in $binaries[$id]) {
        $hash = Get-Sha256 $files[$name]
        $generated["$name.sha256"] = "$hash  $([IO.Path]::GetFileName($name))`n"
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
        # 已启动的提供程序可能被宿主占用。相同文件无需重写，内容变化时仍按原流程更新。
        if ((Test-Path -LiteralPath $destination -PathType Leaf) -and
            (Get-Sha256 $destination) -eq (Get-Sha256 $files[$relative])) { continue }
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
