# Shared payload whitelist for development assembly and the installer.
function Get-PuddingPluginIcon([string]$Directory) {
    $encoded = & node (Join-Path $PSScriptRoot 'plugin-manifest.mjs') $Directory
    if ($LASTEXITCODE -ne 0) { throw "Cannot resolve plugin icon: $Directory" }
    if ($encoded) { return [Uri]::UnescapeDataString($encoded) }
}

function Get-ProductFiles {
    $projectRoot = Split-Path -Parent $PSScriptRoot
    [pscustomobject]@{ Relative = 'pudding.exe'; Source = (Join-Path $projectRoot 'target/release/pudding.exe') }
    $bridgeJson = & node (Join-Path $projectRoot 'scripts/bridges.mjs') files
    if ($LASTEXITCODE -ne 0) { throw 'Cannot resolve bridge product files' }
    $bridgeJson | ConvertFrom-Json | ForEach-Object { $_ }
    foreach ($pluginName in @('windows-scheduler', 'web-search')) {
        $directory = (Resolve-Path (Join-Path $projectRoot "plugins/$pluginName")).Path
        if (-not (Test-Path -LiteralPath (Join-Path $directory '.pudding-plugin/manifest.json') -PathType Leaf)) {
            throw "Missing core plugin manifest: $directory"
        }
        $icon = Get-PuddingPluginIcon $directory
        foreach ($file in Get-ChildItem -LiteralPath $directory -Recurse -File -Force) {
            if ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Redirected plugin file: $($file.FullName)" }
            $name = $file.FullName.Substring($directory.Length + 1).Replace('\', '/')
            if ($name -eq 'version.json') { continue }
            if ($name -ne $icon -and $name -notin @('.pudding-plugin/manifest.json', 'README.md') -and $name -notmatch '^skills/.+\.md$') { throw "Unexpected core plugin file: $name" }
            [pscustomobject]@{ Relative = "plugins/$pluginName/$name"; Source = $file.FullName }
        }
    }
}
