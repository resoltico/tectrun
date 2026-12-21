# SPDX-License-Identifier: AGPL-3.0-only
param([string]$Bundle)
if (-not $Bundle) { throw 'Pass the exact generated bundle to qualify.' }

BeforeAll {
    $script:metadata = Get-Content -LiteralPath (Join-Path $Bundle 'bundle.json') -Raw | ConvertFrom-Json
    $script:install = Join-Path $Bundle 'install.ps1'
    $script:quick = Join-Path $Bundle 'quick-install.ps1'
}
Describe 'Generated PowerShell artifacts' {
    It 'matches the manifest and parses without executable directives' {
        foreach ($script in @($install, $quick)) {
            (Get-FileHash -LiteralPath $script).Hash.ToLowerInvariant() |
                Should -BeExactly $metadata.artifacts.([IO.Path]::GetFileName($script))
            $bytes = [IO.File]::ReadAllBytes($script)
            [Convert]::ToBase64String($bytes[0..2]) | Should -BeExactly '77u/'
            $tokens = $null
            $errors = $null
            $ast = [Management.Automation.Language.Parser]::ParseFile($script, [ref]$tokens, [ref]$errors)
            $errors.Count | Should -Be 0
            $ast.ScriptRequirements | Should -BeNullOrEmpty
        }
    }
    It 'has exactly one top-level parameter block on the installer' {
        $ast = [Management.Automation.Language.Parser]::ParseFile($install, [ref]$null, [ref]$null)
        @($ast.ParamBlock.Parameters).Count | Should -Be 8
    }
    It 'round trips quotes and Unicode through the actual help entry point' {
        $expected = "Grid$([char]0x2019)s Fixture ' $ " + [char]0x60 + ' ' + [char]0x03a9
        $original = $env:TECTRUN_LANG
        $originalEncoding = [Console]::OutputEncoding
        try {
            $env:TECTRUN_LANG = 'en'
            $before = [Console]::Out
            $information = & $install -Help 6>&1
            $information | Should -BeOfType ([Management.Automation.InformationRecord])
            [object]::ReferenceEquals($before,[Console]::Out) | Should -BeTrue
            [Console]::OutputEncoding.CodePage | Should -Be $originalEncoding.CodePage
            $helpText = $information | Out-String
        } finally {
            $env:TECTRUN_LANG = $original
        }
        $helpText | Should -Match ([regex]::Escape($expected))
        $ast = [Management.Automation.Language.Parser]::ParseFile($install, [ref]$null, [ref]$null)
        foreach ($parameter in $ast.ParamBlock.Parameters) {
            $name = $parameter.Name.VariablePath.UserPath
            if ($name -eq 'CompletionToken') { continue }
            $helpText | Should -Match ('(?m)(?:^|\s)-' + [regex]::Escape($name) + '(?=\s|$)')
        }
    }
    It 'has an independent parser negative control' {
        $errors = $null
        [void][Management.Automation.Language.Parser]::ParseInput('param([string] $)', [ref]$null, [ref]$errors)
        $errors.Count | Should -BeGreaterThan 0
        $ast = [Management.Automation.Language.Parser]::ParseInput("#requires -Version 99.0", [ref]$null, [ref]$null)
        $ast.ScriptRequirements.RequiredPSVersion.Major | Should -Be 99
    }
}
