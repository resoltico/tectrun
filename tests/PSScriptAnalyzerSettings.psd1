# SPDX-License-Identifier: AGPL-3.0-only
@{
    Severity = @('Error', 'Warning')
    # The scripts are console commands. Human diagnostics are not pipeline data.
    ExcludeRules = @('PSAvoidUsingWriteHost')
    Rules = @{
        PSUseCompatibleSyntax = @{ Enable = $true; TargetVersions = @('5.1', '7.0') }
        PSUseCompatibleCommands = @{
            Enable = $true
            TargetProfiles = @('win-48_x64_10.0.17763.0_5.1.17763.316_x64_4.0.30319.42000_framework', 'win-4_x64_10.0.18362.0_7.0.0_x64_3.1.2_core')
            # The analyzer profiles inventory the system module. Fixtures use the pinned Pester module.
            IgnoreCommands = @('Should', 'Invoke-Pester')
        }
        PSUseCompatibleTypes = @{
            Enable = $true
            TargetProfiles = @('win-48_x64_10.0.17763.0_5.1.17763.316_x64_4.0.30319.42000_framework', 'win-4_x64_10.0.18362.0_7.0.0_x64_3.1.2_core')
        }
    }
}
