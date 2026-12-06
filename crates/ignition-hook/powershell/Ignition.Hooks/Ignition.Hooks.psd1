@{
    RootModule           = 'Ignition.Hooks.psm1'
    # Versioned with Ignition's workspace: a test fails the build when the two
    # differ (crates/ignition-hook/tests/module.rs).
    ModuleVersion        = '0.4.3'
    GUID                 = '01a24cb0-b118-7b40-9727-e1ce27236c5c'
    Author               = 'Joel Lindell'
    Copyright            = '(c) 2026 Joel Lindell. MIT License.'
    Description          = 'What every hook a hook runner starts can call: a step, its detail, done or why it stopped; the run''s arguments from one document; one result handed back; finding a tool; reading a JSON command line as objects. The PowerShell half of ignition-hook.'
    PowerShellVersion    = '7.2'
    CompatiblePSEditions = @('Core')
    FunctionsToExport    = @('Step', 'Detail', 'Invoke-Quiet', 'Done', 'Get-HookInput', 'Get-HookArgument', 'Write-Result', 'Stop-Hook', 'Find-Tool', 'Invoke-JsonCommand')
    CmdletsToExport      = @()
    VariablesToExport    = @('Esc', 'Violet', 'Green', 'Red', 'Dim', 'Bold', 'Reset')
    AliasesToExport      = @()
    PrivateData          = @{
        PSData = @{
            LicenseUri = 'https://github.com/caladil/Ignition/blob/main/LICENSE.txt'
            ProjectUri = 'https://github.com/caladil/Ignition'
        }
    }
}
