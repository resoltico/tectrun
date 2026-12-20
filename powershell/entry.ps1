# SPDX-License-Identifier: AGPL-3.0-only

try {
    if ($Help) {
        Write-Host "Install, update or uninstall $($Product.Name) for the current Windows user."
        Write-Host '-Version X.Y.Z  -InstallDir DIR  -NoModifyPath  -Uninstall  -ReplaceUnmanaged  -Public  -Help'
        Write-Host '-Public requires an explicit -Version and uses the tagged public release for installation.'
        $names = @('VERSION', 'INSTALL_DIR', 'NO_MODIFY_PATH=1', 'UNINSTALL=1', 'DOWNLOAD_BASE') |
            ForEach-Object { $Product.Environment + '_' + $_ }
        Write-Host ('Environment: ' + ($names -join ', '))
        return
    }
    if ($Public) {
        Assert-PublicIntent $Product.Environment
        if ($Uninstall -or -not $PSBoundParameters.ContainsKey('Version')) {
            Exit-Installer 'Public install requires an explicit version and refuses uninstall.'
        }
    }
    if ($PSBoundParameters.ContainsKey('CompletionToken') -and
        (-not $Public -or $CompletionToken -cnotmatch '\A[0-9a-f]{32}\z')) {
        Exit-Installer 'Invalid Quick Install completion token.'
    }
    if ($PSBoundParameters.ContainsKey('InstallDir') -and -not $InstallDir) {
        Exit-Installer '-InstallDir requires a nonempty absolute directory.'
    }
    if ($PSBoundParameters.ContainsKey('Version') -and -not $Version) { Exit-Installer '-Version requires a nonempty release version.' }

    if (-not $InstallDir) { $InstallDir = [Environment]::GetEnvironmentVariable($Product.Environment + '_INSTALL_DIR') }
    if (-not $PSBoundParameters.ContainsKey('Version')) { $Version = [Environment]::GetEnvironmentVariable($Product.Environment + '_VERSION') }
    $Version = $Version -creplace '\Av', ''
    $Uninstall = $Uninstall -or [Environment]::GetEnvironmentVariable($Product.Environment + '_UNINSTALL') -eq '1'
    if (-not $Uninstall -and ($PSBoundParameters.ContainsKey('Version') -or $Version) -and $Version -cne $Product.ReleaseVersion) {
        Exit-Installer "This installer is for v$($Product.ReleaseVersion). Obtain the installer from the requested release."
    }
    $parameters = @{
        Version = $Product.ReleaseVersion; InstallDir = $InstallDir; Product = $Product; ScriptPath = $PSCommandPath
        ModifyPath = -not ($NoModifyPath -or [Environment]::GetEnvironmentVariable($Product.Environment + '_NO_MODIFY_PATH') -eq '1')
        ReplaceUnmanaged = [bool]$ReplaceUnmanaged; Uninstall = [bool]$Uninstall; Public = [bool]$Public
    }
    Invoke-CliInstaller @parameters
    # A Ctrl+C under -File can return zero before this commit acknowledgement.
    # Require both this create-new acknowledgement and the child's exit code.
    if ($CompletionToken) {
        $marker = Join-Path $PSScriptRoot ("complete-" + $CompletionToken)
        $completionStream = [IO.File]::Open($marker, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
        try {
            $record = [Text.Encoding]::ASCII.GetBytes("$CompletionToken v$($parameters.Version)")
            $completionStream.Write($record, 0, $record.Length)
        } finally { $completionStream.Dispose() }
    }
} catch {
    [Console]::Error.WriteLine("Installer failed: $($_.Exception.Message)")
    if ($MyInvocation.MyCommand -is [Management.Automation.ExternalScriptInfo]) { exit 1 }
    throw
}
