# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

function Test-SamePath([string]$A, [string]$B) {
    $a2 = $A.TrimEnd('\', '/')
    $b2 = $B.TrimEnd('\', '/')
    return [string]::Equals($a2, $b2, [StringComparison]::OrdinalIgnoreCase)
}
function Find-MachinePathConflict([string]$MachinePath, [string]$Program) {
    $name = [IO.Path]::GetFileName($Program)
    foreach ($entry in $MachinePath.Split([char]';')) {
        if (-not $entry) { continue }
        try {
            $directory = Get-AbsoluteDirectory ([Environment]::ExpandEnvironmentVariables($entry.Trim('"')))
        } catch { continue }
        $candidate = [IO.Path]::Combine($directory, $name)
        if ([IO.File]::Exists($candidate)) {
            if (-not (Test-SamePath $candidate $Program)) { return $candidate }
            return
        }
    }
}
function Enter-PathLock {
    # A named mutex coordinates CLI installers across sessions of this user.
    # Windows requires no administrator privilege for a global mutex.
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $mutex = [Threading.Mutex]::new($false, ('Global\Tectrun.Path.' + $sid))
    try {
        try { $held = $mutex.WaitOne(0) }
        catch [Threading.AbandonedMutexException] { $held = $true }
        if (-not $held) { Exit-Installer 'Another installer is changing user PATH. Nothing was changed; run this command after it finishes.' }
        return $mutex
    } catch { $mutex.Dispose(); throw }
}

function Get-UserPath {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment')
    try {
        if (-not $key -or $key.GetValueNames() -notcontains 'Path') { return @{ Exists = $false; Value = ''; Kind = [Microsoft.Win32.RegistryValueKind]::ExpandString } }
        $kind = $key.GetValueKind('Path')
        if ($kind -ne [Microsoft.Win32.RegistryValueKind]::String -and $kind -ne [Microsoft.Win32.RegistryValueKind]::ExpandString) { Exit-Installer 'User PATH is not a string value; it was left untouched.' }
        return @{ Exists = $true; Value = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames'); Kind = $kind }
    } finally { if ($key) { $key.Close() } }
}
function Save-UserPath([hashtable]$Record) {
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
    try {
        if ($Record.Exists) { $key.SetValue('Path', $Record.Value, $Record.Kind) }
        else { $key.DeleteValue('Path', $false) }
    } finally { $key.Close() }
    # Notify Explorer directly; do not create/delete an unrelated user variable.
    try {
        if (-not ('CliInstaller.EnvironmentNotice' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
namespace CliInstaller {
public static class EnvironmentNotice {
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern IntPtr SendMessageTimeout(IntPtr h, uint m, UIntPtr w, string l, uint f, uint t, out UIntPtr r);
}
}
'@
    }
    $result = [UIntPtr]::Zero
    $sent = [CliInstaller.EnvironmentNotice]::SendMessageTimeout([IntPtr]0xffff, 0x001a, [UIntPtr]::Zero, 'Environment', 2, 1000, [ref]$result)
    if ($sent -eq [IntPtr]::Zero) { Write-Step 'Note' 'PATH was saved; Explorer notification did not complete. Open a new terminal.' }
    } catch { Write-Step 'Note' ("PATH was saved, but Explorer notification failed: " + $_.Exception.Message) }
}
function Test-PathEntry([hashtable]$Record) {
    $value = $Record.Value
    if ($Record.Kind -eq [Microsoft.Win32.RegistryValueKind]::ExpandString) {
        $value = [Environment]::ExpandEnvironmentVariables($value)
    }
    foreach ($entry in $value.Split([char]';')) { if ($entry -and (Test-SamePath $entry $InstallDir)) { return $true } }
    return $false
}
function Get-OwnedPathRemoval([string]$Entry, [bool]$WasAbsent) {
    $record = Get-UserPath
    $parts = [Collections.Generic.List[string]]::new()
    foreach ($part in $record.Value.Split([char]';')) { $parts.Add($part) }
    $index = $parts.IndexOf($Entry)
    if ($index -lt 0) { Write-Step 'Plan' "Keep user PATH. The owned entry is already absent: $Entry"; return }
    Write-Step 'Plan' "Remove the owned user PATH entry: $Entry"
    $before = $record.Clone()
    if ($parts.LastIndexOf($Entry) -ne $index) {
        Write-Step 'Note' "Duplicate user PATH entries were left unchanged: $Entry"
        return
    }
    $parts.RemoveAt($index)
    $record.Value = [string]::Join(';', $parts.ToArray())
    # An absent PATH is created as ExpandString. A later String container
    # belongs to the user's edit, even when removing our last entry empties it.
    if ($parts.Count -eq 0 -and $WasAbsent -and $record.Kind -eq [Microsoft.Win32.RegistryValueKind]::ExpandString) { $record.Exists = $false }
    return @{ Before = $before; After = $record }
}

function Test-PathRecord([hashtable]$A, [hashtable]$B) {
    return $A.Exists -eq $B.Exists -and $A.Kind -eq $B.Kind -and $A.Value -ceq $B.Value
}
