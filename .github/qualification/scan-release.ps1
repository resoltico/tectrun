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
foreach ($prefix in @('tectrun-engine', 'tectrun')) {
    $name = "$prefix-$Version-windows-$Architecture.exe"
    $candidate = Join-Path $Directory $name
    $before = (Get-FileHash -Algorithm SHA256 -LiteralPath $candidate).Hash
    & $scanner -Scan -ScanType 3 -File $candidate -DisableRemediation
    if ($LASTEXITCODE -ne 0) {
        throw "Microsoft Defender rejected $name or could not complete its scan (exit $LASTEXITCODE)."
    }
    $after = (Get-FileHash -Algorithm SHA256 -LiteralPath $candidate).Hash
    if ($after -cne $before) {
        throw "Release candidate $name changed during its scan."
    }
}
