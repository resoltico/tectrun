# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

function Get-UnmanagedRefusal([string]$Program, [string]$SavedScriptPath, [hashtable]$Options) {
    $text = Get-Message unmanaged-target $Program
    if ($Options.Uninstall) {
        $text += "`n" + (Get-Message unmanaged-uninstall)
    } else {
        $arguments = '-ReplaceUnmanaged -InstallDir ' + (ConvertTo-QuotedCommand $Options.Directory)
        $arguments += ' -Version ' + (ConvertTo-QuotedCommand $Options.Version)
        if ($Options.Public) { $arguments += ' -Public' }
        if (-not $Options.ModifyPath) { $arguments += ' -NoModifyPath' }
        if ($SavedScriptPath) {
            $shellPath = [Diagnostics.Process]::GetCurrentProcess().MainModule.FileName
            $command = '& ' + (ConvertTo-QuotedCommand $shellPath) + ' -NoProfile -File ' + (ConvertTo-QuotedCommand $SavedScriptPath)
        } else {
            $SavedScriptPath = '.\install.ps1'
            $text += "`n" + (Get-Message save-replacement-script $SavedScriptPath)
            $command = '& ' + (ConvertTo-QuotedCommand $SavedScriptPath)
        }
        $text += "`n" + (Get-Message unmanaged-replace) + "`n" + (Get-Message replacement-command)
        $text += "`n" + $command + ' ' + $arguments + "`n" + (Get-Message keep-backup)
    }
    return [InvalidOperationException]::new($text)
}

function Test-WindowsDeviceComponent([string]$Component) {
    return [regex]::IsMatch($Component, $windowsDevicePattern, 'IgnoreCase, CultureInvariant')
}

function Get-AbsoluteDirectory([string]$Directory) {
    if ($Directory -notmatch '\A[A-Za-z]:[\\/]' -or $Directory -match '[\x00-\x1f"<>|*?]' -or
        $Directory.Substring(2).Contains(':') -or $Directory -match '[. ](?:[\\/]|\z)') {
        Exit-Installer a-fully-qualified-ordinary-local-drive
    }
    # Validate components before Desktop .NET applies its own path-length limit.
    foreach ($component in $Directory.Substring(3).Split([char[]]@('\', '/'))) {
        if (Test-WindowsDeviceComponent $component) {
            Exit-Installer windows-reserved-component $component
        }
        if ($component.Length -gt 255) {
            Exit-Installer a-component-of-the-install-directory
        }
    }
    $pathLimit = Get-Message windows-path-limit
    try {
        $full = [IO.Path]::GetFullPath($Directory)
        if ($full.Length -gt ([IO.Path]::GetPathRoot($full)).Length) { $full = $full.TrimEnd('\', '/') }
    } catch {
        if ($_.Exception.GetBaseException() -is [IO.PathTooLongException]) { throw [InvalidOperationException]::new($pathLimit) }
        throw
    }
    # Desktop's directory creation can report a missing parent at its legacy limit.
    # Refuse the aggregate path before CreateDirectory can create partial parents.
    if ($PSVersionTable.PSEdition -eq 'Desktop' -and $full.Length -ge 248) { throw [InvalidOperationException]::new($pathLimit) }
    return $full
}

function Assert-OrdinaryDirectory([string]$Directory) {
    $ancestor = $Directory
    while ($ancestor) {
        $item = Get-ItemOrNull $ancestor
        if ($item -and (-not $item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint))) {
            Exit-Installer an-install-directory-ancestor-is-not $ancestor
        }
        $parent = [IO.Directory]::GetParent($ancestor)
        $ancestor = if ($parent) { $parent.FullName } else { $null }
    }
}
