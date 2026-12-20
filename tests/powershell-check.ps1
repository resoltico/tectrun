# SPDX-License-Identifier: AGPL-3.0-only
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Bundle)
$ErrorActionPreference = 'Stop'
if ($env:TECTRUN_TEST_MODULES) {
    $env:PSModulePath = $env:TECTRUN_TEST_MODULES + [IO.Path]::PathSeparator + $env:PSModulePath
}
$pins = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot 'toolchains.json') | ConvertFrom-Json
Import-Module PSScriptAnalyzer -RequiredVersion $pins.PSScriptAnalyzer.version
$fixtures = Get-ChildItem -LiteralPath $PSScriptRoot -File -Filter '*.ps1' |
    Where-Object { -not $_.Name.StartsWith('._', [StringComparison]::Ordinal) }
$inputs = @((Join-Path $Bundle 'install.ps1'), (Join-Path $Bundle 'quick-install.ps1')) +
    @($fixtures | ForEach-Object FullName)
foreach ($file in $inputs) {
    $findings = @(Invoke-ScriptAnalyzer -Path $file -Settings (Join-Path $PSScriptRoot 'PSScriptAnalyzerSettings.psd1'))
    if ($findings.Count) {
        $findings | Format-Table -Wrap | Out-Host
        throw "Script analysis failed on $file."
    }
}
$modernSyntax = '$x = $null ?? 1; Write-Output $x'
if ($PSVersionTable.PSEdition -eq 'Desktop') {
    $errors = $null
    [void][Management.Automation.Language.Parser]::ParseInput($modernSyntax, [ref]$null, [ref]$errors)
    if (-not $errors.Count) { throw 'The Windows PowerShell parser missed the syntax control.' }
} else {
    $control = @(Invoke-ScriptAnalyzer -ScriptDefinition $modernSyntax -Settings (Join-Path $PSScriptRoot 'PSScriptAnalyzerSettings.psd1'))
    if ('PSUseCompatibleSyntax' -notin @($control.RuleName)) { throw 'Compatibility analyzer missed the PowerShell 5.1 syntax control.' }
}

Import-Module Pester -RequiredVersion $pins.Pester.version
$config = New-PesterConfiguration
$config.Run.Container = @(New-PesterContainer -Path (Join-Path $PSScriptRoot 'artifacts.Tests.ps1') -Data @{ Bundle = $Bundle })
$config.Run.PassThru = $true
$config.Run.Throw = $true
$config.Output.Verbosity = 'Detailed'
$result = Invoke-Pester -Configuration $config
if ($result.Result -ne 'Passed' -or $result.TotalCount -ne 4 -or $result.SkippedCount -or $result.NotRunCount) {
    throw 'PowerShell artifact suite failed, skipped cases or did not complete.'
}
Write-Host "PowerShell artifact qualification complete ($($result.PassedCount) cases)"
