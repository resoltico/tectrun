# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Installer,
    [Parameter(Mandatory)][string]$InstallDir,
    [Parameter(Mandatory)][ValidateSet('interrupt', 'rollback')][string]$Scenario
)

$ErrorActionPreference = 'Stop'
# Breakpoints observe the original generated artifact without modifying it.
# The receipt move follows the executable move and precedes PATH changes.
$lines = [IO.File]::ReadAllLines($Installer)
$receiptBoundary = '        try { [IO.Directory]::Move($stateDir, $pending) }'
$offset = [Array]::IndexOf($lines, $receiptBoundary)
if ($offset -lt 0 -or $lines[$offset + 2] -cne '        if ($PathChange) {') {
    throw 'The expected uninstall transaction boundary is missing.'
}
if ($Scenario -eq 'interrupt') {
    Set-PSBreakpoint -Script $Installer -Line ($offset + 3) -Action {
        [IO.File]::WriteAllText($env:TECTRUN_TEST_BOUNDARY, 'paused after the executable and receipt moves')
        Start-Sleep -Seconds 30
    } | Out-Null
} else {
    Set-PSBreakpoint -Script $Installer -Line ($offset + 1) -Action {
        $path = $env:TECTRUN_TEST_FOREIGN_BINARY
        $stream = [IO.File]::Open($path, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write)
        try {
            $bytes = [Text.Encoding]::ASCII.GetBytes('unrelated executable arrived')
            $stream.Write($bytes, 0, $bytes.Length)
        } finally { $stream.Dispose() }
        [IO.File]::WriteAllText($env:TECTRUN_TEST_BOUNDARY, 'created a concurrent file before the denied receipt move')
    } | Out-Null
}
& $Installer -Uninstall -InstallDir $InstallDir -NoModifyPath
exit $LASTEXITCODE
