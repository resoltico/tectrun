# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

function Restore-Activation([hashtable]$Record) {
    # Inspect actual consumed sources and unique backup slots. PowerShell can
    # cancel between a completed .NET move and the next script statement.
    $failures = [Collections.Generic.List[string]]::new()
    try {
        $previous = Get-ItemOrNull $Record.PreviousState
        $next = Get-ItemOrNull $Record.NextState
        $current = Get-ItemOrNull $stateDir
        if ($previous) {
            if (-not $Record.OldReceiptHash) { throw (Get-Message unexpected-prior-state-slot ($Record.PreviousState)) }
            $prior = Read-Receipt $true $Record.PreviousState $Record.OldBinarySlot $Record.OldReceiptHash
            if (-not $prior) { throw (Get-Message prior-receipt-is-missing ($Record.PreviousState)) }
            if ($current) {
                if ($next) { throw (Get-Message both-active-and-staged-ownership-exist $stateDir ($Record.NextState)) }
                $active = Read-Receipt $true $stateDir $Record.Candidate $Record.NewReceiptHash
                if (-not $active) { throw (Get-Message activated-receipt-is-missing $stateDir) }
                Invoke-StateRemoval $stateDir $active.Legal
            }
            [IO.Directory]::Move($Record.PreviousState, $stateDir)
        } elseif (-not $next -and -not $Record.OldReceiptHash) {
            if ($current) {
                $active = Read-Receipt $true $stateDir $Record.Candidate $Record.NewReceiptHash
                if (-not $active) { throw (Get-Message activated-receipt-is-missing $stateDir) }
                Invoke-StateRemoval $stateDir $active.Legal
            }
        } elseif ($Record.OldReceiptHash) {
            $prior = Read-Receipt $true $stateDir $Record.OldBinarySlot $Record.OldReceiptHash
            if (-not $prior) { throw (Get-Message prior-ownership-cannot-be-restored-from ($Record.PreviousState)) }
        } elseif ($current) { throw (Get-Message unexpected-installer-state-appeared $stateDir) }
    } catch { $failures.Add((Get-Message ownership-restoration ($_.Exception.Message))) }
    try {
        $slot = if ($Record.OldBinarySlot) { Get-ItemOrNull $Record.OldBinarySlot } else { $null }
        $current = Get-ItemOrNull $exe
        $candidate = Get-ItemOrNull $Record.Candidate
        $restore = $true
        if ($current) {
            [void](Assert-Regular $exe)
            $digest = Get-Digest $exe
            if ($Record.HadBinary -and $digest -ceq $Record.OldBinaryHash -and ($candidate -or -not $slot -or $digest -cne $Record.NewBinaryHash)) {
                $restore = $false
            } elseif (-not $candidate -and $digest -ceq $Record.NewBinaryHash) {
                if ($Record.HadBinary) {
                    [void](Assert-Regular $Record.OldBinarySlot)
                    if ((Get-Digest $Record.OldBinarySlot) -cne $Record.OldBinaryHash) { throw (Get-Message original-executable-backup-changed ($Record.OldBinarySlot)) }
                }
                Remove-Item -LiteralPath $exe -Force
            } else { throw (Get-Message executable-changed-or-appeared-during-activation $exe) }
        }
        if ($restore -and $Record.HadBinary) {
            [void](Assert-Regular $Record.OldBinarySlot)
            if ((Get-Digest $Record.OldBinarySlot) -cne $Record.OldBinaryHash) { throw (Get-Message original-executable-backup-changed ($Record.OldBinarySlot)) }
            [IO.File]::Move($Record.OldBinarySlot, $exe)
        }
    } catch { $failures.Add((Get-Message executable-restoration ($_.Exception.Message))) }
    if ($Record.PathBefore) {
        try {
            $current = Get-UserPath
            $before = $Record.PathBefore
            $expected = $Record.PathExpected
            $unchanged = $current.Exists -eq $before.Exists -and $current.Value -ceq $before.Value -and $current.Kind -eq $before.Kind
            if (-not $unchanged) {
                $parts = [Collections.Generic.List[string]]::new()
                foreach ($part in $current.Value.Split([char]';')) { $parts.Add($part) }
                if ($parts.Contains($InstallDir)) {
                    # The original raw record, or appended concurrent content,
                    # must still follow our exact first entry. Never restore a
                    # stale PATH snapshot or remove a reordered ambiguous entry.
                    if (-not $current.Exists -or ($current.Value -cne $expected.Value -and -not $current.Value.StartsWith($expected.Value + ';', [StringComparison]::Ordinal))) { throw (Get-Message user-path-changed-ambiguously-the-planned) }
                    $parts.RemoveAt(0)
                    $current.Value = [string]::Join(';', $parts.ToArray())
                    if ($parts.Count -eq 0 -and -not $before.Exists -and $current.Kind -eq $expected.Kind) { $current.Exists = $false }
                    Save-UserPath $current
                }
            }
        } catch { $failures.Add((Get-Message path-restoration-exact-entry $InstallDir ($_.Exception.Message))) }
    }
    return [string]::Join('; ', $failures.ToArray())
}

function Invoke-RetiredRemoval([hashtable]$Receipt) {
    if ($Receipt -and $null -ne $Receipt.Retired) {
        $path = Join-Path $InstallDir $Receipt.Retired.Name
        if (Assert-Regular $path $true) {
            if ((Get-Digest $path) -cne $Receipt.Retired.Hash) { Exit-Installer retired-executable-changed-it-was-left $path }
            Remove-Item -LiteralPath $path -Force
        }
    }
}

function Invoke-ManagedUninstall([hashtable]$Receipt, [hashtable]$PathChange) {
    $hadBinary = Assert-Regular $exe $true
    if ($hadBinary) {
        # Refuse a live or inaccessible image before touching user PATH.
        $probe = [IO.File]::Open($exe, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::None)
        $probe.Dispose()
    }
    Invoke-RetiredRemoval $Receipt
    $pending = $cleanupPaths[[int]$Receipt.DirectoryCreated]
    $stage = Join-Path $InstallDir ('.' + $Product.Command + '-stage-' + [guid]::NewGuid().ToString('N'))
    [void][IO.Directory]::CreateDirectory($stage)
    $previous = Join-Path $stage 'previous.exe'
    $receiptHash = Get-Digest (Join-Path $stateDir 'receipt.json')
    $journal = Join-Path $stage 'recovery.txt'
    $committed = $false
    $pathStarted = $false
    try {
        $evidence = @{ Executable = $exe; Previous = $previous; State = $stateDir; Pending = $pending;
            ReceiptHash = $receiptHash; BinaryHash = $Receipt.BinaryHash; PathChange = $PathChange }
        [IO.File]::WriteAllText($journal, ($evidence | ConvertTo-Json -Depth 4), $utf8)
        $journalHash = Get-Digest $journal
        if ($hadBinary) { [IO.File]::Move($exe, $previous) }
        try { [IO.Directory]::Move($stateDir, $pending) }
        catch { Exit-Installer could-not-stage-the-installer-receipt $stateDir ($_.Exception.Message) }
        if ($PathChange) {
            if (-not (Test-PathRecord (Get-UserPath) $PathChange.Before)) { Exit-Installer user-path-changed-during-uninstall }
            $pathStarted = $true
            Save-UserPath $PathChange.After
        }
        $committed = $true
    } finally {
        if (-not $committed) {
            $failures = [Collections.Generic.List[string]]::new()
            if ($pathStarted) {
                try {
                    $current = Get-UserPath
                    if (Test-PathRecord $current $PathChange.After) { Save-UserPath $PathChange.Before }
                    elseif (-not (Test-PathRecord $current $PathChange.Before)) { throw (Get-Message user-path-changed-during-rollback) }
                } catch { $failures.Add($_.Exception.Message) }
            }
            try {
                if (Get-ItemOrNull $pending) {
                    [void](Read-Receipt $true $pending $previous $receiptHash)
                    [IO.Directory]::Move($pending, $stateDir)
                }
                if (Assert-Regular $previous $true) {
                    if ((Get-Digest $previous) -cne $Receipt.BinaryHash) { throw (Get-Message staged-executable-changed) }
                    [IO.File]::Move($previous, $exe)
                }
            } catch { $failures.Add($_.Exception.Message) }
            if ($failures.Count) {
                Write-InstallerWarning uninstall-rollback-incomplete $stage ($failures -join '; ')
            } else {
                try { Remove-Item -LiteralPath $stage -Recurse -Force }
                catch { Write-InstallerWarning uninstall-staging-cleanup $stage $_.Exception.Message }
            }
        }
    }
    try {
        if ($hadBinary) {
            if ((Get-Digest $previous) -cne $Receipt.BinaryHash) { Exit-Installer staged-executable-changed-preserve $stage }
            Remove-Item -LiteralPath $previous -Force
        }
        Remove-Item -LiteralPath $journal -Force
        [IO.Directory]::Delete($stage)
    } catch {
        $recovery = [ordered]@{
            Stage = $stage; Pending = $pending; ReceiptHash = $receiptHash; JournalHash = $journalHash
            BinaryHash = if ($hadBinary) { $Receipt.BinaryHash } else { '' }
        }
        $detail = (Get-Message uninstall-committed-cleanup-incomplete $exe) + "`n" +
            (Get-Message cleanup-path-detail $stage ($_.Exception.Message)) + "`n" +
            (Get-Message preserve-uninstall-stage-for-recovery)
        $failure = [InvalidOperationException]::new($detail, $_.Exception)
        $failure.Data['TectrunUninstallRecovery'] = $recovery | ConvertTo-Json -Compress
        throw $failure
    }
    Complete-UninstallCleanup $pending -KnownCommit
}
