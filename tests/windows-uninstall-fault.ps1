# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Installer,
    [Parameter(Mandatory)][string]$InstallDir,
    [Parameter(Mandatory)][ValidateSet('interrupt', 'rollback', 'cleanup', 'stage-cleanup', 'previous-cleanup', 'journal-cleanup')][string]$Scenario,
    [switch]$RawOutput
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
if ($Scenario -in @('cleanup', 'stage-cleanup', 'previous-cleanup', 'journal-cleanup')) {
    $cleanupBoundary = switch ($Scenario) {
        cleanup { '            Invoke-StateRemoval $Directory $verified.Legal' }
        previous-cleanup { '            Remove-Item -LiteralPath $previous -Force' }
        journal-cleanup { '        Remove-Item -LiteralPath $journal -Force' }
        stage-cleanup { '        [IO.Directory]::Delete($stage)' }
    }
    $cleanupOffset = [Array]::IndexOf($lines, $cleanupBoundary)
    if ($cleanupOffset -lt 0) { throw 'The expected post-commit uninstall cleanup boundary is missing.' }
    Set-PSBreakpoint -Script $Installer -Line ($cleanupOffset + 1) -Action {
        $boundary = $env:TECTRUN_TEST_BOUNDARY
        [IO.File]::WriteAllText($boundary, 'paused before deleting verified cleanup files')
        for ($i = 0; $i -lt 200 -and -not [IO.File]::Exists("$boundary.release"); $i++) {
            Start-Sleep -Milliseconds 100
        }
    } | Out-Null
} elseif ($Scenario -eq 'interrupt') {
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
if ($RawOutput) {
    [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
    & $Installer -Uninstall -InstallDir $InstallDir -NoModifyPath
} elseif ($Scenario -in @('cleanup', 'stage-cleanup', 'previous-cleanup', 'journal-cleanup')) {
    # Capture the installer's error record before the console wraps long paths.
    & $Installer -Uninstall -InstallDir $InstallDir -NoModifyPath 2>&1 | ForEach-Object {
        if ($_ -is [Management.Automation.ErrorRecord]) {
            $bytes = [Text.Encoding]::UTF8.GetBytes($_.Exception.Message + [Environment]::NewLine)
            [Console]::OpenStandardError().Write($bytes, 0, $bytes.Length)
        } else { $_ }
    }
} else {
    & $Installer -Uninstall -InstallDir $InstallDir -NoModifyPath
}
exit $LASTEXITCODE
