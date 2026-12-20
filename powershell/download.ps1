# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

$stable = '(?:0|[1-9][0-9]{0,8})(?:\.(?:0|[1-9][0-9]{0,8})){2}'
$utf8 = [Text.UTF8Encoding]::new($false, $true)
function Exit-Installer([string]$Text) { throw [InvalidOperationException]::new($Text) }
function Get-Digest([string]$Path) { return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant() }

function Assert-ReleaseDigest([string]$Asset, [string]$Manifest, [string]$File) {
    $name = [regex]::Escape($Asset)
    $hash = $null
    $count = 0
    foreach ($line in [IO.File]::ReadLines($Manifest, $utf8)) {
        if ($line -cmatch ('(?:\A|\s)\*?' + $name + '\s*\z')) {
            $count++
            if ($line -cmatch ('\A([0-9a-fA-F]{64}) [ *]' + $name + '\z')) { $hash = $Matches[1].ToLowerInvariant() }
        }
    }
    if ($count -ne 1 -or -not $hash) { Exit-Installer "No unique valid checksum for $Asset." }
    if ((Get-Digest $File) -cne $hash) { Exit-Installer "The SHA-256 digest differs for $Asset." }
}

function Get-RemoteFile([string]$Url, [string]$Destination, [switch]$SelectRelease) {
    $curl = (Get-Command curl.exe -CommandType Application -TotalCount 1 -ErrorAction Stop).Source
    $arguments = @('-q', '--globoff', '--proto', '=https', '--proto-redir', '=https', '--tlsv1.2',
        '--fail', '--silent', '--show-error', '--location', '--max-redirs', '10', '--connect-timeout', '20', '--max-time', '180')
    if ($SelectRelease) {
        $endpoint = @(& $curl @arguments --output NUL --write-out '%{url_effective}#TECTRUN-END' $Url)
        if ($LASTEXITCODE -ne 0 -or $endpoint.Count -ne 1 -or -not $endpoint[0].EndsWith('#TECTRUN-END', [StringComparison]::Ordinal)) {
            Exit-Installer 'Could not select the latest stable release.'
        }
        return $endpoint[0].Substring(0, $endpoint[0].Length - '#TECTRUN-END'.Length)
    }
    & $curl @arguments --output $Destination $Url
    if ($LASTEXITCODE -ne 0 -or -not [IO.File]::Exists($Destination)) { Exit-Installer "Could not download $Url." }
}

function ConvertTo-QuotedCommand([string]$Text) {
    $escaped = [regex]::Replace($Text, "['\u2018\u2019\u201a\u201b]", { param($Match) $Match.Value + $Match.Value })
    return "'" + $escaped + "'"
}

function Assert-PublicIntent([string]$Prefix) {
    if ([Environment]::GetEnvironmentVariable($Prefix + '_DOWNLOAD_BASE') -or
        [Environment]::GetEnvironmentVariable($Prefix + '_UNINSTALL') -eq '1') {
        Exit-Installer 'Public install refuses an ambient DOWNLOAD_BASE or uninstall intent.'
    }
}
