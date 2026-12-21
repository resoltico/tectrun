# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

function Get-ReleaseFile([string]$Name, [string]$Destination, [string]$Base) {
    if ($Base.StartsWith('https://', [StringComparison]::OrdinalIgnoreCase)) { Get-RemoteFile "$Base/$Name" $Destination }
    else { [IO.File]::Copy((Join-Path $Base $Name), $Destination, $false) }
}
function Read-VersionCapture([IO.Stream]$Stream, [int]$Limit) {
    $buffer = [byte[]]::new(8192)
    return @{
        Stream = $Stream; Buffer = $buffer; Sample = [byte[]]::new($Limit); Length = 0
        Read = $Stream.ReadAsync($buffer, 0, $buffer.Length)
    }
}

function Format-VersionSample([hashtable]$Capture) {
    $limit = [Math]::Min($Capture.Length, $versionDiagnosticLimit)
    $clipped = $Capture.Length -gt $limit
    $characters = [char[]]::new($limit)
    $decoder = [Text.Encoding]::UTF8.GetDecoder()
    # Omit an incomplete trailing character only when the sample was clipped.
    $count = $decoder.GetChars($Capture.Sample, 0, $limit, $characters, 0, (-not $clipped))
    $detail = [string]::new($characters, 0, $count).Replace('\', '\\').Replace('"', '\"')
    $detail = [regex]::Replace($detail, '[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]', {
        param($Match)
        '\u{0:X4}' -f [int][char]$Match.Value
    })
    if ($clipped) { return '"' + $detail + '"…' }
    return '"' + $detail + '"'
}

function Get-ProbeInputEncoding([Text.Encoding]$Encoding) {
    switch ($Encoding.CodePage) {
        65001 { [Text.UTF8Encoding]::new($false) }
        1200 { [Text.UnicodeEncoding]::new($false, $false) }
        1201 { [Text.UnicodeEncoding]::new($true, $false) }
        12000 { [Text.UTF32Encoding]::new($false, $false) }
        12001 { [Text.UTF32Encoding]::new($true, $false) }
        default { [Text.Encoding]::GetEncoding($Encoding.CodePage) }
    }
}

function Get-ProgramVersion([string]$Program, [string]$Command, [string]$Version) {
    $start = [Diagnostics.ProcessStartInfo]::new($Program, '--version')
    $start.UseShellExecute = $false
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $expected = "$Command $Version"
    $encoding = $null
    if ($start.PSObject.Properties['StandardInputEncoding']) {
        $start.StandardInputEncoding = [Text.UTF8Encoding]::new($false)
    } else {
        $encoding = [Console]::InputEncoding
    }
    $process = $null
    try {
        if ($encoding -and $encoding.GetPreamble().Length) {
            # Framework autoflushes its redirected input writer during Start.
            # Keep the code page and put back the original buffered reader.
            $reader = [Console]::In
            try {
                [Console]::InputEncoding = Get-ProbeInputEncoding $encoding
                $process = [Diagnostics.Process]::Start($start)
            } finally {
                try { [Console]::InputEncoding = $encoding }
                finally { [Console]::SetIn($reader) }
            }
        } else {
            $process = [Diagnostics.Process]::Start($start)
        }
        $process.StandardInput.Close()
        $comparisonLimit = $expected.Length + 3
        $stdout = Read-VersionCapture ($process.StandardOutput.BaseStream) ([Math]::Max($comparisonLimit, $versionDiagnosticLimit + 1))
        $stderr = Read-VersionCapture ($process.StandardError.BaseStream) ($versionDiagnosticLimit + 1)
        $timer = [Diagnostics.Stopwatch]::StartNew()
        $exitTime = $null
        do {
            $readProgress = $false
            foreach ($capture in @($stdout, $stderr)) {
                if ($null -eq $capture.Read -or -not $capture.Read.IsCompleted) { continue }
                $read = $capture.Read.GetAwaiter().GetResult()
                $readProgress = $true
                if ($read -eq 0) { $capture.Read = $null; continue }
                $length = [Math]::Min($read, $capture.Sample.Length - $capture.Length)
                [Array]::Copy($capture.Buffer, 0, $capture.Sample, $capture.Length, $length)
                $capture.Length += $length
                $capture.Read = $capture.Stream.ReadAsync($capture.Buffer, 0, $capture.Buffer.Length)
            }
            if ($process.HasExited) {
                if ($null -eq $exitTime) { $exitTime = $timer.Elapsed }
                if (($stdout.Read -or $stderr.Read) -and ($timer.Elapsed - $exitTime).TotalSeconds -ge 1) {
                    Exit-Installer the-program-did-not-close-its
                }
            } elseif ($timer.Elapsed.TotalSeconds -ge $versionProbeSeconds) {
                Exit-Installer timed-out-checking-the-downloaded-program
            }
            if (-not $readProgress -and ($stdout.Read -or $stderr.Read -or -not $process.HasExited)) {
                Start-Sleep -Milliseconds 10
            }
        } while ($stdout.Read -or $stderr.Read -or -not $process.HasExited)
        # Compare byte identities so BOMs and UTF-16 output cannot become a plausible version.
        $actual = [Convert]::ToBase64String($stdout.Sample, 0, [Math]::Min($stdout.Length, $comparisonLimit))
        $accepted = @(
            [Convert]::ToBase64String([Text.Encoding]::ASCII.GetBytes("$expected`n"))
            [Convert]::ToBase64String([Text.Encoding]::ASCII.GetBytes("$expected`r`n"))
        )
        if ($process.ExitCode -ne 0 -or $actual -cnotin $accepted) {
            $detail = 'stdout: {0}; stderr: {1}' -f (Format-VersionSample $stdout), (Format-VersionSample $stderr)
            Exit-Installer expected-the-downloaded-program-to-report-2 $Command $Version ($process.ExitCode) $detail
        }
    } finally {
        if ($process) {
            try {
                if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
            } catch [InvalidOperationException] {
                if (-not $process.HasExited) { throw }
            } finally {
                $process.StandardOutput.Dispose()
                $process.StandardError.Dispose()
                $process.Dispose()
            }
        }
    }
    return $Version
}

function Receive-ReleasePayload([hashtable]$Target, [string]$TemporaryDirectory, [hashtable]$Product, [string]$Version, [bool]$Public) {
    $mirror = [Environment]::GetEnvironmentVariable($Product.Environment + '_DOWNLOAD_BASE')
    $base = "$($Product.Repository)/releases/download/v$Version"
    if ($mirror) {
        if ($Public) { Exit-Installer public-install-refuses-an-ambient-download }
        if ($mirror.StartsWith('https://', [StringComparison]::OrdinalIgnoreCase)) {
            try { $mirrorUri = [uri]$mirror } catch { Exit-Installer download-base-is-not-a-valid }
            if ($mirrorUri.UserInfo -or $mirrorUri.Query -or $mirrorUri.Fragment -or $mirror -match '[\x00-\x20\\]') {
                Exit-Installer download-base-is-not-a-valid
            }
            $base = $mirrorUri.AbsoluteUri.TrimEnd('/')
        } else { $base = Get-AbsoluteDirectory $mirror }
    }
    $archive = Join-Path $TemporaryDirectory 'payload.zip'
    $checksums = Join-Path $TemporaryDirectory 'checksums'
    Get-ReleaseFile $Product.Checksums $checksums $base
    Get-ReleaseFile $Target.Asset $archive $base
    Assert-ReleaseDigest $Target.Asset $checksums $archive
    Show-Message matches-the-release-checksums ($Target.Asset)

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
            if ($selected.ContainsKey($member)) { Exit-Installer duplicate-archive-member $member }
            $kind = ($entry.ExternalAttributes -shr 16) -band 0xf000
            if (($kind -ne 0 -and $kind -ne 0x8000) -or ($entry.ExternalAttributes -band 0x410) -or $entry.Length -le 0) {
                Exit-Installer archive-member-is-empty-or-nonregular $member
            }
            $selected.Add($member, $entry)
        }
        foreach ($member in $wanted.Keys) {
            if (-not $selected.ContainsKey($member)) { Exit-Installer required-archive-member-missing $member }
            [IO.Compression.ZipFileExtensions]::ExtractToFile($selected[$member], $wanted[$member])
        }
    } finally { $zip.Dispose() }
}
