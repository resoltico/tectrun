# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

[CmdletBinding()]
param(
    [string]$Python,
    [string]$Binaries,
    [string]$SourceRevision,
    [switch]$DisposableVm,
    [switch]$ContainmentOnly,
    [ValidateRange(1, 900)][int]$WorkerTimeoutSeconds = 600,
    [string]$Worker
)

$ErrorActionPreference = 'Stop'
if ($Worker) {
    $request = Get-Content -LiteralPath $Worker -Raw -Encoding UTF8 | ConvertFrom-Json
    $work = Split-Path $Worker
    $env:TECTRUN_TEST_STANDARD_USER_WORKSPACE = $work
    $env:TECTRUN_TEST_BIN_DIR = $request.Binaries
    $temp = $null
    $state = 1
    try {
        $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
        $principal = [Security.Principal.WindowsPrincipal]::new($identity)
        $sid = $identity.User.Value
        if ($sid -cne $request.AccountSid -or $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
            throw 'The worker did not run under the disposable non-administrator identity.'
        }
        # A service-started account may lack a profile temp directory. Keep any
        # private files where their owner can remove them before the worker exits.
        $temp = (New-Item -Path (Join-Path $work 'worker-temp') -ItemType Directory).FullName
        $env:TEMP = $temp
        $env:TMP = $temp
        $env:TECTRUN_TEST_DISPOSABLE_REGISTRY = $null
        if ($request.LoadProfile) {
            $hive = [Microsoft.Win32.Registry]::Users.OpenSubKey($sid)
            if (!$hive) { throw 'The disposable account registry hive was not loaded.' }
            $hive.Dispose()
            $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
            if (!$key) { throw 'The disposable account Environment key is unavailable.' }
            try {
                $probe = 'TectrunCheck-' + [guid]::NewGuid().ToString('N')
                $key.SetValue($probe, 'worker')
                try {
                    if ($key.GetValue($probe) -cne 'worker') { throw 'The disposable registry probe could not be read.' }
                } finally { $key.DeleteValue($probe, $false) }
            } finally { $key.Dispose() }
            $env:TECTRUN_TEST_DISPOSABLE_REGISTRY = '1'
        }
        $env:TECTRUN_TEST_STANDARD_USER_SID = $sid
        $streams = @{
            RedirectStandardOutput = Join-Path $work 'stdout.txt'
            RedirectStandardError = Join-Path $work 'stderr.txt'
        }
        $process = Start-Process -FilePath $request.Python -WorkingDirectory $request.Repo `
            -ArgumentList '-m tests.engine_qualification --lane windows-standard' -PassThru -Wait -NoNewWindow @streams
        if ($process.ExitCode -ne 0) {
            throw "Standard-user qualification failed (Python exit $($process.ExitCode))."
        }
        $state = 0
    } catch {
        Set-Content -LiteralPath (Join-Path $work 'worker-error.txt') -Value $_.Exception.ToString()
        throw
    } finally {
        try {
            if ($temp -and [IO.Directory]::Exists($temp)) {
                Remove-Item -LiteralPath $temp -Recurse -Force
            }
        } catch {
            $state = 1
            Add-Content -LiteralPath (Join-Path $work 'worker-error.txt') -Value $_.Exception.ToString()
        } finally { Set-Content -LiteralPath (Join-Path $work 'result') -Value $state }
    }
    exit $state
}

if (!$DisposableVm -or !$Python -or !$Binaries -or
    $SourceRevision -cnotmatch '\A(?:[0-9a-f]{40}|[0-9a-f]{64})\z') {
    throw 'Pass -DisposableVm, the Python path, built binaries, and the full source revision.'
}
$binarySource = (Resolve-Path -LiteralPath $Binaries).Path
$user = 'TectrunCheck-' + [guid]::NewGuid().ToString('N').Substring(0, 7)
$work = Join-Path $env:ProgramData $user
$repo = Join-Path $work 'repo'
$account = $null
$failure = $null
$password = [Security.SecureString]::new()
$null = New-Item -Path $work -ItemType Directory
try {
    $null = New-Item -Path $repo -ItemType Directory
    $localBinaries = Join-Path $repo 'binaries'
    $null = New-Item -Path $localBinaries -ItemType Directory
    $source = Split-Path $PSScriptRoot
    foreach ($item in @('.python-version', 'tests')) {
        Copy-Item -LiteralPath (Join-Path $source $item) -Destination $repo -Recurse
    }
    foreach ($name in @('tectrun.exe', 'tectrun-engine.exe')) {
        Copy-Item -LiteralPath (Join-Path $binarySource $name) -Destination $localBinaries
    }
    # The worker may manipulate only its copied fixtures and its own profile.
    foreach ($character in ('T3!' + [guid]::NewGuid().ToString('N')).ToCharArray()) {
        $password.AppendChar($character)
    }
    $account = New-LocalUser -Name $user -Password $password -Description 'Disposable Tectrun qualification'
    Add-LocalGroupMember -SID ([Security.Principal.SecurityIdentifier]::new('S-1-5-32-545')) -Member $account
    $icacls = Join-Path $env:SystemRoot 'System32\icacls.exe'
    & $icacls $work /grant ('*' + $account.SID.Value + ':(OI)(CI)M') | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "Could not grant access to the disposable test directory (exit $LASTEXITCODE)." }

    $workerPath = Join-Path $repo 'tests\windows-standard.ps1'
    $desktop = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $system = [Security.Principal.WindowsIdentity]::GetCurrent().IsSystem
    Add-Type -Path (Join-Path $PSScriptRoot 'StandardUserProcess.cs')
    $manifest = Join-Path $work 'request.json'
    # The abrupt containment probe can kill this supervisor before it unloads a profile.
    $loadProfile = !$ContainmentOnly
    @{
        Python = $Python
        Repo = $repo
        Binaries = $localBinaries
        AccountSid = $account.SID.Value
        LoadProfile = $loadProfile
    } | ConvertTo-Json | Set-Content -LiteralPath $manifest -Encoding UTF8
    $arguments = '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' + $workerPath + '" -Worker "' + $manifest + '"'
    Write-Output "Standard-user qualification at $SourceRevision"
    $status = [Tectrun.Qualification.StandardUserProcess]::Run(
        $system, $loadProfile, $user, $password, $desktop, $arguments, $repo, [uint32]($WorkerTimeoutSeconds * 1000))
    $marker = Join-Path $work 'result'
    if ($status -ne 0 -or ![IO.File]::Exists($marker) -or
        (Get-Content -LiteralPath $marker -Raw).Trim() -ne '0') {
        throw "Standard-user qualification failed (worker exit $status)."
    }
} catch {
    $failure = $_
    throw
} finally {
    $cleanupErrors = @()
    foreach ($name in @('stdout.txt', 'stderr.txt', 'worker-error.txt')) {
        $log = Join-Path $work $name
        if ([IO.File]::Exists($log)) {
            Get-Content -LiteralPath $log -ErrorAction SilentlyContinue -ErrorVariable +cleanupErrors | Write-Output
        }
    }
    $password.Dispose()
    if ($account) {
        $accountProfile = Get-CimInstance -ClassName Win32_UserProfile -Filter "SID = '$($account.SID.Value)'" -ErrorAction SilentlyContinue -ErrorVariable +cleanupErrors
        if ($accountProfile) { $accountProfile | Remove-CimInstance -ErrorAction SilentlyContinue -ErrorVariable +cleanupErrors }
        Remove-LocalUser -SID $account.SID -ErrorAction SilentlyContinue -ErrorVariable +cleanupErrors
    }
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue -ErrorVariable +cleanupErrors
    foreach ($problem in $cleanupErrors) { Write-Warning $problem.Exception.Message }
    if ($cleanupErrors.Count -and !$failure) { throw 'Standard-user qualification cleanup failed.' }
}
