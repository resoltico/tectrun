# SPDX-License-Identifier: AGPL-3.0-only

$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSEdition -eq 'Core' -and -not $IsWindows) {
    Exit-Installer 'Quick Install for PowerShell requires Windows.'
}
Assert-PublicIntent $Product.Environment
$work = Join-Path ([IO.Path]::GetTempPath()) ('tectrun-quick-' + [guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($work)
$saved = Join-Path $work 'install.ps1'
$verified = $false
$completed = $false
$retry = $null
try {
    $endpoint = Get-RemoteFile "$($Product.Repository)/releases/latest" -SelectRelease
    $pattern = '\A' + [regex]::Escape($Product.Repository) + '/releases/tag/(v' + $stable + ')\z'
    if ($endpoint -cnotmatch $pattern) { Exit-Installer 'Unexpected latest-release destination or invalid tag.' }
    $tag = $Matches[1]
    $base = "$($Product.Repository)/releases/download/$tag"
    $manifest = Join-Path $work 'checksums'
    Get-RemoteFile "$base/install.ps1" $saved
    Get-RemoteFile "$base/$($Product.InstallerManifest)" $manifest
    Assert-ReleaseDigest 'install.ps1' $manifest $saved
    $verified = $true

    $installDirectory = [Environment]::GetEnvironmentVariable($Product.Environment + '_INSTALL_DIR')
    $noModify = [Environment]::GetEnvironmentVariable($Product.Environment + '_NO_MODIFY_PATH') -eq '1'
    $hostPath = [Diagnostics.Process]::GetCurrentProcess().MainModule.FileName
    $options = @('-Public', '-Version', $tag)
    $retry = '& ' + (ConvertTo-QuotedCommand $hostPath) + ' -NoProfile -File ' + (ConvertTo-QuotedCommand $saved) + " -Public -Version $tag"
    if ($installDirectory) {
        $options += @('-InstallDir', $installDirectory)
        $retry += ' -InstallDir ' + (ConvertTo-QuotedCommand $installDirectory)
    }
    if ($noModify) { $options += '-NoModifyPath'; $retry += ' -NoModifyPath' }
    $token = [guid]::NewGuid().ToString('N')
    $completion = Join-Path $work ("complete-" + $token)
    Write-Host "Saved verified $tag installer. If interrupted, retry with:"
    Write-Host $retry
    & $hostPath -NoProfile -File $saved @options -CompletionToken $token
    $status = $LASTEXITCODE
    if ($status -ne 0 -or -not [IO.File]::Exists($completion) -or
        [IO.File]::ReadAllText($completion) -cne "$token $tag") {
        Exit-Installer "Installation was not confirmed (child exit $status)."
    }
    $completed = $true
} finally {
    if (-not $verified -or $completed) {
        try { Remove-Item -LiteralPath $work -Recurse -Force }
        catch { Write-Warning ("Could not clean Quick Install files in {0}: {1}" -f $work, $_.Exception.Message) }
    } else {
        Write-Warning "Verified installer retained in $work."
        if ($retry) { Write-Host $retry }
    }
}
