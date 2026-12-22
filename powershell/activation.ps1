# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

function Invoke-CliInstaller {
    param([string]$Version, [string]$InstallDir, [bool]$ModifyPath, [bool]$Uninstall,
          [bool]$ReplaceUnmanaged, [hashtable]$Product, [string]$ScriptPath, [bool]$Public)
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'

    if ($PSVersionTable.PSEdition -eq 'Core' -and -not $IsWindows) { Exit-Installer this-installer-is-for-windows-use }
    if (-not $InstallDir) { $InstallDir = Join-Path $env:LOCALAPPDATA ('Programs\' + $Product.WindowsFolder) }
    $InstallDir = Get-AbsoluteDirectory $InstallDir
    $pathRoot = [IO.Path]::GetPathRoot($InstallDir)
    if ($InstallDir -eq $pathRoot) { Exit-Installer choose-a-user-install-directory-below-2 }
    Assert-OrdinaryDirectory $InstallDir
    $pathOptOut = -not $ModifyPath
    if ($ModifyPath -and ($InstallDir.Contains(';') -or $InstallDir.Contains('%'))) {
        Show-Message this-directory-contains-a-path-delimiter
        $ModifyPath = $false
    }
    $exe = Join-Path $InstallDir ($Product.Command + '.exe')
    $stateDir = Join-Path $InstallDir ('.' + $Product.Command + '-install')
    $lockPath = Join-Path $InstallDir ('.' + $Product.Command + '-install.lock')
    $cleanupPaths = @("$stateDir-removing", "$stateDir-removing-created")
    $existingDir = Get-ItemOrNull $InstallDir
    if ($existingDir -and (-not $existingDir.PSIsContainer -or ($existingDir.Attributes -band [IO.FileAttributes]::ReparsePoint))) { Exit-Installer the-install-directory-is-not-an $InstallDir }
    if ($Uninstall -and -not $existingDir) { Show-Message is-not-installed-there-nothing-was ($Product.Name); return }
    # Inspect known local conflicts without creating a lock or doing network work.
    if (Get-ItemOrNull $lockPath) { Exit-Installer installer-lock-exists-at-nothing-was $lockPath }
    if ($existingDir) {
        foreach ($oldStage in @(Get-ChildItem -LiteralPath $InstallDir -Force -Filter ('.' + $Product.Command + '-stage-*'))) {
            Exit-Installer incomplete-earlier-transaction-evidence-remains-at ($oldStage.FullName)
        }
    }
    if ($ModifyPath) {
        $preflightPathMutex = Enter-PathLock
        $preflightPathMutex.ReleaseMutex(); $preflightPathMutex.Dispose()
    }
    $pendingCleanup = Get-UninstallCleanup
    $receipt = Read-Receipt $true
    $preflight = Get-InstallationFingerprint
    $unmanaged = -not $receipt -and $null -ne (Get-ItemOrNull $exe)
    if ($unmanaged -and ($Uninstall -or -not $ReplaceUnmanaged)) {
        $refusal = @{ Uninstall = $Uninstall; Name = $Product.Name; Version = $Version;
            Public = $Public; ModifyPath = $ModifyPath; Directory = $InstallDir }
        throw (Get-UnmanagedRefusal $exe $ScriptPath $refusal)
    }
    if ($unmanaged -and -not [IO.Directory]::GetParent($InstallDir)) { Exit-Installer cannot-preserve-a-recovery-backup-outside $InstallDir }
    if ($unmanaged) { Show-Message only-will-be-replaced-after-verification $exe $InstallDir }
    $created = -not $existingDir
    $lock = $null
    $tmp = $null
    $stage = $null
    $activation = $null
    $preserveStage = $false
    $pathMutex = $null
    $operationFailed = $false
    $uninstallCommitted = $false
    $uninstallResult = $null
    try {
        if (-not $Uninstall) {
            $native = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment').PROCESSOR_ARCHITECTURE
            $arch = switch ($native) { AMD64 { 'x86_64' } ARM64 { 'aarch64' } }
            if (-not $arch -or -not $Product.Targets.ContainsKey($arch)) { Exit-Installer no-windows-release-target-for $native }
            $target = $Product.Targets[$arch]
            $tmp = Join-Path ([IO.Path]::GetTempPath()) ('tectrun-' + [guid]::NewGuid().ToString('N'))
            [void][IO.Directory]::CreateDirectory($tmp)
            Receive-ReleasePayload $target $tmp $Product $Version $Public
            $newVersion = Get-ProgramVersion (Join-Path $tmp 'candidate.exe') $Product.Command $Version
            Show-Message runs-on-this-system ($Product.Command) $newVersion
        }
        Assert-OrdinaryDirectory $InstallDir
        if ($created) { [void][IO.Directory]::CreateDirectory($InstallDir) }
        try { $lock = [IO.File]::Open($lockPath, [IO.FileMode]::CreateNew, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None) }
        catch { Exit-Installer another-installer-may-be-using-or $InstallDir $lockPath }
        if ((Get-UninstallCleanup) -cne $pendingCleanup) { Exit-Installer uninstall-cleanup-changed-after-preflight-retry $InstallDir }
        $receipt = Read-Receipt $true
        if ((Get-InstallationFingerprint) -cne $preflight) { Exit-Installer installation-changed-after-preflight-at-or $exe $stateDir }
        if ($Uninstall) {
            if ($pendingCleanup) {
                Complete-UninstallCleanup $pendingCleanup
                $uninstallCommitted = $true
                $created = $pendingCleanup -ceq $cleanupPaths[1]
                $uninstallResult = 'finished-uninstall-cleanup-in'
                return
            }
            if (-not $receipt) {
                $uninstallResult = 'is-not-managed-here-nothing-was'
                return
            }
            Show-Message uninstall-at ($Product.Name) ($receipt.Version) $exe
            if ($ModifyPath -and $receipt.PathEntry) { $pathMutex = Enter-PathLock }
            # Determine sharing while ownership is intact; only validated owned
            # entries may be excluded. PATH failure must leave a retryable install.
            $owned = @($exe, $stateDir, $lockPath)
            if ($receipt.Retired) { $owned += Join-Path $InstallDir $receipt.Retired.Name }
            $others = @(Get-ChildItem -LiteralPath $InstallDir -Force | Where-Object { $owned -notcontains $_.FullName })
            $pathChange = $null
            $leavePath = -not $ModifyPath -or $others.Count -gt 0
            if ($pathOptOut) { Show-Message leave-user-path-by-request }
            elseif ($ModifyPath -and $others.Count -gt 0) { Show-Message leave-user-path-for-shared-directory }
            if ($receipt.PathEntry -and -not $leavePath) {
                $pathChange = Get-OwnedPathRemoval $receipt.PathEntry $receipt.PathWasAbsent
            }
            Invoke-ManagedUninstall $receipt $pathChange
            $uninstallCommitted = $true
            $created = $receipt.DirectoryCreated
            if ($leavePath) {
                if ($receipt.PathEntry) { Show-Message recorded-user-path-entry ($receipt.PathEntry) }
                else { Show-Message no-recorded-path-edit }
            }
            if ($receipt.PathEntry -and -not $pathChange) { Show-Message retained-path-after-uninstall }
            $uninstallResult = 'has-been-uninstalled'
            return
        }
        $stage = Join-Path $InstallDir ('.' + $Product.Command + '-stage-' + [guid]::NewGuid().ToString('N'))
        [void][IO.Directory]::CreateDirectory($stage)
        $nextState = Join-Path $stage 'state'
        [void][IO.Directory]::CreateDirectory($nextState)
        $candidate = Join-Path $stage ($Product.Command + '.exe')
        [IO.File]::Copy((Join-Path $tmp 'candidate.exe'), $candidate)
        if ($target.LegalFiles.Count) {
            $legalDirectory = Join-Path $nextState 'legal'
            [void][IO.Directory]::CreateDirectory($legalDirectory)
            foreach ($name in $target.LegalFiles) {
                [IO.File]::Copy((Join-Path (Join-Path $tmp 'legal') $name), (Join-Path $legalDirectory $name))
            }
        }
        # Downloads/probing can take time; validate the state used for mutation.
        $receipt = Read-Receipt $true
        if ((Get-InstallationFingerprint) -cne $preflight) { Exit-Installer installation-changed-after-preflight-at-or $exe $stateDir }
        if ($unmanaged) { Show-Message plan-replace $Product.Name $newVersion $exe }
        elseif ($receipt) {
            if ($receipt.Version -ceq $newVersion) { Show-Message plan-reinstall $Product.Name $newVersion $exe }
            else { Show-Message plan-version-change $Product.Name ($receipt.Version) $newVersion $exe }
        }
        else { Show-Message plan-install $Product.Name $newVersion $exe }
        Invoke-RetiredRemoval $receipt
        $newReceipt = @{ Schema = 'tectrun-windows-1'; Owner = $Product.Id; Directory = $InstallDir; Command = $Product.Command; Version = $newVersion; BinaryHash = Get-Digest $candidate; Legal = @(); DirectoryCreated = $created; PathEntry = $null; PathWasAbsent = $false; Retired = $null }
        if ($receipt) { $newReceipt.DirectoryCreated = $receipt.DirectoryCreated; $newReceipt.PathEntry = $receipt.PathEntry; $newReceipt.PathWasAbsent = $receipt.PathWasAbsent }
        foreach ($name in $target.LegalFiles) { $newReceipt.Legal += @{ Name = $name; Hash = Get-Digest (Join-Path (Join-Path $nextState 'legal') $name) } }
        $retired = $null
        $hadBinary = $null -ne (Get-ItemOrNull $exe)
        if ($receipt -and $hadBinary) {
            $retired = Join-Path $InstallDir ('.' + $Product.Command + '-retired-' + [guid]::NewGuid().ToString('N') + '.exe')
            $newReceipt.Retired = @{ Name = [IO.Path]::GetFileName($retired); Hash = $receipt.BinaryHash }
        }
        $backupPath = if ($unmanaged) { Join-Path ([IO.Directory]::GetParent($InstallDir).FullName) ('.' + $Product.Command + '-unmanaged-' + [guid]::NewGuid().ToString('N') + '.exe') } else { $retired }
        try {
            $pathBefore = $null; $pathExpected = $null
            if ($ModifyPath) {
                $pathMutex = Enter-PathLock
                $pathRecord = Get-UserPath
                if (-not $newReceipt.PathEntry -and -not (Test-PathEntry $pathRecord)) {
                    $pathBefore = $pathRecord.Clone()
                    $newReceipt.PathEntry = $InstallDir
                    $newReceipt.PathWasAbsent = -not $pathRecord.Exists
                    $pathRecord.Value = if ($pathRecord.Exists) { $InstallDir + ';' + $pathRecord.Value } else { $InstallDir }
                    $pathRecord.Exists = $true
                    $pathExpected = $pathRecord
                }
            }
            $receipt = Read-Receipt $true
            if ((Get-InstallationFingerprint) -cne $preflight) { Exit-Installer installation-changed-after-preflight-at-or $exe $stateDir }
            Write-Receipt $nextState $newReceipt
            $prepared = @{
                PreviousState = Join-Path $stage 'previous-state'; NextState = $nextState; Candidate = $candidate
                OldReceiptHash = if ($receipt) { Get-Digest (Join-Path $stateDir 'receipt.json') } else { '' }
                NewReceiptHash = Get-Digest (Join-Path $nextState 'receipt.json')
                HadBinary = $hadBinary; OldBinarySlot = if ($hadBinary) { $backupPath } else { Join-Path $stage 'prior-payload-absent' }
                OldBinaryHash = if ($hadBinary) { Get-Digest $exe } else { '' }; NewBinaryHash = $newReceipt.BinaryHash
                PathBefore = $pathBefore; PathExpected = $pathExpected; Committed = $false; Failure = ''
            }
            $recovery = (Get-Message activation-recovery-record $exe $backupPath ($prepared.PreviousState) $nextState $candidate ($newReceipt.PathEntry)) + "`n" + ($prepared | ConvertTo-Json -Depth 8)
            [IO.File]::WriteAllText((Join-Path $stage 'recovery.txt'), $recovery, $utf8)
            if ($pathExpected) { Show-Message add-to-user-path $InstallDir }
            else { Show-Message keep-the-existing-user-path }
            if ($unmanaged) { Show-Message planned-original-executable-backup-it-will $backupPath }
            $activation = $prepared
            if ($pathExpected) {
                if (-not (Test-PathRecord (Get-UserPath) $pathBefore)) { Exit-Installer user-path-changed-before-activation }
                Save-UserPath $pathExpected
            }
            $receipt = Read-Receipt $true
            if ((Get-InstallationFingerprint) -cne $preflight) { Exit-Installer installation-changed-after-preflight-at-or $exe $stateDir }
            if ($receipt) {
                if ($hadBinary) { [IO.File]::Move($exe, $retired) }
                [IO.Directory]::Move($stateDir, $activation.PreviousState)
            }
            if ($unmanaged) { [IO.File]::Move($exe, $backupPath) }
            [IO.Directory]::Move($nextState, $stateDir)
            [IO.File]::Move($candidate, $exe)
            [void](Read-Receipt $false $stateDir $exe $activation.NewReceiptHash)
            $activation.Committed = $true
        } catch {
            if ($activation) { $activation.Failure = $_.Exception.Message }
            throw
        }
        $retiredFailure = $null
        if ($retired) {
            try { Invoke-RetiredRemoval $newReceipt }
            catch { $retiredFailure = Get-Message cleanup-path-detail $retired ($_.Exception.Message) }
        }
        if ($receipt) {
            try { Invoke-StateRemoval $activation.PreviousState $receipt.Legal }
            catch {
                $preserveStage = $true
                $detail = Get-Message cleanup-path-detail ($activation.PreviousState) ($_.Exception.Message)
                if ($retiredFailure) { $detail = "$retiredFailure`n$detail" }
                throw [InvalidOperationException]::new($detail, $_.Exception)
            }
        }
        if ($retiredFailure) { throw [InvalidOperationException]::new($retiredFailure) }
        if ($unmanaged) { Show-Message original-unmanaged-executable-retained-at-uninstall $backupPath $exe }
        if ($ModifyPath) {
            $onSessionPath = @($env:Path.Split([char]';') | Where-Object { $_ -and (Test-SamePath $_ $InstallDir) }).Count -gt 0
            if (-not $onSessionPath) { $env:Path = $InstallDir + ';' + $env:Path }
            if ($pathExpected) { Show-Message open-a-new-terminal-to-use }
        } else { Show-Message user-path-left-unchanged }
        $exeName = $Product.Command + '.exe'
        $found = Microsoft.PowerShell.Core\Get-Command -Name $exeName -CommandType Application -ListImported -TotalCount 1 -ErrorAction SilentlyContinue
        if ($found -and -not (Test-SamePath $found.Path $exe)) {
            Show-Message the-installer-session-finds-another ${exeName} ($found.Path)
        }
        try {
            $machineConflict = Find-MachinePathConflict ([Environment]::GetEnvironmentVariable('Path', 'Machine')) $exe
            if ($machineConflict) { Show-Message a-new-windows-session-can-find $machineConflict }
        } catch { Show-Message could-not-check-the-machine-path ($_.Exception.Message) }
    } catch {
        $operationFailed = $true
        if ($activation -and $activation.Committed) {
            $detail = (Get-Message install-active-cleanup-incomplete $exe) + "`n" + $_.Exception.Message
            throw [InvalidOperationException]::new($detail, $_.Exception)
        }
        throw
    } finally {
        $restoreFailure = ''
        if ($activation -and -not $activation.Committed) {
            $preserveStage = $true
            $restoreFailure = Restore-Activation $activation
            if (-not $restoreFailure) { $preserveStage = $false }
            else {
                $detail = "`n" + (Get-Message activation-restoration-incomplete $restoreFailure $stage)
                try { [IO.File]::AppendAllText((Join-Path $stage 'recovery.txt'), $detail, $utf8) }
                catch { Show-Message could-not-update-recovery-txt-preserve $stage }
            }
        }
        $cleanupFailures = [Collections.Generic.List[string]]::new()
        if ($pathMutex) {
            try { $pathMutex.ReleaseMutex(); $pathMutex.Dispose() }
            catch { $cleanupFailures.Add($_.Exception.Message) }
        }
        try { if ($stage -and -not $preserveStage -and (Test-Path -LiteralPath $stage)) { Remove-Item -LiteralPath $stage -Recurse -Force } }
        catch { $cleanupFailures.Add((Get-Message cleanup-path-detail $stage ($_.Exception.Message))) }
        try { if ($tmp -and (Test-Path -LiteralPath $tmp)) { Remove-Item -LiteralPath $tmp -Recurse -Force } }
        catch { $cleanupFailures.Add((Get-Message cleanup-path-detail $tmp ($_.Exception.Message))) }
        try { if ($lock) { $lock.Dispose(); Remove-Item -LiteralPath $lockPath -Force } }
        catch { $cleanupFailures.Add((Get-Message cleanup-path-detail $lockPath ($_.Exception.Message))) }
        try { if ($created -and $InstallDir -cne $pathRoot -and (Test-Path -LiteralPath $InstallDir) -and @(Get-ChildItem -LiteralPath $InstallDir -Force).Count -eq 0) { Remove-Item -LiteralPath $InstallDir -Force } }
        catch { $cleanupFailures.Add((Get-Message cleanup-path-detail $InstallDir ($_.Exception.Message))) }
        if ($cleanupFailures.Count) {
            $cleanupMessage = Get-Message cleanup-failed ($cleanupFailures -join '; ')
            if ($operationFailed -or $restoreFailure) { Write-InstallerLine $cleanupMessage }
            else {
                if ($uninstallCommitted) {
                    $cleanupMessage = (Get-Message uninstall-committed-cleanup-incomplete $exe) + "`n" + $cleanupMessage
                } elseif ($activation -and $activation.Committed) {
                    $cleanupMessage = (Get-Message install-active-cleanup-incomplete $exe) + "`n" + $cleanupMessage
                }
                throw [InvalidOperationException]::new($cleanupMessage)
            }
        }
        if ($activation -and -not $activation.Committed -and $activation.Failure) {
            if ($restoreFailure) { Exit-Installer activation-failed-restoration-is-incomplete-preserve ($activation.Failure) $restoreFailure $stage }
            Exit-Installer activation-failed-this-transaction-s-changes ($activation.Failure)
        }
        if ($uninstallResult) {
            $subject = if ($uninstallResult -eq 'finished-uninstall-cleanup-in') { $InstallDir } else { $Product.Name }
            Show-Message $uninstallResult $subject
        }
    }
    if (-not $receipt) { Show-Message windows-installed $Product.Name $newVersion $exe }
    elseif ($receipt.Version -ceq $newVersion) { Show-Message windows-reinstalled $Product.Name $newVersion $exe }
    else { Show-Message version-changed $Product.Name ($receipt.Version) $newVersion $exe }
    Show-Message save-offline-installer install.ps1 "v$newVersion" "$($Product.Repository)/releases/tag/v$newVersion"
    Write-InstallerLine ('& .\install.ps1 -Uninstall -InstallDir ' + (ConvertTo-QuotedCommand $InstallDir))
}
