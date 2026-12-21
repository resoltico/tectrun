# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

function Exit-Installer([string]$Id) { throw [InvalidOperationException]::new((Get-Message $Id @args)) }
function Get-Digest([string]$Path) { return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant() }

function Assert-ReleaseDigest([string]$Asset, [string]$Manifest, [string]$File) {
    $name = [regex]::Escape($Asset)
    $hash = $null
    $count = 0
    $bytes = [IO.File]::ReadAllBytes($Manifest)
    $text = [Text.Encoding]::ASCII.GetString($bytes)
    if (($bytes -gt 126).Count -or $text -cmatch '[^\x09\x0A\x0D\x20-\x7e]|\r(?!\n)') {
        Exit-Installer no-unique-valid-checksum-for $Asset
    }
    foreach ($line in $text.Split([char]10)) {
        $line = $line.TrimEnd([char]13)
        if ($line -cmatch ('(?:\A|[ \t])\*?' + $name + '[ \t]*\z')) {
            $count++
            if ($line -cmatch ('\A([0-9a-fA-F]{' + $manifestDigestLength + '}) [ *]' + $name + '\z')) {
                $hash = $Matches[1].ToLowerInvariant()
            }
        }
    }
    if ($count -ne 1 -or -not $hash) { Exit-Installer no-unique-valid-checksum-for $Asset }
    if ((Get-Digest $File) -cne $hash) { Exit-Installer the-sha-256-digest-differs-for $Asset }
}

$curlOptions = @('-q', '--globoff', '--proto', '=https', '--proto-redir', '=https', '--tlsv1.2',
    '--fail', '--silent', '--show-error', '--location', '--max-redirs', '10', '--connect-timeout', '20', '--max-time', '180')

function Get-InstallerCurl {
    $curl = (Get-Command curl.exe -CommandType Application -TotalCount 1 -ErrorAction SilentlyContinue).Source
    if (-not $curl) { Exit-Installer required-command-is-missing curl.exe }
    return $curl
}

function Get-RemoteFile([string]$Url, [string]$Destination) {
    $curl = Get-InstallerCurl
    # Tectrun interprets curl's status. Desktop does not use this local preference.
    Set-Variable -Name PSNativeCommandUseErrorActionPreference -Value $false -Scope Local
    & $curl @curlOptions --output $Destination $Url
    if ($LASTEXITCODE -ne 0 -or -not [IO.File]::Exists($Destination)) { Exit-Installer could-not-download $Url }
}

function ConvertTo-QuotedCommand([string]$Text) {
    if ($Text -match '[\r\n]') { Exit-Installer paths-containing-newline-or-carriage-return }
    $escaped = [regex]::Replace($Text, "['\u2018\u2019\u201a\u201b]", { param($Match) $Match.Value + $Match.Value })
    return "'" + $escaped + "'"
}

function Assert-ExplicitInstallerAction([string]$Prefix) {
    $variable = $Prefix + '_UNINSTALL'
    if ([Environment]::GetEnvironmentVariable($variable) -ceq '1') {
        Exit-Installer use-explicit-uninstall ($variable + '=1') '-Uninstall'
    }
}

function Assert-PublicIntent([string]$Prefix) {
    if ([Environment]::GetEnvironmentVariable($Prefix + '_DOWNLOAD_BASE')) {
        Exit-Installer public-install-refuses-an-ambient-download
    }
}
