# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
[CmdletBinding()]
param(
    [switch]$DisposableVm,
    [string]$SourceRevision,
    [string]$Binaries
)

$ErrorActionPreference = 'Stop'
if (-not $DisposableVm -or -not $Binaries -or $SourceRevision -cnotmatch '\A(?:[0-9a-f]{40}|[0-9a-f]{64})\z') {
    throw 'Pass -DisposableVm, the built binaries, and the full source revision.'
}

$control = Join-Path $env:ProgramData ('TectrunCancel-' + [guid]::NewGuid().ToString('N').Substring(0, 7))
[void][IO.Directory]::CreateDirectory($control)
$marker = Join-Path $control 'holder.ready'
[IO.File]::WriteAllText($marker, '')
$icacls = Join-Path $env:SystemRoot 'System32\icacls.exe'
& $icacls $marker /grant '*S-1-5-32-545:(W)' | Out-Null
if ($LASTEXITCODE) { throw 'Could not grant the fixture access to its readiness file.' }

$source = Join-Path $control 'CancellationFixture.cs'
$fixture = Join-Path $control 'CancellationFixture.exe'
@'
using System;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Threading;

public static class CancellationFixture
{
    public static void Main(string[] args)
    {
        int pid = Process.GetCurrentProcess().Id;
        if (args.Length == 2 && args[0] == "--hold")
        {
            if (!String.IsNullOrEmpty(Environment.GetEnvironmentVariable("TECTRUN_TEST_DISPOSABLE_REGISTRY")))
                throw new InvalidOperationException("The containment probe must not enable registry edits.");
            string workspace = Environment.GetEnvironmentVariable("TECTRUN_TEST_STANDARD_USER_WORKSPACE");
            string marker = Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "holder.ready");
            using (File.Open(Path.Combine(workspace, "holder.lock"), FileMode.CreateNew,
                FileAccess.ReadWrite, FileShare.None))
            {
                File.WriteAllLines(marker, new[] { args[1], pid.ToString(CultureInfo.InvariantCulture), workspace });
                Thread.Sleep(120000);
            }
            return;
        }

        var start = new ProcessStartInfo(Process.GetCurrentProcess().MainModule.FileName,
            "--hold " + pid.ToString(CultureInfo.InvariantCulture));
        start.UseShellExecute = false;
        start.CreateNoWindow = true;
        using (var child = Process.Start(start))
            child.WaitForExit();
    }
}
'@ | Set-Content -LiteralPath $source -Encoding Ascii

$compiler = Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
& $compiler /nologo /target:exe "/out:$fixture" $source
if ($LASTEXITCODE) { throw 'Could not compile the cancellation fixture.' }
$launcher = Join-Path $PSScriptRoot 'windows-standard.ps1'
$desktop = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
$arguments = '-NoProfile -ExecutionPolicy Bypass -File "' + $launcher + '" -DisposableVm -ContainmentOnly -Python "' + $fixture +
    '" -Binaries "' + (Resolve-Path -LiteralPath $Binaries).Path + '" -SourceRevision ' + $SourceRevision + ' -WorkerTimeoutSeconds 120'
$streams = @{
    RedirectStandardOutput = Join-Path $control 'supervisor.stdout.log'
    RedirectStandardError = Join-Path $control 'supervisor.stderr.log'
}
$supervisor = Start-Process -FilePath $desktop -ArgumentList $arguments -PassThru -WindowStyle Hidden @streams
$ownedWorkspace = $null
$ownedAccount = $null
try {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        $ready = @(Get-Content -LiteralPath $marker -ErrorAction SilentlyContinue)
        if ($ready.Count -eq 3) { break }
        Start-Sleep -Milliseconds 100
    } while ($clock.Elapsed.TotalSeconds -lt 60 -and -not $supervisor.HasExited)
    if ($ready.Count -ne 3) { throw "The holder did not acquire its file. See $control." }

    $parent = Get-Process -Id ([int]$ready[0])
    $holder = Get-Process -Id ([int]$ready[1])
    $workspace = $ready[2]
    $account = Split-Path $workspace -Leaf
    if ((Split-Path $workspace) -ne $env:ProgramData -or $account -cnotmatch '\ATectrunCheck-[0-9a-f]{7}\z') {
        throw "Unexpected launcher workspace $workspace."
    }
    if ($parent.Path -ne $fixture -or $holder.Path -ne $fixture) { throw 'Unexpected fixture process.' }
    $request = Get-Content -LiteralPath (Join-Path $workspace 'request.json') -Raw | ConvertFrom-Json
    $localUser = Get-LocalUser -Name $account
    if ($localUser.SID.Value -cne $request.AccountSid -or $localUser.Description -cne 'Disposable Tectrun qualification') {
        throw 'The verified holder is not using the disposable test account.'
    }
    $ownedWorkspace = $workspace
    $ownedAccount = $localUser
    $profile = Get-CimInstance -ClassName Win32_UserProfile -Filter "SID = '$($localUser.SID.Value)'"
    if ($request.LoadProfile -ne $false -or ($profile -and $profile.Loaded)) {
        throw 'The containment probe must run without loading a profile.'
    }
    $heldFile = Join-Path $workspace 'holder.lock'
    try {
        $file = [IO.File]::Open($heldFile, 'Open', 'Read', 'None')
        $file.Dispose()
        throw 'The fixture file was already unlocked.'
    } catch [IO.IOException] {
        if (($_.Exception.GetBaseException().HResult -band 0xffff) -ne 32) { throw }
    }

    # Keep handles to the verified processes across the stop to avoid PID reuse.
    $null = $parent.Handle
    $null = $holder.Handle
    Stop-Process -InputObject $supervisor -Force
    $supervisorExited = $supervisor.WaitForExit(5000)
    $parentExited = $parent.WaitForExit(5000)
    $holderExited = $holder.WaitForExit(5000)
    $holderUnlocked = $false
    if ($holderExited) {
        $file = [IO.File]::Open($heldFile, 'Open', 'Read', 'None')
        $file.Dispose()
        $holderUnlocked = $true
    }
    [pscustomobject]@{
        revision = $SourceRevision
        supervisorExited = $supervisorExited
        fixtureParentExited = $parentExited
        holderExited = $holderExited
        holderFileUnlocked = $holderUnlocked
        workspacePresent = (Test-Path -LiteralPath $workspace)
        disposableUserPresent = [bool](Get-LocalUser -Name $account -ErrorAction SilentlyContinue)
    } | ConvertTo-Json
    if (-not ($supervisorExited -and $parentExited -and $holderExited -and $holderUnlocked)) {
        throw "Abrupt supervisor exit failed to reclaim the fixture tree. See $control."
    }
} finally {
    if (-not $supervisor.HasExited) {
        Stop-Process -InputObject $supervisor -Force
        if (-not $supervisor.WaitForExit(5000)) { throw 'The cancellation supervisor did not exit.' }
    }
    foreach ($log in $streams.Values) {
        if ([IO.File]::Exists($log)) { Get-Content -LiteralPath $log | Write-Output }
    }
    if ($ownedAccount) {
        $accountProfile = Get-CimInstance -ClassName Win32_UserProfile -Filter "SID = '$($ownedAccount.SID.Value)'"
        if ($accountProfile) { $accountProfile | Remove-CimInstance }
        Remove-LocalUser -SID $ownedAccount.SID
    }
    if ($ownedWorkspace) { Remove-Item -LiteralPath $ownedWorkspace -Recurse -Force }
    Remove-Item -LiteralPath $control -Recurse -Force
}
