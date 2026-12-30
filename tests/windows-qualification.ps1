# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][ValidateSet('native', 'boot', 'nightly')][string]$Lane,
    [Parameter(Mandatory = $true)][ValidateSet('x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc')][string]$Target,
    [ValidateSet('desktop', 'lts', 'sts')][string]$Edition,
    [ValidateSet('aarch64', 'x86_64')][string]$PowerShellArch
)

$ErrorActionPreference = 'Stop'
if ($env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or !$env:RUNNER_TEMP) {
    throw 'Windows qualification requires an isolated GitHub-hosted runner.'
}

function Invoke-CheckedProgram([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Program exited $LASTEXITCODE."
    }
}

$root = Split-Path $PSScriptRoot
Set-Location -LiteralPath $root
$native = Get-ItemPropertyValue -LiteralPath 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment' `
    -Name PROCESSOR_ARCHITECTURE
$expectedNative = if ($Target -eq 'aarch64-pc-windows-msvc') { 'ARM64' } else { 'AMD64' }
if ($native -cne $expectedNative) { throw "Expected native Windows $expectedNative, got $native." }
$python = (Get-Command python -CommandType Application -TotalCount 1).Source
$pythonPlatform = Invoke-CheckedProgram $python @('-c', 'import sysconfig; print(sysconfig.get_platform())')
$pythonVersion = Invoke-CheckedProgram $python @('-c', 'import platform; print(platform.python_version())')
$expectedPython = 'win-' + $expectedNative.ToLowerInvariant()
$pinnedPython = (Get-Content -LiteralPath .python-version -Raw).Trim()
if ($pythonPlatform -cne $expectedPython -or $pythonVersion -cne $pinnedPython) {
    throw "Expected CPython $pinnedPython $expectedPython, got $pythonVersion $pythonPlatform."
}
Write-Output "Windows $native with CPython $pythonVersion ($pythonPlatform)"

Invoke-CheckedProgram cargo @('build', '--locked', '--target', $Target, '-p', 'tectrun', '-p', 'tectrun-engine')
$env:TECTRUN_TEST_BIN_DIR = Join-Path $root "target\$Target\debug"
if ($Lane -ne 'boot') {
    $faultTarget = Join-Path $env:RUNNER_TEMP 'fault-target'
    Invoke-CheckedProgram cargo @('build', '--locked', '--target', $Target, '--target-dir', $faultTarget,
        '-p', 'tectrun-engine', '--features', 'fault-injection')
    $env:TECTRUN_TEST_FAULT_ENGINE = Join-Path $faultTarget "$Target\debug\tectrun-engine.exe"
    $env:TECTRUN_TEST_DISPOSABLE_REGISTRY = '1'
}

if ($Lane -eq 'native') {
    Invoke-CheckedProgram cargo @('test', '--locked', '--target', $Target, '--workspace')
    Invoke-CheckedProgram $python @('-m', 'tests.engine_qualification', '--lane', 'e2e')
    & (Join-Path $PSScriptRoot 'windows-standard.ps1') -DisposableVm -Python $python `
        -Binaries $env:TECTRUN_TEST_BIN_DIR -SourceRevision $env:GITHUB_SHA
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & (Join-Path $PSScriptRoot 'windows-standard-cancel.ps1') -DisposableVm `
        -Binaries $env:TECTRUN_TEST_BIN_DIR -SourceRevision $env:GITHUB_SHA
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    Invoke-CheckedProgram $python @('-m', 'tests.engine_qualification', '--lane', 'model')
} elseif ($Lane -eq 'nightly') {
    $os = Get-CimInstance Win32_OperatingSystem
    $sdk = Get-ItemPropertyValue -LiteralPath 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots' `
        -Name KitsRoot10
    $sdkVersions = (Get-ChildItem -LiteralPath (Join-Path $sdk 'Lib') -Directory).Name -join ', '
    $version = Invoke-CheckedProgram rustc @('-vV')
    $sizes = Get-Item -LiteralPath @((Join-Path $env:TECTRUN_TEST_BIN_DIR 'tectrun.exe'),
        (Join-Path $env:TECTRUN_TEST_BIN_DIR 'tectrun-engine.exe')) |
        ForEach-Object { "- $($_.Name): $($_.Length) bytes" }
    @(
        '### Native Windows replay environment'
        ''
        "- OS: $($os.Caption) $($os.Version), build $($os.BuildNumber)"
        "- Native architecture: $native"
        "- Runner image: $env:ImageOS ($env:ImageVersion)"
        "- Installed Windows SDK versions: $sdkVersions"
        "- CPython: $pythonVersion ($pythonPlatform)"
        ($version | ForEach-Object { "- $_" })
        $sizes
    ) | Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY
    Invoke-CheckedProgram $python @('-m', 'tests.engine_qualification', '--lane', 'model-nightly')
} else {
    if (!$Edition -or !$PowerShellArch) { throw 'The bootstrap lane requires a PowerShell edition and architecture.' }
    $tools = Join-Path $env:RUNNER_TEMP 'tectrun-tools'
    Invoke-CheckedProgram $python @('-m', 'tests.tools', $tools, '--engine', $Edition, '--windows-arch', $PowerShellArch)
    $env:TECTRUN_TEST_MODULES = Join-Path $tools 'modules'
    Remove-Item -LiteralPath Env:\PSModulePath -ErrorAction SilentlyContinue
    $pins = Get-Content -LiteralPath tests/toolchains.json -Raw | ConvertFrom-Json
    $runtime = if ($Edition -eq 'desktop') {
        Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    } else {
        Join-Path $tools "powershell\$($pins.powershell.$Edition.version)\pwsh.exe"
    }
    $identify = @'
[ordered]@{
    Edition = $PSVersionTable.PSEdition
    Version = $PSVersionTable.PSVersion.ToString()
    Architecture = [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture.ToString()
} | ConvertTo-Json -Compress
'@
    $details = Invoke-CheckedProgram $runtime @('-NoProfile', '-NonInteractive', '-Command', $identify) | ConvertFrom-Json
    $expectedArch = if ($PowerShellArch -eq 'aarch64') { 'Arm64' } else { 'X64' }
    if ($Edition -eq 'desktop') {
        if ($details.Edition -cne 'Desktop' -or $details.Version -notmatch '^5\.1\.') {
            throw 'The selected in-box shell is not Windows PowerShell 5.1.'
        }
        if ($native -eq 'AMD64' -and $details.Architecture -cne 'X64') {
            throw 'Windows PowerShell 5.1 must be x64 on the x64 runner.'
        }
    } elseif ($details.Edition -cne 'Core' -or $details.Version -cne $pins.powershell.$Edition.version -or
        $details.Architecture -cne $expectedArch) {
        throw "The selected PowerShell failed edition, version or architecture checks: $details."
    }
    Write-Output "PowerShell $($details.Edition) $($details.Version) $($details.Architecture)"

    $fixture = Join-Path $env:RUNNER_TEMP 'bootstrap-artifacts'
    $prepare = 'import sys; from pathlib import Path; from tests.tectrun_fixture import prepare; prepare(Path(sys.argv[1]))'
    Invoke-CheckedProgram $python @('-c', $prepare, $fixture)
    $bundle = Join-Path $fixture 'bundle'
    Invoke-CheckedProgram $runtime @('-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File',
        'tests/gates/bootstrap-static.ps1', '-Bundle', $bundle,
        '-RuntimeProfileDirectory', (Join-Path $env:RUNNER_TEMP 'bootstrap-compatibility'))
    $env:TECTRUN_TEST_BOOT_PS = $runtime
    Write-Output 'Checking copyable commands against the selected PowerShell runtime.'
    $roundTrip = Invoke-CheckedProgram cargo @(
        'test', '--locked', '--target', $Target, '-p', 'tectrun-engine', '--bin', 'tectrun-engine',
        'shell::tests::powershell_round_trips_native_path_and_arguments', '--', '--ignored', '--exact',
        '--color', 'never'
    )
    $roundTrip | Write-Output
    if (($roundTrip -join "`n") -notmatch '(?m)^test result: ok\. 1 passed;') {
        throw 'Expected exactly one native PowerShell command round-trip test to pass.'
    }
    $env:TECTRUN_TEST_BOOT_PS_MODE = 'full'
    Write-Output 'Running the PowerShell launcher tests in FullLanguage mode.'
    Invoke-CheckedProgram $python @('-m', 'tests.engine_qualification', '--lane', 'boot-powershell')
    $env:TECTRUN_TEST_BOOT_PS_MODE = 'constrained'
    Write-Output 'Running the PowerShell launcher tests in ConstrainedLanguage mode.'
    Invoke-CheckedProgram $python @('-m', 'tests.engine_qualification', '--lane', 'boot-powershell')
}
