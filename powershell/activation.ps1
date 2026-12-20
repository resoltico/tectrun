# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

function Invoke-CliInstaller {
    param([string]$Version, [string]$InstallDir, [bool]$ModifyPath, [bool]$Uninstall,
          [bool]$ReplaceUnmanaged, [hashtable]$Product, [string]$ScriptPath, [bool]$Public)
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'

    if ($Uninstall -and $ReplaceUnmanaged) { Exit-Installer '-ReplaceUnmanaged is install-only; it cannot authorize uninstall.' }
    if ($PSVersionTable.PSEdition -eq 'Core' -and -not $IsWindows) { Exit-Installer 'This installer is for Windows; use install.sh on macOS or Linux.' }
    if (-not $InstallDir) { $InstallDir = Join-Path $env:LOCALAPPDATA ('Programs\' + $Product.WindowsFolder) }
    $InstallDir = Get-AbsoluteDirectory $InstallDir
    $pathRoot = [IO.Path]::GetPathRoot($InstallDir)
    if ($InstallDir -eq $pathRoot) { Exit-Installer 'Choose a user install directory below the drive root.' }
    Assert-OrdinaryDirectory $InstallDir
    if ($ModifyPath -and ($InstallDir.Contains(';') -or $InstallDir.Contains('%'))) {
        Write-Step 'Note' 'This directory contains a PATH delimiter or expansion character. PATH was left unchanged.'
        $ModifyPath = $false
    }
    $exe = Join-Path $InstallDir ($Product.Command + '.exe')
    $stateDir = Join-Path $InstallDir ('.' + $Product.Command + '-install')
    $lockPath = Join-Path $InstallDir ('.' + $Product.Command + '-install.lock')
    $cleanupPaths = @("$stateDir-removing", "$stateDir-removing-created")
    $existingDir = Get-ItemOrNull $InstallDir
    if ($existingDir -and (-not $existingDir.PSIsContainer -or ($existingDir.Attributes -band [IO.FileAttributes]::ReparsePoint))) { Exit-Installer "The install directory is not an ordinary directory: $InstallDir" }
    if ($Uninstall -and -not $existingDir) { Write-Host "$($Product.Name) is not installed there. Nothing was changed."; return }
    # Inspect known local conflicts without creating a lock or doing network work.
    if (Get-ItemOrNull $lockPath) { Exit-Installer "Installer lock exists at $lockPath. Nothing was changed. Wait for its owner, or inspect the exact lock after confirming no installer is running." }
    if ($existingDir) {
        foreach ($oldStage in @(Get-ChildItem -LiteralPath $InstallDir -Force -Filter ('.' + $Product.Command + '-stage-*'))) {
            Exit-Installer "Incomplete earlier transaction evidence remains at $($oldStage.FullName). Nothing was changed. Preserve that directory and inspect recovery.txt, previous-state and any reported executable recovery paths before retrying."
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
    if ($unmanaged -and -not [IO.Directory]::GetParent($InstallDir)) { Exit-Installer "Cannot preserve a recovery backup outside the filesystem-root install directory $InstallDir. Nothing was changed. Preserve the unowned executable manually before choosing a non-root directory." }
    if ($unmanaged) { Write-Step 'Replace' "Only $exe will be replaced after verification; its original bytes will be retained outside $InstallDir. Existing PATH entries and directory ownership will not be adopted." }
    $created = -not $existingDir
    $lock = $null
    $tmp = $null
    $stage = $null
    $activation = $null
    $preserveStage = $false
    $pathMutex = $null
    $operationFailed = $false
    try {
        if (-not $Uninstall) {
            $native = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment').PROCESSOR_ARCHITECTURE
            $arch = switch ($native) { AMD64 { 'x86_64' } ARM64 { 'aarch64' } }
            if (-not $arch -or -not $Product.Targets.ContainsKey($arch)) { Exit-Installer "No Windows release target for $native." }
            $target = $Product.Targets[$arch]
            $tmp = Join-Path ([IO.Path]::GetTempPath()) ('tectrun-' + [guid]::NewGuid().ToString('N'))
            [void][IO.Directory]::CreateDirectory($tmp)
            Receive-ReleasePayload $target $tmp $Product $Version $Public
            $newVersion = Get-ProgramVersion (Join-Path $tmp 'candidate.exe') $Product.Command $Version
            Write-Step 'Tested' "$($Product.Command) $newVersion runs on this system."
        }
        Assert-OrdinaryDirectory $InstallDir
        if ($created) { [void][IO.Directory]::CreateDirectory($InstallDir) }
        try { $lock = [IO.File]::Open($lockPath, [IO.FileMode]::CreateNew, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None) }
        catch { Exit-Installer "Another installer may be using $InstallDir, or its lock remains after interruption. Nothing was changed. Close it or inspect $lockPath before retrying." }
        if ((Get-UninstallCleanup) -cne $pendingCleanup) { Exit-Installer "Uninstall cleanup changed after preflight. Retry in $InstallDir." }
        $receipt = Read-Receipt $true
        if ((Get-InstallationFingerprint) -cne $preflight) { Exit-Installer "Installation changed after preflight at $exe or $stateDir. Nothing was replaced or removed; inspect the current files and rerun." }
        if ($Uninstall) {
            if ($pendingCleanup) {
                Complete-UninstallCleanup $pendingCleanup
                $created = $pendingCleanup -ceq $cleanupPaths[1]
                Write-Host "Finished uninstall cleanup in $InstallDir."
                return
            }
            if (-not $receipt) { Write-Host "$($Product.Name) is not managed here. Nothing was changed."; return }
            Write-Step 'Plan' "Uninstall $($Product.Name) $($receipt.Version) at $exe."
            if ($ModifyPath -and $receipt.PathEntry) { $pathMutex = Enter-PathLock }
            # Determine sharing while ownership is intact; only validated owned
            # entries may be excluded. PATH failure must leave a retryable install.
            $owned = @($exe, $stateDir, $lockPath)
            if ($receipt.Retired) { $owned += Join-Path $InstallDir $receipt.Retired.Name }
            $others = @(Get-ChildItem -LiteralPath $InstallDir -Force | Where-Object { $owned -notcontains $_.FullName })
            $pathChange = $null
            if ($receipt.PathEntry) {
                if (-not $ModifyPath -or $others.Count -gt 0) {
                    Write-Step 'Plan' "Keep the owned user PATH entry: $($receipt.PathEntry). Remove it manually when no longer needed."
                } else {
                    $pathChange = Get-OwnedPathRemoval $receipt.PathEntry $receipt.PathWasAbsent
                }
            }
            Invoke-ManagedUninstall $receipt $pathChange
            $created = $receipt.DirectoryCreated
            Write-Host "$($Product.Name) has been uninstalled."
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
        if ((Get-InstallationFingerprint) -cne $preflight) { Exit-Installer "Installation changed after preflight at $exe or $stateDir. Nothing was replaced or removed; inspect the current files and rerun." }
        $installAction = if ($unmanaged) { 'Replace with' } elseif ($receipt) { 'Update to' } else { 'Install' }
        Write-Step 'Plan' "$installAction $($Product.Name) $newVersion at $exe."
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
            if ((Get-InstallationFingerprint) -cne $preflight) { Exit-Installer "Installation changed after preflight at $exe or $stateDir. Nothing was replaced or removed; inspect the current files and rerun." }
            Write-Receipt $nextState $newReceipt
            $prepared = @{
                PreviousState = Join-Path $stage 'previous-state'; NextState = $nextState; Candidate = $candidate
                OldReceiptHash = if ($receipt) { Get-Digest (Join-Path $stateDir 'receipt.json') } else { '' }
                NewReceiptHash = Get-Digest (Join-Path $nextState 'receipt.json')
                HadBinary = $hadBinary; OldBinarySlot = if ($hadBinary) { $backupPath } else { Join-Path $stage 'prior-payload-absent' }
                OldBinaryHash = if ($hadBinary) { Get-Digest $exe } else { '' }; NewBinaryHash = $newReceipt.BinaryHash
                PathBefore = $pathBefore; PathExpected = $pathExpected; Committed = $false; Failure = ''
            }
            $recovery = "Activation pending for $exe. Preserve this transaction if interruption or restoration fails. Original executable recovery: $backupPath. Prior ownership recovery: $($prepared.PreviousState). New ownership: $nextState. New executable: $candidate. Exact planned PATH entry: $($newReceipt.PathEntry). No whole PATH value will be restored. Transaction facts:`n" + ($prepared | ConvertTo-Json -Depth 8)
            [IO.File]::WriteAllText((Join-Path $stage 'recovery.txt'), $recovery, $utf8)
            if ($pathExpected) { Write-Step 'Plan' "Add to user PATH: $InstallDir" }
            else { Write-Step 'Plan' 'Keep the existing user PATH.' }
            if ($unmanaged) { Write-Step 'Recovery' "Planned original executable backup: $backupPath. It will be retained there after successful replacement." }
            $activation = $prepared
            if ($pathExpected) {
                if (-not (Test-PathRecord (Get-UserPath) $pathBefore)) { Exit-Installer 'User PATH changed before activation.' }
                Save-UserPath $pathExpected
            }
            $receipt = Read-Receipt $true
            if ((Get-InstallationFingerprint) -cne $preflight) { Exit-Installer "Installation changed after preflight at $exe or $stateDir. Nothing was replaced or removed; inspect the current files and rerun." }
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
        if ($retired) {
            try { Invoke-RetiredRemoval $newReceipt }
            catch { Write-Step 'Note' ("The prior executable remains recorded because cleanup failed: " + $_.Exception.Message) }
        }
        if ($receipt) {
            try { Invoke-StateRemoval $activation.PreviousState $receipt.Legal }
            catch { $preserveStage = $true; Exit-Installer "The new version is active, but previous installer state could not be removed at $($activation.PreviousState): $($_.Exception.Message)" }
        }
        if ($unmanaged) { Write-Step 'Recovery' "Original unmanaged executable retained at $backupPath. Uninstall will not remove it. To recover it, first uninstall the new managed executable, then move this exact backup to $exe." }
        if ($ModifyPath) {
            $onSessionPath = @($env:Path.Split([char]';') | Where-Object { $_ -and (Test-SamePath $_ $InstallDir) }).Count -gt 0
            if (-not $onSessionPath) { $env:Path = $InstallDir + ';' + $env:Path }
            Write-Step 'PATH' 'Open a new terminal to use the saved user PATH.'
        } else { Write-Step 'PATH' 'Left unchanged.' }
        $exeName = $Product.Command + '.exe'
        $found = Microsoft.PowerShell.Core\Get-Command -Name $exeName -CommandType Application -ListImported -TotalCount 1 -ErrorAction SilentlyContinue
        if ($found -and -not (Test-SamePath $found.Path $exe)) {
            Write-Step 'PATH' "The installer session finds another ${exeName}: $($found.Path)"
        }
        try {
            $machineConflict = Find-MachinePathConflict ([Environment]::GetEnvironmentVariable('Path', 'Machine')) $exe
            if ($machineConflict) { Write-Step 'PATH' "A new Windows session can find this machine PATH copy first: $machineConflict" }
        } catch { Write-Step 'Note' "Could not check the machine PATH: $($_.Exception.Message)" }
        $verb = if (-not $receipt) { 'installed' } elseif ($receipt.Version -ceq $newVersion) { 'reinstalled' } else { 'updated from ' + $receipt.Version }
        Write-Host "$($Product.Name) $newVersion is $verb in $InstallDir."
        Write-Host ('  Get started: & ' + (ConvertTo-QuotedCommand $exe) + ' --help')
        Write-Host '  Save this reviewed installer as install.ps1 and reuse it to uninstall:'
        Write-Host ('      & .\install.ps1 -Uninstall -InstallDir ' + (ConvertTo-QuotedCommand $InstallDir))
    } catch {
        $operationFailed = $true
        throw
    } finally {
        $restoreFailure = ''
        if ($activation -and -not $activation.Committed) {
            $preserveStage = $true
            $restoreFailure = Restore-Activation $activation
            if (-not $restoreFailure) { $preserveStage = $false }
            else {
                $detail = "`nRestoration is incomplete: $restoreFailure. Preserve transaction evidence at $stage and the exact recovery paths above."
                try { [IO.File]::AppendAllText((Join-Path $stage 'recovery.txt'), $detail, $utf8) }
                catch { Write-Step 'Note' "Could not update recovery.txt; preserve transaction evidence at $stage." }
            }
        }
        $cleanupFailures = [Collections.Generic.List[string]]::new()
        if ($pathMutex) {
            try { $pathMutex.ReleaseMutex(); $pathMutex.Dispose() }
            catch { $cleanupFailures.Add($_.Exception.Message) }
        }
        try { if ($stage -and -not $preserveStage -and (Test-Path -LiteralPath $stage)) { Remove-Item -LiteralPath $stage -Recurse -Force } }
        catch { $cleanupFailures.Add($_.Exception.Message) }
        try { if ($tmp -and (Test-Path -LiteralPath $tmp)) { Remove-Item -LiteralPath $tmp -Recurse -Force } }
        catch { $cleanupFailures.Add($_.Exception.Message) }
        try { if ($lock) { $lock.Dispose(); Remove-Item -LiteralPath $lockPath -Force } }
        catch { $cleanupFailures.Add($_.Exception.Message) }
        try { if ($created -and $InstallDir -cne $pathRoot -and (Test-Path -LiteralPath $InstallDir) -and @(Get-ChildItem -LiteralPath $InstallDir -Force).Count -eq 0) { Remove-Item -LiteralPath $InstallDir -Force } }
        catch { $cleanupFailures.Add($_.Exception.Message) }
        if ($cleanupFailures.Count) {
            $cleanupMessage = 'Cleanup failed: ' + ($cleanupFailures -join '; ')
            if ($operationFailed -or $restoreFailure) { Write-Step 'Note' $cleanupMessage }
            else { Exit-Installer $cleanupMessage }
        }
        if ($activation -and -not $activation.Committed -and $activation.Failure) {
            if ($restoreFailure) { Exit-Installer "Activation failed: $($activation.Failure). Restoration is incomplete: $restoreFailure. Preserve transaction evidence at $stage." }
            Exit-Installer "Activation failed; this transaction's changes were rolled back: $($activation.Failure)"
        }
    }
}
