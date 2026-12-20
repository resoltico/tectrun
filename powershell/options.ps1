# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

function Write-Step([string]$Label, [string]$Text) { Write-Host ('  {0,-11} {1}' -f $Label, $Text) }
function Get-UnmanagedRefusal([string]$Program, [string]$SavedScriptPath, [hashtable]$Options) {
    $text = "Existing executable has no installer receipt: $Program`nThis installer has no record of managing that file. No program or PATH entry was changed."
    if ($Options.Uninstall) {
        $text += "`nUse the method that installed this executable to remove it. If its origin is unknown, preserve it and inspect this exact file before removing anything."
    } else {
        $arguments = '-ReplaceUnmanaged -InstallDir ' + (ConvertTo-QuotedCommand $Options.Directory)
        $arguments += ' -Version ' + (ConvertTo-QuotedCommand $Options.Version)
        if ($Options.Public) { $arguments += ' -Public' }
        if (-not $Options.ModifyPath) { $arguments += ' -NoModifyPath' }
        $text += "`nTo preserve the existing executable in a recovery backup and replace it with $($Options.Name), run:"
        if ($SavedScriptPath) {
            $shellPath = [Diagnostics.Process]::GetCurrentProcess().MainModule.FileName
            $text += "`n  & " + (ConvertTo-QuotedCommand $shellPath) + ' -NoProfile -File ' + (ConvertTo-QuotedCommand $SavedScriptPath) + ' ' + $arguments
        } else {
            $text += "`nSave and review this installer as a .ps1 file first, then run that saved file with these options:`n  " + $arguments
        }
        $text += "`nThe installer prints the backup location. Keep it until you have verified the replacement. To keep this executable, choose another install directory and use the new program's full path."
    }
    $failure = [InvalidOperationException]::new($text)
    return $failure
}

function Get-AbsoluteDirectory([string]$Directory) {
    if ($Directory -notmatch '\A[A-Za-z]:[\\/]' -or $Directory -match '[\x00-\x1f"<>|*?]' -or
        $Directory.Substring(2).Contains(':') -or $Directory -match '[. ](?:[\\/]|\z)') {
        Exit-Installer 'A fully qualified ordinary local drive path is required.'
    }
    # Validate components before Desktop .NET applies its own path-length limit.
    foreach ($component in $Directory.Substring(3).Split([char[]]@('\', '/'))) {
        if ($component.Length -gt 255) {
            Exit-Installer 'A component of the install directory exceeds the Windows local filesystem limit of 255 characters.'
        }
    }
    $pathLimit = 'The install directory exceeds this Windows host path limit. Choose a shorter directory.'
    try {
        $full = [IO.Path]::GetFullPath($Directory)
        if ($full.Length -gt ([IO.Path]::GetPathRoot($full)).Length) { $full = $full.TrimEnd('\', '/') }
    } catch {
        if ($_.Exception.GetBaseException() -is [IO.PathTooLongException]) { Exit-Installer $pathLimit }
        throw
    }
    # Desktop's directory creation can report a missing parent at its legacy limit.
    # Refuse the aggregate path before CreateDirectory can create partial parents.
    if ($PSVersionTable.PSEdition -eq 'Desktop' -and $full.Length -ge 248) { Exit-Installer $pathLimit }
    return $full
}

function Assert-OrdinaryDirectory([string]$Directory) {
    $ancestor = $Directory
    while ($ancestor) {
        $item = Get-ItemOrNull $ancestor
        if ($item -and (-not $item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint))) {
            Exit-Installer "An install directory ancestor is not an ordinary directory: $ancestor"
        }
        $parent = [IO.Directory]::GetParent($ancestor)
        $ancestor = if ($parent) { $parent.FullName } else { $null }
    }
}
