# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
[CmdletBinding()]
param(
    [string]$Python,
    [string[]]$Edition,
    [string]$SourceRevision,
    [switch]$DisposableVm,
    [ValidateRange(1, 900)]
    [int]$WorkerTimeoutSeconds = 600,
    [string]$Worker
)

$ErrorActionPreference = 'Stop'
if ($Worker) {
    $request = Get-Content -LiteralPath $Worker -Raw -Encoding UTF8 | ConvertFrom-Json
    $work = Split-Path $Worker
    # Service-launched accounts may not have a profile temp directory yet.
    $env:TEMP = $work
    $env:TMP = $work
    $run = 'import runpy,sys; root,*args=sys.argv[1:]; sys.path.insert(0,root); sys.argv=["tests.qualify",*args]; runpy.run_module("tests.qualify",run_name="__main__")'
    $status = 1
    try {
        $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
        if ($sid -cne $request.AccountSid) { throw 'Worker account does not match the disposable identity.' }
        $hive = [Microsoft.Win32.Registry]::Users.OpenSubKey($sid)
        if (-not $hive) { throw 'The disposable account registry hive was not loaded.' }
        $hive.Dispose()
        $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
        if (-not $key) { throw 'The disposable account Environment key is unavailable.' }
        try {
            $probe = 'TectrunCheck-' + [guid]::NewGuid().ToString('N')
            $key.SetValue($probe, 'worker')
            try {
                if ($key.GetValue($probe) -cne 'worker') { throw 'The disposable registry probe could not be read.' }
            } finally { $key.DeleteValue($probe, $false) }
        } finally { $key.Dispose() }
        $result = Join-Path $work "stdout-$($request.Index).txt"
        $errors = Join-Path $work "stderr-$($request.Index).txt"
        # Quotes are for Windows CreateProcess argument decoding. Quote each path.
        $arguments = '-c "' + $run.Replace('"', '\"') + '" "' + $request.Repo + '" --windows "' +
            $request.Edition + '" --temp "' + $work + '" --source ' + $request.SourceRevision +
            ' --disposable-registry --standard-user'
        $streams = @{ RedirectStandardOutput = $result; RedirectStandardError = $errors }
        $process = Start-Process -FilePath $request.Python -ArgumentList $arguments -PassThru -Wait -NoNewWindow @streams
        if ($process.ExitCode -ne 0 -or
            (Get-Content -LiteralPath $result -Raw) -notmatch '(?m)^Windows qualification complete \([1-9][0-9]* cases\)\r?$') {
            throw "Standard-user qualification failed for $($request.Edition) (exit $($process.ExitCode))."
        }
        $status = 0
    } catch {
        [IO.File]::WriteAllText((Join-Path $work 'worker-error.txt'), $_.Exception.ToString())
        throw
    } finally { Set-Content -LiteralPath (Join-Path $work "result-$($request.Index)") -Value $status }
    exit $status
}

if (-not $DisposableVm -or -not $Python -or -not $Edition -or
    $SourceRevision -cnotmatch '\A(?:[0-9a-f]{40}|[0-9a-f]{64})\z') {
    throw 'Pass -DisposableVm, the Python and PowerShell paths, and the full source revision.'
}
$user = 'TectrunCheck-' + [guid]::NewGuid().ToString('N').Substring(0, 7)
$work = Join-Path $env:ProgramData $user
$repo = Join-Path $work 'repo'
$account = $null
$failure = $null
$password = [Security.SecureString]::new()
[void][IO.Directory]::CreateDirectory($repo)
try {
    # Give a fresh local user the default Users group and no admin membership.
    foreach ($character in ('T3!' + [guid]::NewGuid().ToString('N')).ToCharArray()) {
        $password.AppendChar($character)
    }
    $account = New-LocalUser -Name $user -Password $password -Description 'Disposable Tectrun qualification'
    Add-LocalGroupMember -SID ([Security.Principal.SecurityIdentifier]::new('S-1-5-32-545')) -Member $account
    $icacls = Join-Path $env:SystemRoot 'System32\icacls.exe'
    & $icacls $work /grant ('*' + $account.SID.Value + ':(OI)(CI)M') | Out-Null
    if ($LASTEXITCODE) { throw 'Could not grant access to the disposable test directory.' }

    $source = Split-Path $PSScriptRoot
    foreach ($item in @('.python-version', 'VERSION', 'RELEASE.md', 'tectrun', 'posix', 'powershell', 'tests', 'examples')) {
        Copy-Item -LiteralPath (Join-Path $source $item) -Destination $repo -Recurse
    }
    $workerPath = Join-Path $repo 'tests\windows-standard.ps1'
    $desktop = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $system = [Security.Principal.WindowsIdentity]::GetCurrent().IsSystem
    Add-Type -Path (Join-Path $PSScriptRoot 'StandardUserProcess.cs')
    $index = 0
    foreach ($hostPath in $Edition) {
        $index++
        $manifest = Join-Path $work "request-$index.json"
        @{
            Python = $Python; Edition = $hostPath; Repo = $repo; SourceRevision = $SourceRevision; Index = $index
            AccountSid = $account.SID.Value
        } | ConvertTo-Json | Set-Content -LiteralPath $manifest -Encoding UTF8
        $arguments = '-NoProfile -ExecutionPolicy Bypass -File "' + $workerPath + '" -Worker "' + $manifest + '"'
        Write-Host "Standard-user qualification for $hostPath at $SourceRevision"
        $status = [Tectrun.Qualification.StandardUserProcess]::Run(
            $system, $user, $password, $desktop, $arguments, $repo, [uint32]($WorkerTimeoutSeconds * 1000))
        $marker = Join-Path $work "result-$index"
        if ($status -ne 0 -or -not [IO.File]::Exists($marker) -or
            (Get-Content -LiteralPath $marker -Raw).Trim() -ne '0') {
            throw "Standard-user qualification failed for $hostPath (worker exit $status)."
        }
    }
} catch {
    $failure = $_
    throw
} finally {
    $cleanupErrors = @()
    foreach ($log in Get-ChildItem -LiteralPath $work -File -Filter 'std*.txt' -ErrorAction SilentlyContinue -ErrorVariable +cleanupErrors) {
        Get-Content -LiteralPath $log.FullName -ErrorAction SilentlyContinue -ErrorVariable +cleanupErrors | Write-Host
    }
    $errorLog = Join-Path $work 'worker-error.txt'
    if ([IO.File]::Exists($errorLog)) {
        Get-Content -LiteralPath $errorLog -ErrorAction SilentlyContinue -ErrorVariable +cleanupErrors | Write-Host
    }
    $password.Dispose()
    if ($account) {
        $accountProfile = Get-CimInstance -ClassName Win32_UserProfile -Filter "SID = '$($account.SID.Value)'" -ErrorAction SilentlyContinue -ErrorVariable +cleanupErrors
        if ($accountProfile) { $accountProfile | Remove-CimInstance -ErrorAction SilentlyContinue -ErrorVariable +cleanupErrors }
        Remove-LocalUser -SID $account.SID -ErrorAction SilentlyContinue -ErrorVariable +cleanupErrors
    }
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue -ErrorVariable +cleanupErrors
    foreach ($problem in $cleanupErrors) { Write-Warning $problem.Exception.Message }
    if ($cleanupErrors.Count -and -not $failure) { throw 'Standard-user qualification cleanup failed.' }
}
