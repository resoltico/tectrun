# SPDX-License-Identifier: AGPL-3.0-only

[CmdletBinding(PositionalBinding = $false)]
param(
    [string]$Version, [string]$InstallDir,
    [switch]$NoModifyPath, [switch]$Uninstall, [switch]$ReplaceUnmanaged, [switch]$Help,
    [switch]$Public, [string]$CompletionToken
)
