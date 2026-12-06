# Ignition.Hooks: what every hook a hook runner starts can call (ignition-hook,
# ADR-004 §3.5). A hook runner writes a run script that imports this module and
# then runs the hook, so every hook looks the same: a step, its detail, done,
# or why it stopped; and every hook reads its arguments from one document and
# hands back one result.
#
# Importing it forces ANSI colour and UTF-8 output for the process, so a run
# whose output is piped to a log keeps both.

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$PSStyle.OutputRendering = 'Ansi'
$script:Esc = [char]27
$script:Violet = "$Esc[38;2;196;110;224m"
$script:Green = "$Esc[38;2;95;207;156m"
$script:Red = "$Esc[38;2;239;138;134m"
$script:Dim = "$Esc[38;2;150;150;160m"
$script:Bold = "$Esc[1m"
$script:Reset = "$Esc[0m"

# --- the look ---------------------------------------------------------------

# A step: what the hook is doing now.
function Step([string]$text) {
    Write-Host ''
    Write-Host "  $Violet›$Reset $Bold$text$Reset"
}

# Detail under a step: a tool's output, indented and quiet.
function Detail([string]$text) {
    Write-Host "    $Dim$text$Reset"
}

# Run a command, showing its output as detail. Returns its exit code.
function Invoke-Quiet([scriptblock]$command) {
    & $command 2>&1 | ForEach-Object { Detail "$_" }
    return $LASTEXITCODE
}

function Done([string]$text) {
    Write-Host "  $Green✓$Reset $text"
}

# --- the arguments ----------------------------------------------------------

# The run's arguments document (input.json), whose path the runner puts in
# IGNITION_HOOK_INPUT: .run, .hook, .label, .says, .agent, .reason, .folder,
# .args, .result, .exe and .state. $null when no runner started this script.
# A document that can't be read stops the script: a runner always writes a
# valid one, so anything else is a fault to see, never to guess past.
function Get-HookInput {
    if (-not $env:IGNITION_HOOK_INPUT) { return $null }
    if ($script:HookInputPath -ne $env:IGNITION_HOOK_INPUT) {
        try {
            $read = Get-Content -LiteralPath $env:IGNITION_HOOK_INPUT -Raw -Encoding utf8 | ConvertFrom-Json
        } catch {
            throw "The hook's arguments document ($env:IGNITION_HOOK_INPUT) can't be read: $($_.Exception.Message)"
        }
        if ($null -eq $read -or $read -isnot [System.Management.Automation.PSCustomObject] -or -not $read.result) {
            throw "The hook's arguments document ($env:IGNITION_HOOK_INPUT) isn't one; it has no result path."
        }
        $script:HookInput = $read
        $script:HookInputPath = $env:IGNITION_HOOK_INPUT
    }
    return $script:HookInput
}

# One argument by its name, or $null when the run wasn't given it.
function Get-HookArgument([Parameter(Mandatory)][string]$Name) {
    $in = Get-HookInput
    if ($null -eq $in -or $null -eq $in.args) { return $null }
    $prop = $in.args.PSObject.Properties[$Name]
    if ($null -eq $prop) { return $null }
    return [string]$prop.Value
}

# --- the result -------------------------------------------------------------

# Write the run's result: its text and, when given, data for the asker,
# follow-up steps, a closing question (title, options as [value, label]
# pairs, recommended, notes) and state for the runner to keep. With text
# alone it writes {"text": ...}; with no runner, it writes nothing.
function Write-Result {
    param(
        [Parameter(Position = 0)][string]$Text,
        [object]$Data,
        [string[]]$FollowUp,
        [System.Collections.IDictionary]$ThenAsks,
        [System.Collections.IDictionary]$State
    )
    $in = Get-HookInput
    if ($null -eq $in) { return }
    $others = @('Data', 'FollowUp', 'ThenAsks', 'State') | Where-Object { $PSBoundParameters.ContainsKey($_) }
    if (-not $others) {
        @{ text = $Text } | ConvertTo-Json -Compress | Set-Content -LiteralPath $in.result -Encoding utf8NoBOM
        return
    }
    $result = [ordered]@{}
    if ($PSBoundParameters.ContainsKey('Text')) { $result.text = $Text }
    if ($PSBoundParameters.ContainsKey('Data')) { $result.data = $Data }
    if ($PSBoundParameters.ContainsKey('FollowUp')) { $result.follow_up = @($FollowUp) }
    if ($PSBoundParameters.ContainsKey('ThenAsks')) {
        $q = [ordered]@{}
        foreach ($key in $ThenAsks.Keys) {
            if ($key -eq 'options') {
                # Each option stays a [value, label] pair, however PowerShell
                # was given the list.
                $q.options = @(foreach ($pair in $ThenAsks.options) { , @($pair | ForEach-Object { [string]$_ }) })
            } else {
                $q[$key] = $ThenAsks[$key]
            }
        }
        $result.then_asks = $q
    }
    if ($PSBoundParameters.ContainsKey('State')) { $result.state = $State }
    ConvertTo-Json -InputObject $result -Compress -Depth 32 | Set-Content -LiteralPath $in.result -Encoding utf8NoBOM
}

# Stop with a reason to read, in the output and in the result.
function Stop-Hook([string]$why, [int]$code = 1) {
    Write-Host ''
    Write-Host "  $Red✗$Reset $why"
    Write-Result $why
    exit $code
}

# --- tools ------------------------------------------------------------------

# A tool's path: from the PATH, else where cargo, Homebrew and the usual
# installers put it (a Mac's apps don't get the shell's PATH). $null when it
# isn't anywhere.
function Find-Tool([string]$name) {
    $found = Get-Command $name -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($found) { return $found.Source }
    foreach ($dir in @((Join-Path $HOME '.cargo/bin'), '/opt/homebrew/bin', '/usr/local/bin')) {
        $file = Join-Path $dir $name
        if (Test-Path -LiteralPath $file -PathType Leaf) { return $file }
    }
    return $null
}

# The kinds of AXI's exit codes, as a sentence's verb phrase.
$script:AxiKinds = @{
    1 = 'failed'
    2 = 'refused its arguments'
    3 = "found nothing by that name"
    4 = 'was refused permission'
    5 = "couldn't reach what it needed"
}

# Run a command line that answers with one JSON document (AXI's --format
# json) and return that document as objects. Its own lines on stderr are shown
# as detail. When it can't give the document, the hook stops, saying why and
# then what that leaves unchanged:
#   -OnExit   a sentence for an exit code (2 usage, 3 not found, 4 auth,
#             5 unreachable, or any other);
#   -Failed   the sentence for any other failure, `{exit}` standing for the
#             exit code;
#   -NotJson  the sentence for an answer that isn't JSON, or that -Accept
#             refuses;
#   -NotFound the sentence for a tool that isn't installed.
# Without them, it says which command failed and how, by AXI's exit codes.
#
# -DocumentOnFailure: a command that changed something and then failed prints
# its document beside exit 1 (AXI's runtime failure), saying how far it got.
# With this switch that document is returned, when it is JSON that -Accept
# takes, for the hook to read; exit 1 without one stops the hook as any
# failure does. Any other exit code still stops it. After the call
# $LASTEXITCODE is the command's own exit code, so a hook can tell the two
# apart.
function Invoke-JsonCommand {
    param(
        [Parameter(Mandatory, Position = 0)][string]$Tool,
        [Parameter(Position = 1)][string[]]$Arguments = @(),
        [string]$Unchanged,
        [hashtable]$OnExit = @{},
        [string]$Failed,
        [string]$NotJson,
        [string]$NotFound,
        [scriptblock]$Accept,
        [switch]$DocumentOnFailure
    )
    $leaf = Split-Path -Leaf $Tool
    $shown = (@($leaf) + @($Arguments)) -join ' '
    $so = if ($Unchanged) { ", so $Unchanged" } else { '' }
    if (-not (Get-Command $Tool -ErrorAction SilentlyContinue)) {
        Stop-Hook $(if ($NotFound) { $NotFound } else { "$leaf isn't installed on this computer$so." })
    }
    $out = @(& $Tool @Arguments 2>&1)
    $code = $LASTEXITCODE
    $said = @($out | Where-Object { $_ -is [System.Management.Automation.ErrorRecord] } | ForEach-Object { "$_" })
    $json = @($out | Where-Object { $_ -isnot [System.Management.Automation.ErrorRecord] } | ForEach-Object { "$_" }) -join "`n"
    $said | ForEach-Object { Detail $_ }
    $document = $null
    if ($code -eq 0 -or ($code -eq 1 -and $DocumentOnFailure)) {
        try {
            $document = $json | ConvertFrom-Json
        } catch {
            $document = $null
        }
        $accepted = $null -ne $document -and (-not $Accept -or (ForEach-Object -InputObject $document -Process $Accept))
        if (-not $accepted) { $document = $null }
    }
    if ($null -ne $document) {
        $global:LASTEXITCODE = $code
        return $document
    }
    if ($code -ne 0) {
        if ($OnExit.ContainsKey($code)) { Stop-Hook $OnExit[$code] }
        if ($Failed) { Stop-Hook $Failed.Replace('{exit}', "$code") }
        $kind = if ($AxiKinds.ContainsKey($code)) { $AxiKinds[$code] } else { 'failed' }
        Stop-Hook "``$shown`` $kind (exit $code)$so. Its lines above say why."
    }
    Stop-Hook $(if ($NotJson) { $NotJson } else { "``$shown`` answered with something that isn't JSON$so." })
}

Export-ModuleMember -Function Step, Detail, Invoke-Quiet, Done, Get-HookInput, Get-HookArgument, Write-Result, Stop-Hook, Find-Tool, Invoke-JsonCommand -Variable Esc, Violet, Green, Red, Dim, Bold, Reset
