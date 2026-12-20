# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

function Get-ReleaseFile([string]$Name, [string]$Destination, [string]$Base) {
    if ($Base.StartsWith('https://', [StringComparison]::OrdinalIgnoreCase)) { Get-RemoteFile "$Base/$Name" $Destination }
    else { [IO.File]::Copy((Join-Path $Base $Name), $Destination, $false) }
}
function Get-ProgramVersion([string]$Program, [string]$Command, [string]$Version) {
    $start = [Diagnostics.ProcessStartInfo]::new($Program, '--version')
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $process = [Diagnostics.Process]::Start($start)
    try {
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        $timer = [Diagnostics.Stopwatch]::StartNew()
        while (-not $process.WaitForExit(100)) {
            if ($timer.Elapsed.TotalSeconds -ge 20) { Exit-Installer 'Timed out checking the downloaded program version.' }
        }
        if (-not $stdout.Wait(1000) -or -not $stderr.Wait(1000)) { Exit-Installer 'The program did not close its version output.' }
        $output = $stdout.GetAwaiter().GetResult()
        $pattern = '\A' + [regex]::Escape($Command + ' ' + $Version) + '\r?\n\z'
        if ($process.ExitCode -ne 0 -or $output -cnotmatch $pattern) {
            $detail = $stderr.GetAwaiter().GetResult()
            if ($detail.Length -gt 4096) { $detail = $detail.Substring(0, 4096) }
            Exit-Installer "Expected the downloaded program to report $Command $Version (exit $($process.ExitCode)). $detail"
        }
    } finally {
        if (-not $process.HasExited) { $process.Kill() }
        $process.Dispose()
    }
    return $Version
}

function Receive-ReleasePayload([hashtable]$Target, [string]$TemporaryDirectory, [hashtable]$Product, [string]$Version, [bool]$Public) {
    $mirror = [Environment]::GetEnvironmentVariable($Product.Environment + '_DOWNLOAD_BASE')
    $base = "$($Product.Repository)/releases/download/v$Version"
    if ($mirror) {
        if ($Public) { Exit-Installer 'Public install refuses an ambient DOWNLOAD_BASE.' }
        if ($mirror.StartsWith('https://', [StringComparison]::OrdinalIgnoreCase)) {
            try { $mirrorUri = [uri]$mirror } catch { Exit-Installer 'DOWNLOAD_BASE is not a valid HTTPS directory URL.' }
            if ($mirrorUri.UserInfo -or $mirrorUri.Query -or $mirrorUri.Fragment -or $mirror -match '[\x00-\x20\\]') {
                Exit-Installer 'DOWNLOAD_BASE is not a valid HTTPS directory URL.'
            }
            $base = $mirrorUri.AbsoluteUri.TrimEnd('/')
        } else { $base = Get-AbsoluteDirectory $mirror }
    }
    $archive = Join-Path $TemporaryDirectory 'payload.zip'
    $checksums = Join-Path $TemporaryDirectory 'checksums'
    Get-ReleaseFile $Product.Checksums $checksums $base
    Get-ReleaseFile $Target.Asset $archive $base
    Assert-ReleaseDigest $Target.Asset $checksums $archive
    Write-Step 'Verified' "$($Target.Asset) matches the release checksums."

    $legalDirectory = Join-Path $TemporaryDirectory 'legal'
    [void][IO.Directory]::CreateDirectory($legalDirectory)
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($archive)
    try {
        $prefix = if ($Target.ArchiveRoot) { $Target.ArchiveRoot + '/' } else { '' }
        $wanted = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
        $wanted.Add($prefix + $Target.Executable, (Join-Path $TemporaryDirectory 'candidate.exe'))
        foreach ($name in $Target.LegalFiles) { $wanted.Add($prefix + $name, (Join-Path $legalDirectory $name)) }
        $selected = [Collections.Generic.Dictionary[string,object]]::new([StringComparer]::Ordinal)
        foreach ($entry in $zip.Entries) {
            $member = $entry.FullName
            if (-not $wanted.ContainsKey($member)) { continue }
            if ($selected.ContainsKey($member)) { Exit-Installer "Duplicate archive member: $member" }
            $kind = ($entry.ExternalAttributes -shr 16) -band 0xf000
            if (($kind -ne 0 -and $kind -ne 0x8000) -or ($entry.ExternalAttributes -band 0x410) -or $entry.Length -le 0) {
                Exit-Installer "Archive member is empty or nonregular: $member"
            }
            $selected.Add($member, $entry)
        }
        foreach ($member in $wanted.Keys) {
            if (-not $selected.ContainsKey($member)) { Exit-Installer "Required archive member missing: $member" }
            [IO.Compression.ZipFileExtensions]::ExtractToFile($selected[$member], $wanted[$member])
        }
    } finally { $zip.Dispose() }
}
