# Runs live BGI questions with a simulated game-launch response.
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$ModelConfig,
    [Parameter(Mandatory = $true)][string]$BridgeConfig,
    [string]$ModelId = '',
    [ValidateSet('none', 'agent', 'bridge', 'both')][string]$Breakpoint = 'none',
    [ValidateRange(1, 32)][int]$Cases = 32,
    [ValidateRange(1, 4)][int]$Parallel = 4,
    [string]$Case = '',
    [switch]$SkipBuild
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..')).TrimEnd('\', '/')
$stage = [IO.Path]::GetFullPath((Join-Path $root 'target/.tmp/bgi-agent-debug'))
$report = Join-Path $root 'target/reports/bgi-agent-debug.json'
$toolTemp = Join-Path $root 'target/tmp'
$cleanupScript = Join-Path $PSScriptRoot 'remove-build-output.ps1'

# Only the fixed directory owned by this script may be created and removed.
if ($Breakpoint -ne 'none' -and -not $Case) { throw 'Select a case by name or number to pause at a breakpoint.' }
$configPath = [IO.Path]::GetFullPath($ModelConfig)
if (-not (Test-Path -LiteralPath $configPath -PathType Leaf)) { throw "Model config not found: $configPath" }
$bridgePath = [IO.Path]::GetFullPath($BridgeConfig)
if (-not (Test-Path -LiteralPath $bridgePath -PathType Leaf)) { throw "Bridge config not found: $bridgePath" }
if (-not (Test-Path -LiteralPath $cleanupScript -PathType Leaf)) { throw "Cleanup entry missing: $cleanupScript" }
if (Test-Path -LiteralPath $stage) { throw "Staging directory already exists, refusing to overwrite: $stage" }
# Fixed parents may be created when absent; an existing one must be a regular directory on every level.
foreach ($parent in @((Join-Path $root 'target'), $toolTemp, (Join-Path $root 'target/.tmp'))) {
    if (Test-Path -LiteralPath $parent) {
        $item = Get-Item -LiteralPath $parent -Force
        if (-not $item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Staging parent is not a regular directory: $parent"
        }
    }
    else {
        New-Item -ItemType Directory -Path $parent -ErrorAction Stop | Out-Null
    }
}

$variables = @{
    TEMP = $toolTemp
    TMP = $toolTemp
    TMPDIR = $toolTemp
    PUDDING_TEST_ROOT = $stage
    PUDDING_BGI_BRIDGE_CONFIG = $bridgePath
    PUDDING_MODEL_CONFIG = $configPath
    PUDDING_TEST_MODEL = $ModelId
    PUDDING_BGI_CASE = if ($Case) { "$Case" } else { '' }
    PUDDING_BGI_CASES = "$Cases"
    PUDDING_BGI_PARALLEL = "$Parallel"
    PUDDING_BGI_BREAKPOINT = $Breakpoint
}
$saved = @{}
foreach ($name in $variables.Keys) { $saved[$name] = [Environment]::GetEnvironmentVariable($name, 'Process') }

$exitCode = 1
$stageCreated = $false
$cleanupFailed = $false
try {
    foreach ($name in $variables.Keys) { [Environment]::SetEnvironmentVariable($name, $variables[$name], 'Process') }
    New-Item -ItemType Directory -Path $stage -ErrorAction Stop | Out-Null
    $stageCreated = $true
    New-Item -ItemType Directory -Path (Split-Path -Parent $report) -Force | Out-Null

    Push-Location $root
    try {
        if (-not $SkipBuild) {
            & pnpm run prebackend
            if ($LASTEXITCODE -ne 0) { throw "pnpm run prebackend failed with exit code $LASTEXITCODE" }
        }

        Write-Host "Cases: $Cases$(if ($Case) { ", selected case $Case" })  Parallel: $Parallel  Breakpoint: $Breakpoint"
        Write-Host "Report: $report"
        if ($Breakpoint -ne 'none') {
            Write-Host 'The run stops at each breakpoint: press Enter to continue, d to refuse.'
        }

        & cargo test --locked --offline --no-default-features --features dev-ipc --lib live_bgi_agent_debug -- --ignored --nocapture --test-threads=1
        $exitCode = $LASTEXITCODE
    }
    finally {
        Pop-Location
    }
}
finally {
    # Only a directory created by this run may be removed; TEMP stays redirected until cleanup has finished.
    if ($stageCreated) {
        try {
            & $cleanupScript -Path $stage
            if ($LASTEXITCODE -ne 0) { throw "cleanup entry exited with code $LASTEXITCODE" }
            if (Test-Path -LiteralPath $stage) { throw "staging directory still exists after cleanup" }
        }
        catch {
            $cleanupFailed = $true
            Write-Warning "Staging cleanup failed for ${stage}: $($_.Exception.Message)"
        }
    }
    foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name], 'Process') }
    if ($cleanupFailed) { Write-Warning "Left in place for inspection: $report" }
}

if ($cleanupFailed -and $exitCode -eq 0) { $exitCode = 1 }
exit $exitCode
