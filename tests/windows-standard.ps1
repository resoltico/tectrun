# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
[CmdletBinding()]
param(
    [string]$Python,
    [string[]]$Edition,
    [string]$SourceRevision,
    [switch]$DisposableVm,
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
        $index = 0
        foreach ($hostPath in $request.Edition) {
            $index++
            $result = Join-Path $work "stdout-$index.txt"
            $errors = Join-Path $work "stderr-$index.txt"
            # Quotes are for Windows CreateProcess argument decoding. Quote each path.
            $arguments = '-c "' + $run.Replace('"', '\"') + '" "' + $request.Repo + '" --windows "' +
                $hostPath + '" --temp "' + $work + '" --source ' + $request.SourceRevision +
                ' --disposable-registry --standard-user'
            $streams = @{ RedirectStandardOutput = $result; RedirectStandardError = $errors }
            $process = Start-Process -FilePath $request.Python -ArgumentList $arguments -PassThru -Wait -NoNewWindow @streams
            if ($process.ExitCode -ne 0 -or
                (Get-Content -LiteralPath $result -Raw) -notmatch '(?m)^Windows qualification complete \([1-9][0-9]* cases\)\r?$') {
                throw "Standard-user qualification failed for $hostPath (exit $($process.ExitCode))."
            }
        }
        $status = 0
    } catch {
        [IO.File]::WriteAllText((Join-Path $work 'worker-error.txt'), $_.Exception.ToString())
        throw
    } finally { Set-Content -LiteralPath (Join-Path $work 'result') -Value $status }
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
    foreach ($item in @('.python-version', 'VERSION', 'tectrun', 'posix', 'powershell', 'tests', 'examples')) {
        Copy-Item -LiteralPath (Join-Path $source $item) -Destination $repo -Recurse
    }
    $workerPath = Join-Path $repo 'tests\windows-standard.ps1'
    $manifest = Join-Path $work 'request.json'
    @{
        Python = $Python; Edition = $Edition; Repo = $repo; SourceRevision = $SourceRevision
    } | ConvertTo-Json | Set-Content -LiteralPath $manifest -Encoding UTF8
    $desktop = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $arguments = '-NoProfile -ExecutionPolicy Bypass -File "' + $workerPath + '" -Worker "' + $manifest + '"'
    if ([Security.Principal.WindowsIdentity]::GetCurrent().IsSystem) {
        # A service identity cannot start a credentialed child with CreateProcessWithLogonW.
        Add-Type -Path (Join-Path $PSScriptRoot 'StandardUserProcess.cs')
        $status = [Tectrun.Qualification.StandardUserProcess]::Run($user, $password, $desktop, $arguments, $repo)
    } else {
        $identity = "$env:COMPUTERNAME\$user"
        $credential = [Management.Automation.PSCredential]::new($identity, $password)
        $process = Start-Process -FilePath $desktop -ArgumentList $arguments -Credential $credential -LoadUserProfile -PassThru
        if (-not $process.WaitForExit(300000)) {
            $process.Kill()
            throw 'The standard-user worker timed out.'
        }
        $status = $process.ExitCode
    }
    $marker = Join-Path $work 'result'
    if ($status -ne 0 -or -not [IO.File]::Exists($marker) -or
        (Get-Content -LiteralPath $marker -Raw).Trim() -ne '0') {
        throw "Standard-user qualification failed (worker exit $status)."
    }
} finally {
    foreach ($log in Get-ChildItem -LiteralPath $work -File -Filter 'std*.txt') {
        Get-Content -LiteralPath $log.FullName | Write-Host
    }
    $errorLog = Join-Path $work 'worker-error.txt'
    if ([IO.File]::Exists($errorLog)) { Get-Content -LiteralPath $errorLog | Write-Host }
    $password.Dispose()
    if ($account) { Remove-LocalUser -SID $account.SID }
    Remove-Item -LiteralPath $work -Recurse -Force
}
