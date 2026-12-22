# SPDX-License-Identifier: AGPL-3.0-only

function Test-InstallerCliOutput([Management.Automation.InvocationInfo]$Invocation, [int]$StackDepth) {
    # A directly launched saved script owns its CLI pipes. A command string,
    # pasted block, or another script is a PowerShell caller with its own streams.
    return ($Host.Name -eq 'ConsoleHost' -and $StackDepth -eq 1 -and
        $Invocation.MyCommand -is [Management.Automation.ExternalScriptInfo] -and -not $Invocation.Line)
}

function Write-InstallerPipeLine([IO.Stream]$Stream, [string]$Text) {
    $bytes = [Text.Encoding]::UTF8.GetBytes($Text + [Environment]::NewLine)
    $Stream.Write($bytes, 0, $bytes.Length)
}

function Write-InstallerLine([string]$Text) {
    if ($cliOutput -and [Console]::IsOutputRedirected) {
        Write-InstallerPipeLine ([Console]::OpenStandardOutput()) $Text
    } else {
        Write-Host $Text
    }
}

function Write-InstallerFailure([Management.Automation.ErrorRecord]$Failure) {
    $recovery = $Failure.Exception.Data['TectrunUninstallRecovery']
    if ($cliOutput -and [Console]::IsErrorRedirected) {
        $errorStream = [Console]::OpenStandardError()
        Write-InstallerPipeLine $errorStream (Get-Message installer-failed $Failure.Exception.Message)
        if ($recovery) { Write-InstallerPipeLine $errorStream $recovery }
    } else {
        Write-Error -ErrorRecord $Failure -ErrorAction Continue
        # The host can decorate or repeat error text. Keep the record separate.
        if ($recovery) { Write-Host $recovery }
    }
}
