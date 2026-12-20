# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

function Get-ItemOrNull([string]$Path) {
    try { return Get-Item -LiteralPath $Path -Force }
    catch [Management.Automation.ItemNotFoundException] { return $null }
}
function Assert-Regular([string]$Path, [bool]$Missing = $false) {
    $item = Get-ItemOrNull $Path
    if (-not $item) { if ($Missing) { return $false }; Exit-Installer "Required managed file is missing: $Path" }
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { Exit-Installer "Not a regular managed file; left untouched: $Path" }
    return $true
}

function Write-Receipt([string]$Directory, [hashtable]$Receipt) {
    $receiptPath = Join-Path $Directory 'receipt.json'
    [IO.File]::WriteAllText($receiptPath, ($Receipt | ConvertTo-Json -Depth 8), $utf8)
    [IO.File]::WriteAllText((Join-Path $Directory 'receipt.sha256'), ((Get-Digest $receiptPath) + "`n"), $utf8)
}
function Read-Receipt([bool]$AllowMissing, [string]$Directory = $stateDir, [string]$Program = $exe, [string]$ExpectedHash = '', [switch]$FinishingUninstall) {
    # Recovery validates the same sealed inventory at its private staged path.
    $stateDir = $Directory
    $exe = $Program
    $bin = Get-ItemOrNull $exe
    $state = Get-ItemOrNull $stateDir
    if (-not $state -and $ExpectedHash) { Exit-Installer "Expected owned installer state is missing: $Directory. Preserve the transaction and its original executable backup for inspection." }
    if (-not $state) {
        if ($bin) {
            [void](Assert-Regular $exe)
        }
        return $null
    }
    if (-not $state.PSIsContainer -or ($state.Attributes -band [IO.FileAttributes]::ReparsePoint)) { Exit-Installer "Unmanaged installer state; left untouched: $stateDir" }
    try {
        $receiptPath = Join-Path $stateDir 'receipt.json'
        $sealPath = Join-Path $stateDir 'receipt.sha256'
        [void](Assert-Regular $receiptPath)
        [void](Assert-Regular $sealPath)
        if ($ExpectedHash -and (Get-Digest $receiptPath) -cne $ExpectedHash) { throw 'receipt differs from the verified transaction input' }
        $seal = [IO.File]::ReadAllText($sealPath)
        if ($seal -cnotmatch '\A[0-9a-f]{64}(?:\r?\n)?\z' -or (Get-Digest $receiptPath) -cne $seal.TrimEnd("`r", "`n")) { throw 'installer receipt changed or its seal is invalid' }
        $r = [IO.File]::ReadAllText($receiptPath) | ConvertFrom-Json
        if ($r.Directory -isnot [string]) { throw 'receipt has no valid install directory' }
        if (-not [string]::Equals((Get-AbsoluteDirectory $r.Directory), $InstallDir, [StringComparison]::OrdinalIgnoreCase)) { throw "receipt records a different directory: $($r.Directory). If that original ordinary directory still exists, rerun with -InstallDir $(ConvertTo-QuotedCommand $r.Directory); moved receipts and reparse aliases are not adopted" }
        if ($r.Schema -cne 'tectrun-windows-1' -or $r.Owner -cne $Product.Id -or $r.Command -cne $Product.Command -or $r.DirectoryCreated -isnot [bool] -or $r.PathWasAbsent -isnot [bool]) { throw 'invalid receipt identity or flags' }
        if ([string]$r.Version -cnotmatch ('\A' + $stable + '\z')) { throw 'invalid receipt version' }
        if ($null -ne $r.PathEntry -and ($r.PathEntry -isnot [string] -or -not (Test-SamePath $r.PathEntry $InstallDir))) { throw 'invalid owned PATH entry' }
        # Only the current file inventory is supported; receipts are never converted.
        $expected = @()
        if ([string]$r.BinaryHash -notmatch '\A[0-9a-f]{64}\z') { throw 'invalid binary digest' }
        $known = @('receipt.json', 'receipt.sha256')
        foreach ($legal in @($r.Legal)) {
            if ($legal.Name -isnot [string] -or $legal.Name -cnotmatch '\A[A-Za-z0-9_][A-Za-z0-9_.-]{0,119}\z' -or $legal.Name.EndsWith('.') -or $expected -contains $legal.Name -or [string]$legal.Hash -cnotmatch '\A[0-9a-f]{64}\z') { throw 'invalid or duplicate owned legal file' }
            $expected += $legal.Name
            $known += Join-Path 'legal' $legal.Name
        }
        if ($expected.Count -gt 16) { throw 'too many receipt-owned legal files' }
        if ($expected.Count) {
            $legalDirectory = Get-ItemOrNull (Join-Path $stateDir 'legal')
            if ($legalDirectory -and (-not $legalDirectory.PSIsContainer -or ($legalDirectory.Attributes -band [IO.FileAttributes]::ReparsePoint))) {
                throw 'the receipt legal directory is not ordinary'
            }
        }
        foreach ($item in Get-ChildItem -LiteralPath $stateDir -Force) {
            if ($item.PSIsContainer -and $item.Name -cne 'legal') { throw 'unowned state directory' }
        }
        foreach ($item in Get-ChildItem -LiteralPath $stateDir -Recurse -Force) {
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'reparse point in installer state' }
            $relative = $item.FullName.Substring($stateDir.Length + 1)
            if ($item.PSIsContainer) { if ($expected.Count -eq 0 -or $relative -cne 'legal') { throw 'unowned state directory' } }
            elseif ($known -cnotcontains $relative) { throw 'unowned file in installer state' }
        }
        if (Assert-Regular $exe $AllowMissing) { if ((Get-Digest $exe) -cne $r.BinaryHash) { throw "managed executable has changed: $exe" } }
        foreach ($legal in @($r.Legal)) {
            $path = Join-Path (Join-Path $stateDir 'legal') $legal.Name
            if (Assert-Regular $path ([bool]$FinishingUninstall)) { if ((Get-Digest $path) -cne $legal.Hash) { throw "managed legal file has changed: $path" } }
        }
        if ($null -ne $r.Retired) {
            if ([string]$r.Retired.Name -cnotmatch ('\A\.' + [regex]::Escape($Product.Command) + '-retired-[0-9a-f]{32}\.exe\z') -or [string]$r.Retired.Hash -notmatch '\A[0-9a-f]{64}\z') { throw 'invalid retired-file ownership' }
            $path = Join-Path $InstallDir $r.Retired.Name
            if (Assert-Regular $path $true) { if ((Get-Digest $path) -cne $r.Retired.Hash) { throw "retired executable has changed: $path" } }
        }
        return @{ Schema = 'tectrun-windows-1'; Owner = $r.Owner; Directory = $r.Directory; Command = $r.Command; Version = $r.Version; BinaryHash = $r.BinaryHash; Legal = @($r.Legal); DirectoryCreated = $r.DirectoryCreated; PathEntry = $r.PathEntry; PathWasAbsent = $r.PathWasAbsent; Retired = $r.Retired }
    } catch { Exit-Installer "Cannot verify installer state at $stateDir`: $($_.Exception.Message). Preserve and inspect this exact state and its files before retrying; -ReplaceUnmanaged cannot bypass managed or corrupt state." }
}
function Get-InstallationFingerprint {
    Assert-OrdinaryDirectory $InstallDir
    $directory = Get-ItemOrNull $InstallDir
    if ($directory -and (-not $directory.PSIsContainer -or ($directory.Attributes -band [IO.FileAttributes]::ReparsePoint))) { Exit-Installer "Install directory changed or is no longer an ordinary directory: $InstallDir. Nothing was replaced." }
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
            if ((Get-Digest $path) -cne $file.Hash) { Exit-Installer "Managed legal file changed; it was left untouched: $path" }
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
    if ($pending.Count -gt 1) { Exit-Installer "Conflicting uninstall cleanup directories in $InstallDir. Inspect both before retrying." }
    if ($pending.Count) {
        if (-not $Uninstall -or (Get-ItemOrNull $stateDir) -or (Get-ItemOrNull $exe)) {
            Exit-Installer "Uninstall cleanup remains at $($pending[0]). Inspect it and run -Uninstall in this directory before installing again."
        }
        return $pending[0]
    }
}

function Complete-UninstallCleanup([string]$Directory) {
    $directoryItem = Get-ItemOrNull $Directory
    if (-not $directoryItem.PSIsContainer -or ($directoryItem.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        Exit-Installer "Uninstall cleanup path is not an ordinary directory: $Directory"
    }
    $receiptPath = Join-Path $Directory 'receipt.json'
    $sealPath = Join-Path $Directory 'receipt.sha256'
    if (Get-ItemOrNull $receiptPath) {
        $verified = Read-Receipt $true $Directory -FinishingUninstall
        Invoke-StateRemoval $Directory $verified.Legal
        return
    }
    # The receipt is removed only after all hashed files. The only possible
    # remaining file is its seal, which grants no authority over other paths.
    $remaining = @(Get-ChildItem -LiteralPath $Directory -Force)
    if ($remaining.Count) {
        if ($remaining.Count -ne 1 -or $remaining[0].Name -cne 'receipt.sha256') {
            Exit-Installer "Unexpected files remain in uninstall cleanup directory: $Directory"
        }
        [void](Assert-Regular $sealPath)
        if ([IO.File]::ReadAllText($sealPath) -cnotmatch '\A[0-9a-f]{64}(?:\r?\n)?\z') {
            Exit-Installer "Invalid receipt seal in uninstall cleanup directory: $Directory"
        }
        Remove-Item -LiteralPath $sealPath -Force
    }
    Remove-Item -LiteralPath $Directory -Force
}
