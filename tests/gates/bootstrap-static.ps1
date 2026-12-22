# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

param(
    [Parameter(Mandatory = $true)][string]$Bundle,
    [string[]]$TargetProfiles = @(
        'win-48_x64_10.0.17763.0_5.1.17763.316_x64_4.0.30319.42000_framework',
        'win-4_x64_10.0.18362.0_7.0.0_x64_3.1.2_core'
    )
)
$ErrorActionPreference = 'Stop'
if ($env:TECTRUN_TEST_MODULES) {
    $env:PSModulePath = $env:TECTRUN_TEST_MODULES + [IO.Path]::PathSeparator + $env:PSModulePath
}
$pins = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '../toolchains.json') | ConvertFrom-Json
Import-Module PSScriptAnalyzer -RequiredVersion $pins.PSScriptAnalyzer.version
$settings = @{
    Rules = @{
        PSUseCompatibleSyntax = @{ Enable = $true; TargetVersions = @('5.1', '7.0') }
        PSUseCompatibleCommands = @{ Enable = $true; TargetProfiles = $TargetProfiles }
        PSUseCompatibleTypes = @{ Enable = $true; TargetProfiles = $TargetProfiles }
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
