# SPDX-License-Identifier: AGPL-3.0-only

function Get-LatestReleaseEndpoint([string]$Repository) {
    $curl = Get-InstallerCurl
    # The options and the repository URL from the generated settings contain no spaces or quotes.
    $arguments = $curlOptions + @('--output', 'NUL', '--write-out', "%{url_effective}$latestSentinel", "$Repository/releases/latest")
    $start = [Diagnostics.ProcessStartInfo]::new($curl, ($arguments -join ' '))
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $process = [Diagnostics.Process]::Start($start)
    $reader = $null
    try {
        # The effective URL and sentinel form an ASCII protocol, independent of host decoding.
        $reader = [IO.BinaryReader]::new($process.StandardOutput.BaseStream)
        $bytes = $reader.ReadBytes($latestReplyLimit + 1)
        if ($bytes.Length -gt $latestReplyLimit -or ($bytes -lt 33).Count -or ($bytes -gt 126).Count) {
            Exit-Installer could-not-select-the-latest-stable
        }
        $process.WaitForExit()
        $endpoint = [Text.Encoding]::ASCII.GetString($bytes)
        if ($process.ExitCode -ne 0 -or -not $endpoint.EndsWith($latestSentinel, [StringComparison]::Ordinal)) {
            Exit-Installer could-not-select-the-latest-stable
        }
        return $endpoint.Substring(0, $endpoint.Length - $latestSentinel.Length)
    } finally {
        try {
            if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
        } catch [InvalidOperationException] {
            if (-not $process.HasExited) { throw }
        } finally {
            if ($reader) { $reader.Dispose() }
            $process.Dispose()
        }
    }
}

function Invoke-QuickInstall {
    $ErrorActionPreference = 'Stop'
    if ($PSVersionTable.PSEdition -eq 'Core' -and -not $IsWindows) {
        Exit-Installer quick-install-for-powershell-requires-windows
    }
    Assert-ExplicitInstallerAction $Product.Environment
    Assert-PublicIntent $Product.Environment
    $installDirectory = [Environment]::GetEnvironmentVariable($Product.Environment + '_INSTALL_DIR')
    $directoryArgument = if ($installDirectory) { ConvertTo-QuotedCommand $installDirectory }
    $noModify = [Environment]::GetEnvironmentVariable($Product.Environment + '_NO_MODIFY_PATH') -eq '1'
    $hostPath = [Diagnostics.Process]::GetCurrentProcess().MainModule.FileName
    $work = Join-Path ([IO.Path]::GetTempPath()) ('tectrun-quick-' + [guid]::NewGuid().ToString('N'))
    $saved = Join-Path $work 'install.ps1'
    $retryPrefix = '& ' + (ConvertTo-QuotedCommand $hostPath) + ' -NoProfile -File ' + (ConvertTo-QuotedCommand $saved)
    try { [void][IO.Directory]::CreateDirectory($work) }
    catch { Exit-Installer temporary-directory-native $_.Exception.Message }
    $verified = $false
    $completed = $false
    $retry = $null
    $primaryFailure = $null
    try {
        $endpoint = Get-LatestReleaseEndpoint $Product.Repository
        $pattern = '\A' + [regex]::Escape($Product.Repository) + '/releases/tag/(v' + $stable + ')\z'
        if ($endpoint -cnotmatch $pattern) { Exit-Installer unexpected-latest-release-destination-or-invalid }
        $tag = $Matches[1]
        $base = "$($Product.Repository)/releases/download/$tag"
        $manifest = Join-Path $work 'checksums'
        Get-RemoteFile "$base/install.ps1" $saved
        Get-RemoteFile "$base/$($Product.InstallerManifest)" $manifest
        Assert-ReleaseDigest 'install.ps1' $manifest $saved
        $verified = $true

        $options = @('-Public', '-Version', $tag)
        $retry = $retryPrefix + " -Public -Version $tag"
        if ($installDirectory) {
            $options += @('-InstallDir', $installDirectory)
            $retry += ' -InstallDir ' + $directoryArgument
        }
        if ($noModify) { $options += '-NoModifyPath'; $retry += ' -NoModifyPath' }
        $token = [guid]::NewGuid().ToString('N')
        $completion = Join-Path $work ("complete-" + $token)
        Show-Message quick-ready $tag
        Write-InstallerLine $retry
        # A new NoProfile process may choose a different UI culture.
        $previousLanguage = $env:TECTRUN_LANG
        try {
            $env:TECTRUN_LANG = $installerLanguage
            # Tectrun checks both the child status and its completion acknowledgement.
            Set-Variable -Name PSNativeCommandUseErrorActionPreference -Value $false -Scope Local
            & $hostPath -NoProfile -File $saved @options -CompletionToken $token
            $status = $LASTEXITCODE
        } finally { $env:TECTRUN_LANG = $previousLanguage }
        $expected = [Text.Encoding]::ASCII.GetBytes("$token $tag")
        if ($status -ne 0 -or -not [IO.File]::Exists($completion) -or
            [Convert]::ToBase64String([IO.File]::ReadAllBytes($completion)) -cne [Convert]::ToBase64String($expected)) {
            Exit-Installer installation-was-not-confirmed-child-exit $status
        }
        $completed = $true
        Assert-InstallerPresentation
    } catch {
        $primaryFailure = $_
        throw
    } finally {
        if (-not $verified -or $completed) {
            try { Remove-Item -LiteralPath $work -Recurse -Force }
            catch {
                if ($completed) {
                    $detail = (Get-Message quick-active-cleanup-incomplete $work) + "`n" + $_.Exception.Message
                    if ($primaryFailure) {
                        $detail = $primaryFailure.Exception.Message + "`n" + $detail
                        throw [InvalidOperationException]::new($detail, $primaryFailure.Exception)
                    }
                    throw [InvalidOperationException]::new($detail, $_.Exception)
                }
                Write-InstallerWarning quick-cleanup-native $work $_.Exception.Message
            }
        } else {
            if (-not $primaryFailure) { Write-InstallerWarning quick-install-unconfirmed }
            Write-InstallerWarning quick-retained $work $tag
            if ($retry) { Write-InstallerLine $retry }
        }
    }
}

$cliOutput = Test-InstallerCliOutput $quickInvocation $quickStackDepth
try {
    Invoke-QuickInstall
    Assert-InstallerPresentation
} catch {
    if ($PSCommandPath) {
        Write-InstallerFailure $_
        exit 1
    }
    throw
}
