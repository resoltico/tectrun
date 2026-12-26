# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

param(
    [Parameter(Mandatory = $true)][string]$Bundle,
    [string]$RuntimeProfileDirectory
)
$ErrorActionPreference = 'Stop'
$desktop = $PSVersionTable.PSEdition -eq 'Desktop'

function Read-LauncherAst([string]$Source) {
    $errors = $null
    $ast = [Management.Automation.Language.Parser]::ParseInput($Source, [ref]$null, [ref]$errors)
    if ($errors.Count -eq 0 -and !$ast.ScriptRequirements -and !$ast.ParamBlock) {
        return $ast
    }
}

function Get-MissingLauncherDependencies([Management.Automation.Language.ScriptBlockAst]$Ast) {
    $functions = $Ast.FindAll({
        $args[0] -is [Management.Automation.Language.FunctionDefinitionAst]
    }, $true).Name
    $commands = $Ast.FindAll({
        $args[0] -is [Management.Automation.Language.CommandAst]
    }, $true)
    foreach ($command in $commands) {
        $name = $command.GetCommandName()
        if ($name -and $name -notin $functions -and !(Get-Command -Name $name -ErrorAction SilentlyContinue)) {
            "Unavailable command '$name'."
        }
    }
    $types = $Ast.FindAll({
        $args[0] -is [Management.Automation.Language.TypeExpressionAst] -or
            $args[0] -is [Management.Automation.Language.TypeConstraintAst]
    }, $true)
    foreach ($type in $types) {
        if (!$type.TypeName.GetReflectionType()) {
            "Unavailable type '$($type.TypeName.FullName)'."
        }
    }
}

foreach ($source in @('#requires -Version 99.0', 'param([string] $Name)', 'if (')) {
    if (Read-LauncherAst $source) { throw 'Launcher syntax gate accepted an invalid control.' }
}
$launchers = foreach ($name in @('install.ps1', 'quick-install.ps1')) {
    $script = Join-Path $Bundle $name
    $ast = Read-LauncherAst (Get-Content -Raw -LiteralPath $script)
    if (!$ast) {
        throw "$name must parse without executable requirements or a parameter block."
    }
    if ($desktop) {
        $missing = @(Get-MissingLauncherDependencies $ast)
        if ($missing.Count -ne 0) { throw "$name has unavailable dependencies. $($missing -join ' ')" }
    }
    $script
}
if ($desktop) {
    $controlAst = Read-LauncherAst 'Get-TectrunUnavailableCommand; [Tectrun.Qualification.UnavailableType]'
    $missing = @(Get-MissingLauncherDependencies $controlAst)
    if ($missing -notcontains "Unavailable command 'Get-TectrunUnavailableCommand'." -or
        $missing -notcontains "Unavailable type 'Tectrun.Qualification.UnavailableType'.") {
        throw 'The Desktop dependency check accepted an unavailable command or type.'
    }
    Write-Output 'Checked literal launcher commands and types in Windows PowerShell.'
}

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
if ($RuntimeProfileDirectory -and !$desktop) {
    New-Item -ItemType Directory -Path $RuntimeProfileDirectory | Out-Null
    foreach ($profile in Get-ChildItem -LiteralPath $profileDirectory -File -Filter '*.json') {
        if ($profile.Name -notlike 'union_*') {
            Copy-Item -LiteralPath $profile.FullName -Destination $RuntimeProfileDirectory
        }
    }
    $profileDirectory = $RuntimeProfileDirectory
    Import-Module -Name (Join-Path $analyzer.ModuleBase 'PSv7\Microsoft.PowerShell.CrossCompatibility.dll')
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
# Rule settings need a plain string without the provider metadata from Join-Path.
$settings = @{
    Rules = @{
        PSUseCompatibleSyntax = @{ Enable = $true; TargetVersions = @('5.1', '7.0') }
        PSUseCompatibleCommands = @{ Enable = $true; TargetProfiles = $targetProfiles; ProfileDirPath = "$profileDirectory" }
        PSUseCompatibleTypes = @{ Enable = $true; TargetProfiles = $targetProfiles; ProfileDirPath = "$profileDirectory" }
    }
}
foreach ($script in $launchers) {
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
if (!(Read-LauncherAst (Get-Content -Raw -LiteralPath $compatibilityControl))) {
    throw 'The Windows PowerShell compatibility control must parse.'
}
$incompatible = @(Invoke-ScriptAnalyzer -Path $compatibilityControl -Settings $settings |
    Where-Object RuleName -eq PSUseCompatibleCommands)
if ($incompatible.Count -eq 0) {
    throw 'PSScriptAnalyzer accepted a command unavailable in Windows PowerShell 5.1.'
}
