# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

param(
    [Parameter(Mandatory)][string]$Directory,
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][ValidateSet('x86_64', 'aarch64')][string]$Architecture
)

$ErrorActionPreference = 'Stop'
$status = Get-MpComputerStatus
if (-not $status.AMServiceEnabled -or -not $status.AntivirusEnabled) {
    throw 'Microsoft Defender Antivirus is unavailable. The release is blocked.'
}
$platforms = Join-Path $env:ProgramData 'Microsoft/Windows Defender/Platform'
$platform = if (Test-Path -LiteralPath $platforms -PathType Container) {
    Get-ChildItem -LiteralPath $platforms -Directory |
        Where-Object { $_.Name -match '^\d+\.\d+\.\d+\.\d+(-\d+)?$' } |
        Sort-Object -Descending { [version]($_.Name.Split('-')[0]) } |
        Select-Object -First 1
}
$scanner = if ($null -ne $platform) {
    Join-Path $platform.FullName 'MpCmdRun.exe'
} else {
    Join-Path $env:ProgramFiles 'Windows Defender/MpCmdRun.exe'
}
if (-not (Test-Path -LiteralPath $scanner -PathType Leaf)) {
    throw 'The Microsoft Defender command-line scanner is missing.'
}
try {
    Update-MpSignature
} catch {
    Write-Warning $_.Exception.Message
    Write-Output 'Trying the direct Microsoft Defender signature update source.'
    & $scanner -SignatureUpdate -MMPC
    if ($LASTEXITCODE -ne 0) {
        throw "Microsoft Defender direct signature update failed (exit $LASTEXITCODE)."
    }
}
$status = Get-MpComputerStatus
$scannerVersion = (Get-Item -LiteralPath $scanner).VersionInfo.FileVersion
$summary = "Defender product $($status.AMProductVersion), engine $($status.AMEngineVersion), signatures $($status.AntivirusSignatureVersion), scanner $scannerVersion."
Write-Output $summary
if ($env:GITHUB_STEP_SUMMARY) { Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value $summary }
foreach ($prefix in @('tectrun-engine', 'tectrun')) {
    $name = "$prefix-$Version-windows-$Architecture.exe"
    $candidate = Join-Path $Directory $name
    $before = (Get-FileHash -Algorithm SHA256 -LiteralPath $candidate).Hash
    $start = [DateTime]::UtcNow.ToString('o', [Globalization.CultureInfo]::InvariantCulture)
    & $scanner -Scan -ScanType 3 -File $candidate -DisableRemediation
    $scanExit = $LASTEXITCODE
    $finished = [DateTime]::UtcNow.ToString('o', [Globalization.CultureInfo]::InvariantCulture)
    $after = if (Test-Path -LiteralPath $candidate -PathType Leaf) {
        (Get-FileHash -Algorithm SHA256 -LiteralPath $candidate).Hash
    } else { 'missing' }
    $receipt = "$name SHA-256 $before, scanned from $start to $finished, Defender exit $scanExit, resulting SHA-256 $after."
    Write-Output $receipt
    if ($env:GITHUB_STEP_SUMMARY) { Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value $receipt }
    if ($scanExit -ne 0) {
        throw "Microsoft Defender rejected $name or could not complete its scan (exit $scanExit)."
    }
    if ($after -cne $before) {
        throw "Release candidate $name changed during its scan."
    }
}
