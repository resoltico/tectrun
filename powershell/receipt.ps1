# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

$utf8 = [Text.UTF8Encoding]::new($false, $true)

function Get-ItemOrNull([string]$Path) {
    try { return Get-Item -LiteralPath $Path -Force }
    catch [Management.Automation.ItemNotFoundException] { return $null }
}
function Assert-Regular([string]$Path, [bool]$Missing = $false) {
    $item = Get-ItemOrNull $Path
    if (-not $item) { if ($Missing) { return $false }; Exit-Installer required-managed-file-is-missing $Path }
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { Exit-Installer not-a-regular-managed-file-left $Path }
    return $true
}

function Write-Receipt([string]$Directory, [hashtable]$Receipt) {
    $receiptPath = Join-Path $Directory 'receipt.json'
    [IO.File]::WriteAllText($receiptPath, ($Receipt | ConvertTo-Json -Depth 8), $utf8)
    [IO.File]::WriteAllText((Join-Path $Directory 'receipt.sha256'), ((Get-Digest $receiptPath) + "`n"), $utf8)
}
function Get-ReceiptInventoryError([string]$Id, [string]$Name) {
    $message = Get-Message $Id
    if ($Name -cmatch '\A[^\p{C}\p{Zl}\p{Zp}]{1,160}\z') {
        $message += "`n" + (Get-Message unexpected-receipt-member $Name)
    }
    return $message
}
function Read-Receipt([bool]$AllowMissing, [string]$Directory = $stateDir, [string]$Program = $exe, [string]$ExpectedHash = '', [switch]$FinishingUninstall) {
    # Recovery validates the same sealed inventory at its private staged path.
    $stateDir = $Directory
    $exe = $Program
    $bin = Get-ItemOrNull $exe
    $state = Get-ItemOrNull $stateDir
    if (-not $state -and $ExpectedHash) { Exit-Installer expected-owned-installer-state-is-missing $Directory }
    if (-not $state) {
        if ($bin) {
            [void](Assert-Regular $exe)
        }
        return $null
    }
    if (-not $state.PSIsContainer -or ($state.Attributes -band [IO.FileAttributes]::ReparsePoint)) { Exit-Installer unmanaged-installer-state-left-untouched $stateDir }
    try {
        $receiptPath = Join-Path $stateDir 'receipt.json'
        $sealPath = Join-Path $stateDir 'receipt.sha256'
        [void](Assert-Regular $receiptPath)
        [void](Assert-Regular $sealPath)
        if ($ExpectedHash -and (Get-Digest $receiptPath) -cne $ExpectedHash) { throw (Get-Message receipt-differs-from-the-verified-transaction) }
        $seal = [IO.File]::ReadAllText($sealPath)
        if ($seal -cnotmatch '\A[0-9a-f]{64}(?:\r?\n)?\z' -or (Get-Digest $receiptPath) -cne $seal.TrimEnd("`r", "`n")) { throw (Get-Message installer-receipt-changed-or-its-seal) }
        $r = [IO.File]::ReadAllText($receiptPath) | ConvertFrom-Json
        if ($r.Directory -isnot [string]) { throw (Get-Message receipt-has-no-valid-install-directory) }
        $recordedDirectory = Get-AbsoluteDirectory $r.Directory
        if ($r.Schema -cne 'tectrun-windows-1' -or $r.Owner -cne $Product.Id -or $r.Command -cne $Product.Command -or $r.DirectoryCreated -isnot [bool] -or $r.PathWasAbsent -isnot [bool]) { throw (Get-Message invalid-receipt-identity-or-flags) }
        if ([string]$r.Version -cnotmatch ('\A' + $stable + '\z')) { throw (Get-Message invalid-receipt-version) }
        if ($null -ne $r.PathEntry -and ($r.PathEntry -isnot [string] -or -not (Test-SamePath $r.PathEntry $recordedDirectory))) { throw (Get-Message invalid-owned-path-entry) }
        # Only the current file inventory is supported; receipts are never converted.
        $expected = @()
        if ([string]$r.BinaryHash -notmatch '\A[0-9a-f]{64}\z') { throw (Get-Message invalid-binary-digest) }
        $known = @('receipt.json', 'receipt.sha256')
        foreach ($legal in @($r.Legal)) {
            if ($legal.Name -isnot [string] -or $legal.Name -cnotmatch '\A[A-Za-z0-9_][A-Za-z0-9_.-]{0,119}\z' -or $legal.Name.EndsWith('.') -or (Test-WindowsDeviceComponent $legal.Name) -or $expected -contains $legal.Name -or [string]$legal.Hash -cnotmatch '\A[0-9a-f]{64}\z') { throw (Get-Message invalid-or-duplicate-owned-legal-file) }
            $expected += $legal.Name
            $known += Join-Path 'legal' $legal.Name
        }
        if ($expected.Count -gt 16) { throw (Get-Message too-many-receipt-owned-legal-files) }
        foreach ($item in Get-ChildItem -LiteralPath $stateDir -Force) {
            $name = $item.Name
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
                throw (Get-ReceiptInventoryError reparse-point-in-installer-state $name)
            }
            if ($item.PSIsContainer) {
                if ($expected.Count -eq 0 -or $name -cne 'legal') {
                    throw (Get-ReceiptInventoryError unowned-state-directory $name)
                }
                foreach ($legalItem in Get-ChildItem -LiteralPath $item.FullName -Force) {
                    $relative = Join-Path 'legal' $legalItem.Name
                    if ($legalItem.Attributes -band [IO.FileAttributes]::ReparsePoint) {
                        throw (Get-ReceiptInventoryError reparse-point-in-installer-state $relative)
                    }
                    if ($legalItem.PSIsContainer) { throw (Get-ReceiptInventoryError unowned-state-directory $relative) }
                    if ($known -cnotcontains $relative) { throw (Get-ReceiptInventoryError unowned-file-in-installer-state $relative) }
                }
            } elseif ($known -cnotcontains $name) {
                throw (Get-ReceiptInventoryError unowned-file-in-installer-state $name)
            }
        }
        if (Assert-Regular $exe $AllowMissing) { if ((Get-Digest $exe) -cne $r.BinaryHash) { throw (Get-Message managed-executable-has-changed $exe) } }
        foreach ($legal in @($r.Legal)) {
            $path = Join-Path (Join-Path $stateDir 'legal') $legal.Name
            if (Assert-Regular $path ([bool]$FinishingUninstall)) { if ((Get-Digest $path) -cne $legal.Hash) { throw (Get-Message managed-legal-file-has-changed $path) } }
        }
        if ($null -ne $r.Retired) {
            if ([string]$r.Retired.Name -cnotmatch ('\A\.' + [regex]::Escape($Product.Command) + '-retired-[0-9a-f]{32}\.exe\z') -or [string]$r.Retired.Hash -notmatch '\A[0-9a-f]{64}\z') { throw (Get-Message invalid-retired-file-ownership) }
            $path = Join-Path $InstallDir $r.Retired.Name
            if (Assert-Regular $path $true) { if ((Get-Digest $path) -cne $r.Retired.Hash) { throw (Get-Message retired-executable-has-changed $path) } }
        }
        if (-not [string]::Equals($recordedDirectory, $InstallDir, [StringComparison]::OrdinalIgnoreCase)) {
            $option = '-InstallDir ' + (ConvertTo-QuotedCommand $r.Directory)
            throw ((Get-Message windows-receipt-location $r.Directory) + "`n" + $option)
        }
        return @{ Schema = 'tectrun-windows-1'; Owner = $r.Owner; Directory = $r.Directory; Command = $r.Command; Version = $r.Version; BinaryHash = $r.BinaryHash; Legal = @($r.Legal); DirectoryCreated = $r.DirectoryCreated; PathEntry = $r.PathEntry; PathWasAbsent = $r.PathWasAbsent; Retired = $r.Retired }
    } catch { Exit-Installer cannot-verify-installer-state-at-preserve $stateDir ($_.Exception.Message) }
}
function Get-InstallationFingerprint {
    Assert-OrdinaryDirectory $InstallDir
    $directory = Get-ItemOrNull $InstallDir
    if ($directory -and (-not $directory.PSIsContainer -or ($directory.Attributes -band [IO.FileAttributes]::ReparsePoint))) { Exit-Installer install-directory-changed-or-is-no $InstallDir }
    # Include payload presence and each verified state byte; staging and
    # unrelated directory contents do not become replacement authority.
    $parts = [Collections.Generic.List[string]]::new()
    if (Assert-Regular $exe $true) { $parts.Add('binary:' + (Get-Digest $exe)) }
    else { $parts.Add('binary:absent') }
    $state = Get-ItemOrNull $stateDir
    if ($state) {
        foreach ($file in @(Get-ChildItem -LiteralPath $stateDir -Recurse -Force | Where-Object { -not $_.PSIsContainer } | Sort-Object FullName)) {
            $parts.Add($file.FullName.Substring($stateDir.Length) + ':' + (Get-Digest $file.FullName))
        }
    } else { $parts.Add('state:absent') }
    return [string]::Join("`n", $parts.ToArray())
}
function Invoke-StateRemoval([string]$Directory, [object[]]$Legal) {
    foreach ($file in $Legal) {
        $path = Join-Path (Join-Path $Directory 'legal') $file.Name
        if (Assert-Regular $path $true) {
            if ((Get-Digest $path) -cne $file.Hash) { Exit-Installer managed-legal-file-changed-it-was $path }
            Remove-Item -LiteralPath $path -Force
        }
    }
    $legalDir = Join-Path $Directory 'legal'
    if (Test-Path -LiteralPath $legalDir) { Remove-Item -LiteralPath $legalDir -Force }
    Remove-Item -LiteralPath (Join-Path $Directory 'receipt.json') -Force
    Remove-Item -LiteralPath (Join-Path $Directory 'receipt.sha256') -Force
    Remove-Item -LiteralPath $Directory -Force
}
function Get-UninstallCleanup {
    $pending = @($cleanupPaths | Where-Object { Get-ItemOrNull $_ })
    if ($pending.Count -gt 1) { Exit-Installer conflicting-uninstall-cleanup-directories-in-inspect $InstallDir }
    if ($pending.Count) {
        if (-not $Uninstall -or (Get-ItemOrNull $stateDir) -or (Get-ItemOrNull $exe)) {
            Exit-Installer uninstall-cleanup-remains-at-inspect-it ($pending[0])
        }
        return $pending[0]
    }
}

function Complete-UninstallCleanup([string]$Directory, [switch]$KnownCommit) {
    $cleanupVerified = [bool]$KnownCommit
    try {
        $directoryItem = Get-ItemOrNull $Directory
        if (-not $directoryItem.PSIsContainer -or ($directoryItem.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            Exit-Installer uninstall-cleanup-path-is-not-an $Directory
        }
        $receiptPath = Join-Path $Directory 'receipt.json'
        $sealPath = Join-Path $Directory 'receipt.sha256'
        if (Get-ItemOrNull $receiptPath) {
            $verified = Read-Receipt $true $Directory -FinishingUninstall
            $cleanupVerified = $true
            Invoke-StateRemoval $Directory $verified.Legal
            return
        }
        # The receipt is removed only after all hashed files. The only possible
        # remaining file is its seal, which grants no authority over other paths.
        $remaining = @(Get-ChildItem -LiteralPath $Directory -Force)
        if ($remaining.Count) {
            if ($remaining.Count -ne 1 -or $remaining[0].Name -cne 'receipt.sha256') {
                Exit-Installer unexpected-files-remain-in-uninstall-cleanup $Directory
            }
            [void](Assert-Regular $sealPath)
            if ([IO.File]::ReadAllText($sealPath) -cnotmatch '\A[0-9a-f]{64}(?:\r?\n)?\z') {
                Exit-Installer invalid-receipt-seal-in-uninstall-cleanup $Directory
            }
            $cleanupVerified = $true
            Remove-Item -LiteralPath $sealPath -Force
        }
        $cleanupVerified = $true
        Remove-Item -LiteralPath $Directory -Force
    } catch {
        if (-not $cleanupVerified) { throw }
        $detail = (Get-Message uninstall-committed-cleanup-incomplete $exe) + "`n" +
            (Get-Message cleanup-path-detail $Directory ($_.Exception.Message))
        throw [InvalidOperationException]::new($detail, $_.Exception)
    }
}
