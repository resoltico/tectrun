# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

param([Parameter(Mandatory = $true)][string]$BootstrapFile)
$ErrorActionPreference = 'Stop'
$errors = $null
$tokens = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($BootstrapFile, [ref]$tokens, [ref]$errors)
if ($errors.Count -ne 0) { throw 'The verified launcher must parse before testing argv.' }
$declaration = $ast.Find({
    param($Node)
    $Node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
    $Node.Name -eq 'ConvertTo-NativeArgumentLine'
}, $true)
if (!$declaration) { throw 'The launcher argument encoder is missing.' }
$source = $declaration.Extent.Text
$ExecutionContext.SessionState.LanguageMode = 'ConstrainedLanguage'
Invoke-Expression $source
$omega = [char]0x03a9
$arguments = @('', 'C:\directory with spaces\', 'x"y', '\"', "line`nfeed", $omega)
$expected = '"" "C:\directory with spaces\\" "x\"y" "\\\"" "line' + "`n" + 'feed" "' + $omega + '"'
if ((ConvertTo-NativeArgumentLine $arguments) -cne $expected) {
    throw 'The native argument string changed argument content or boundaries.'
}
