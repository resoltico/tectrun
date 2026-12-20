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
            if (-not $Record.OldReceiptHash) { throw "Unexpected prior state slot: $($Record.PreviousState)" }
            $prior = Read-Receipt $true $Record.PreviousState $Record.OldBinarySlot $Record.OldReceiptHash
            if (-not $prior) { throw "Prior receipt is missing: $($Record.PreviousState)" }
            if ($current) {
                if ($next) { throw "Both active and staged ownership exist: $stateDir and $($Record.NextState)" }
                $active = Read-Receipt $true $stateDir $Record.Candidate $Record.NewReceiptHash
                if (-not $active) { throw "Activated receipt is missing: $stateDir" }
                Invoke-StateRemoval $stateDir $active.Legal
            }
            [IO.Directory]::Move($Record.PreviousState, $stateDir)
        } elseif (-not $next -and -not $Record.OldReceiptHash) {
            if ($current) {
                $active = Read-Receipt $true $stateDir $Record.Candidate $Record.NewReceiptHash
                if (-not $active) { throw "Activated receipt is missing: $stateDir" }
                Invoke-StateRemoval $stateDir $active.Legal
            }
        } elseif ($Record.OldReceiptHash) {
            $prior = Read-Receipt $true $stateDir $Record.OldBinarySlot $Record.OldReceiptHash
            if (-not $prior) { throw "Prior ownership cannot be restored from $($Record.PreviousState)" }
        } elseif ($current) { throw "Unexpected installer state appeared: $stateDir" }
    } catch { $failures.Add("Ownership restoration: $($_.Exception.Message)") }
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
                    if ((Get-Digest $Record.OldBinarySlot) -cne $Record.OldBinaryHash) { throw "Original executable backup changed: $($Record.OldBinarySlot)" }
                }
                Remove-Item -LiteralPath $exe -Force
            } else { throw "Executable changed or appeared during activation; preserved: $exe" }
        }
        if ($restore -and $Record.HadBinary) {
            [void](Assert-Regular $Record.OldBinarySlot)
            if ((Get-Digest $Record.OldBinarySlot) -cne $Record.OldBinaryHash) { throw "Original executable backup changed: $($Record.OldBinarySlot)" }
            [IO.File]::Move($Record.OldBinarySlot, $exe)
        }
    } catch { $failures.Add("Executable restoration: $($_.Exception.Message)") }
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
                    if (-not $current.Exists -or ($current.Value -cne $expected.Value -and -not $current.Value.StartsWith($expected.Value + ';', [StringComparison]::Ordinal))) { throw 'User PATH changed ambiguously; the planned entry was retained for inspection' }
                    $parts.RemoveAt(0)
                    $current.Value = [string]::Join(';', $parts.ToArray())
                    if ($parts.Count -eq 0 -and -not $before.Exists -and $current.Kind -eq $expected.Kind) { $current.Exists = $false }
                    Save-UserPath $current
                }
            }
        } catch { $failures.Add("PATH restoration (exact entry $InstallDir): $($_.Exception.Message)") }
    }
    return [string]::Join('; ', $failures.ToArray())
}

function Invoke-RetiredRemoval([hashtable]$Receipt) {
    if ($Receipt -and $null -ne $Receipt.Retired) {
        $path = Join-Path $InstallDir $Receipt.Retired.Name
        if (Assert-Regular $path $true) {
            if ((Get-Digest $path) -cne $Receipt.Retired.Hash) { Exit-Installer "Retired executable changed; it was left untouched: $path" }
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
        if ($hadBinary) { [IO.File]::Move($exe, $previous) }
        try { [IO.Directory]::Move($stateDir, $pending) }
        catch { Exit-Installer "Could not stage the installer receipt for uninstall at $stateDir. $($_.Exception.Message)" }
        if ($PathChange) {
            if (-not (Test-PathRecord (Get-UserPath) $PathChange.Before)) { Exit-Installer 'User PATH changed during uninstall.' }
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
                    elseif (-not (Test-PathRecord $current $PathChange.Before)) { throw 'User PATH changed during rollback.' }
                } catch { $failures.Add($_.Exception.Message) }
            }
            try {
                if (Get-ItemOrNull $pending) {
                    [void](Read-Receipt $true $pending $previous $receiptHash)
                    [IO.Directory]::Move($pending, $stateDir)
                }
                if (Assert-Regular $previous $true) {
                    if ((Get-Digest $previous) -cne $Receipt.BinaryHash) { throw 'Staged executable changed.' }
                    [IO.File]::Move($previous, $exe)
                }
            } catch { $failures.Add($_.Exception.Message) }
            if ($failures.Count) {
                Write-Warning ("Rollback incomplete. Preserve {0}. {1}" -f $stage, ($failures -join '; '))
            } else {
                try { Remove-Item -LiteralPath $stage -Recurse -Force }
                catch { Write-Warning ("Could not clean uninstall staging in {0}: {1}" -f $stage, $_.Exception.Message) }
            }
        }
    }
    if ($hadBinary) {
        if ((Get-Digest $previous) -cne $Receipt.BinaryHash) { Exit-Installer "Staged executable changed. Preserve $stage." }
        Remove-Item -LiteralPath $previous -Force
    }
    Remove-Item -LiteralPath $journal -Force
    [IO.Directory]::Delete($stage)
    Complete-UninstallCleanup $pending
}
