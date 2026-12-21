# SPDX-License-Identifier: AGPL-3.0-only

function Resolve-InstallerLanguage([string]$Candidate) {
    if ($Candidate.Length -gt 96 -or $Candidate -cnotmatch '\A([A-Za-z0-9_-]+)(?:\.[A-Za-z0-9_-]+)?(?:@[A-Za-z0-9_-]+)?\z') { return }
    $base = $Matches[1].Replace('_', '-').ToLowerInvariant()
    if ($base -ceq 'c') { return (Find-LanguageTag $base) }
    # Capture the base separately so lookup cannot accidentally consider an extension.
    $tag = '\A(?<core>(?<primary>[a-z]{2,3}(?:-[a-z]{3}){0,3}|[a-z]{4,8})(?:-(?<script>[a-z]{4}))?' +
        '(?:-(?:[a-z]{2}|[0-9]{3}))?(?:-(?<variant>[0-9][a-z0-9]{3}|[a-z0-9]{5,8}))*)' +
        '(?:-(?<singleton>[0-9a-wy-z])(?:-[a-z0-9]{2,8})+)*(?:-x(?:-[a-z0-9]{1,8})+)?\z'
    $parsed = [regex]::Match($base, $tag, [Text.RegularExpressions.RegexOptions]::CultureInvariant)
    if (-not $parsed.Success) { return }
    foreach ($group in @('variant', 'singleton')) {
        $seen = @{}
        foreach ($part in $parsed.Groups[$group].Captures) {
            if ($seen.ContainsKey($part.Value)) { return }
            $seen[$part.Value] = $true
        }
    }
    $base = $parsed.Groups['core'].Value
    $script = $parsed.Groups['script'].Value
    if ($parsed.Groups['primary'].Value.Split('-')[0] -ceq 'zh' -and $script) {
        if ($script -cnotin @('hans', 'hant')) { return }
        $base = 'zh-' + $script
    }
    while ($base) {
        $resolved = Find-LanguageTag $base
        if ($resolved) { return $resolved }
        $base = $base -creplace '-[a-z0-9]+\z', ''
        if (-not $base.Contains('-')) { return (Find-LanguageTag $base) }
    }
}

$languageCandidate = if ($env:TECTRUN_LANG) {
    $env:TECTRUN_LANG
} else {
    # Desktop can report the system UI culture after the user changes their Windows display language.
    $displayOverride = if ($PSVersionTable.PSEdition -eq 'Desktop') {
        try { (Get-WinUILanguageOverride -ErrorAction Stop).Name } catch { $null }
    }
    if ($displayOverride) { $displayOverride } else { (Get-UICulture).Name }
}
$installerLanguage = Resolve-InstallerLanguage $languageCandidate
if (-not $installerLanguage) { $installerLanguage = 'en' }

$InstallerPresentation = @{ Error = $null }

function Get-Message([string]$Id) {
    $format = $InstallerMessages["$installerLanguage/$Id"]
    if ($Id -cnotmatch '\A[a-z][a-z0-9-]+\z' -or $null -eq $format -or
        $args.Count -ne $InstallerMessageArity[$Id]) {
        $diagnostic = "Tectrun: invalid message call '$Id' ($($args.Count) arguments)."
        if (-not $InstallerPresentation.Error) { $InstallerPresentation.Error = $diagnostic }
        return $diagnostic
    }
    return [string]::Format([Globalization.CultureInfo]::InvariantCulture, $format, [object[]]$args)
}
function Assert-InstallerPresentation {
    if ($InstallerPresentation.Error) { throw [InvalidOperationException]::new($InstallerPresentation.Error) }
}
function Show-Message([string]$Id) {
    if (-not $InstallerPresentation.Error) { Write-InstallerLine (Get-Message $Id @args) }
}
function Write-InstallerWarning([string]$Id) {
    $message = Get-Message $Id @args
    if ($cliOutput -and [Console]::IsOutputRedirected) { Write-InstallerLine $message }
    else { Write-Warning $message -WarningAction Continue }
}
