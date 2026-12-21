# SPDX-License-Identifier: AGPL-3.0-only

$cliOutput = Test-InstallerCliOutput $MyInvocation @(Get-PSCallStack).Count
try {
    if ($Help) {
        $names = @('VERSION', 'INSTALL_DIR', 'NO_MODIFY_PATH=1', 'DOWNLOAD_BASE') |
            ForEach-Object { $Product.Environment + '_' + $_ }
        Show-Message installer-help-windows $Product.Name ($names -join ', ')
        Assert-InstallerPresentation
        return
    }
    Assert-ExplicitInstallerAction $Product.Environment
    if ($Uninstall -and $ReplaceUnmanaged) { Exit-Installer replaceunmanaged-is-install-only-it-cannot }
    if ($Public) {
        Assert-PublicIntent $Product.Environment
        if ($Uninstall -or -not $PSBoundParameters.ContainsKey('Version')) {
            Exit-Installer public-install-requires-an-explicit-version-2
        }
    }
    if ($PSBoundParameters.ContainsKey('CompletionToken') -and
        (-not $Public -or $CompletionToken -cnotmatch '\A[0-9a-f]{32}\z')) {
        Exit-Installer invalid-quick-install-completion-token
    }
    if ($PSBoundParameters.ContainsKey('InstallDir') -and -not $InstallDir) {
        Exit-Installer installdir-requires-a-nonempty-absolute-directory
    }
    if ($PSBoundParameters.ContainsKey('Version') -and -not $Version) { Exit-Installer version-requires-a-nonempty-release-version }

    if ($Uninstall -and $PSBoundParameters.ContainsKey('Version')) { Exit-Installer version-is-install-only }

    if (-not $InstallDir) { $InstallDir = [Environment]::GetEnvironmentVariable($Product.Environment + '_INSTALL_DIR') }
    if (-not $Uninstall -and -not $PSBoundParameters.ContainsKey('Version')) { $Version = [Environment]::GetEnvironmentVariable($Product.Environment + '_VERSION') }
    $Version = $Version -creplace '\Av', ''
    if (-not $Uninstall -and ($PSBoundParameters.ContainsKey('Version') -or $Version) -and $Version -cne $Product.ReleaseVersion) {
        Exit-Installer this-installer-is-for-v-obtain ($Product.ReleaseVersion)
    }
    $parameters = @{
        Version = $Product.ReleaseVersion; InstallDir = $InstallDir; Product = $Product; ScriptPath = $PSCommandPath
        ModifyPath = -not ($NoModifyPath -or [Environment]::GetEnvironmentVariable($Product.Environment + '_NO_MODIFY_PATH') -eq '1')
        ReplaceUnmanaged = [bool]$ReplaceUnmanaged; Uninstall = [bool]$Uninstall; Public = [bool]$Public
    }
    Invoke-CliInstaller @parameters
    Assert-InstallerPresentation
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
    Write-InstallerFailure $_
    exit 1
}
