# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

param(
    [Parameter(Mandatory = $true)][string]$Bundle,
    [string]$RuntimeProfileDirectory
)
$ErrorActionPreference = 'Stop'
if ($env:TECTRUN_TEST_MODULES) {
    $env:PSModulePath = $env:TECTRUN_TEST_MODULES + [IO.Path]::PathSeparator + $env:PSModulePath
}
$pins = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '../toolchains.json') | ConvertFrom-Json
$analyzer = Import-Module PSScriptAnalyzer -RequiredVersion $pins.PSScriptAnalyzer.version -PassThru
$profileDirectory = Join-Path $analyzer.ModuleBase 'compatibility_profiles'
$targetProfiles = @(
    'win-48_x64_10.0.17763.0_5.1.17763.316_x64_4.0.30319.42000_framework',
    'win-4_x64_10.0.18362.0_7.0.0_x64_3.1.2_core'
)
if ($RuntimeProfileDirectory) {
    New-Item -ItemType Directory -Path $RuntimeProfileDirectory | Out-Null
    foreach ($profile in Get-ChildItem -LiteralPath $profileDirectory -File -Filter '*.json') {
        if ($profile.Name -notlike 'union_*') {
            Copy-Item -LiteralPath $profile.FullName -Destination $RuntimeProfileDirectory
        }
    }
    $profileDirectory = $RuntimeProfileDirectory
    $collector = if ($PSVersionTable.PSEdition -eq 'Desktop') {
        'Microsoft.PowerShell.CrossCompatibility.dll'
    } else {
        'PSv7\Microsoft.PowerShell.CrossCompatibility.dll'
    }
    Import-Module -Name (Join-Path $analyzer.ModuleBase $collector)
    $modulePath = $env:PSModulePath
    try {
        # The collector imports each discovered module. The bootstrap uses
        # Core, Management and Utility. The collector adds Core itself.
        $inboxModules = Join-Path $PSHOME 'Modules'
        $env:PSModulePath = $inboxModules
        $otherModules = @(Get-ChildItem -LiteralPath $inboxModules -Directory |
            Where-Object Name -NotIn @('Microsoft.PowerShell.Management', 'Microsoft.PowerShell.Utility') |
            ForEach-Object FullName)
        $runtimeProfile = Join-Path $profileDirectory 'tectrun-runtime.json'
        Write-Output 'Collecting the PowerShell runtime compatibility profile.'
        $collection = @{
            PlatformId = 'tectrun-runtime'
            Validate = $true
            OutFile = $runtimeProfile
        }
        if ($otherModules.Count -gt 0) { $collection.ExcludeModulePathPrefix = $otherModules }
        New-PSCompatibilityProfile @collection | Out-Null
    } finally {
        $env:PSModulePath = $modulePath
    }
    $targetProfiles += 'tectrun-runtime'
}
Write-Output 'Analyzing the rendered PowerShell launchers.'
$settings = @{
    Rules = @{
        PSUseCompatibleSyntax = @{ Enable = $true; TargetVersions = @('5.1', '7.0') }
        PSUseCompatibleCommands = @{ Enable = $true; TargetProfiles = $targetProfiles; ProfileDirPath = $profileDirectory }
        PSUseCompatibleTypes = @{ Enable = $true; TargetProfiles = $targetProfiles; ProfileDirPath = $profileDirectory }
    }
}
function Test-LauncherSyntax([string]$Source) {
    $errors = $null
    $ast = [Management.Automation.Language.Parser]::ParseInput($Source, [ref]$null, [ref]$errors)
    return ($errors.Count -eq 0 -and !$ast.ScriptRequirements -and !$ast.ParamBlock)
}
foreach ($source in @('#requires -Version 99.0', 'param([string] $Name)', 'if (')) {
    if (Test-LauncherSyntax $source) { throw 'Launcher syntax gate accepted an invalid control.' }
}
foreach ($name in @('install.ps1', 'quick-install.ps1')) {
    $script = Join-Path $Bundle $name
    if (!(Test-LauncherSyntax (Get-Content -Raw -LiteralPath $script))) {
        throw "$name must parse without executable requirements or a parameter block."
    }
    $findings = @(Invoke-ScriptAnalyzer -Path $script -Settings $settings)
    if ($findings.Count -ne 0) {
        $findings | Format-List | Out-String | Write-Error
        exit 1
    }
}
$control = Join-Path $PSScriptRoot 'bootstrap-broken.ps1'
$rejected = @(Invoke-ScriptAnalyzer -Path $control | Where-Object Severity -eq ParseError)
if ($rejected.Count -eq 0) { throw 'PSScriptAnalyzer accepted the malformed launcher control.' }

$compatibilityControl = Join-Path $PSScriptRoot 'bootstrap-incompatible.ps1'
if (!(Test-LauncherSyntax (Get-Content -Raw -LiteralPath $compatibilityControl))) {
    throw 'The Windows PowerShell compatibility control must parse.'
}
$incompatible = @(Invoke-ScriptAnalyzer -Path $compatibilityControl -Settings $settings |
    Where-Object RuleName -eq PSUseCompatibleCommands)
if ($incompatible.Count -eq 0) {
    throw 'PSScriptAnalyzer accepted a command unavailable in Windows PowerShell 5.1.'
}
