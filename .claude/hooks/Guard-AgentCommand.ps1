# Claude Code PreToolUse hook. Refuses agent commands that publish a release,
# close an issue or pull request, or change repository settings, using
# Get-BlockedCommandReason and Get-BlockedToolReason in
# scripts/ContributionTools.psm1. Register it in .claude/settings.local.json
# (see docs/agent-triage.md). It is a seatbelt that catches mistakes and
# injected instructions; the release environment and rulesets on GitHub are the
# real boundary.
#
# Exit codes: 0 allows the call and 2 blocks it with the reason on stderr. A
# hook error also blocks (fail closed): fix the module with the edit tools.
$ErrorActionPreference = 'Stop'
try {
    $projectDir = if ($env:CLAUDE_PROJECT_DIR) { $env:CLAUDE_PROJECT_DIR } else { Split-Path -Parent (Split-Path -Parent $PSScriptRoot) }
    Import-Module (Join-Path $projectDir 'scripts/ContributionTools.psm1') -Force

    $stdin = New-Object System.IO.StreamReader([Console]::OpenStandardInput(), [System.Text.Encoding]::UTF8)
    $request = $stdin.ReadToEnd() | ConvertFrom-Json
    $toolName = [string]$request.tool_name
    $toolInput = $request.tool_input

    $reason = $null
    if ($toolName -in @('Bash', 'PowerShell')) {
        $reason = Get-BlockedCommandReason ([string]$toolInput.command)
    } elseif ($toolName -like 'mcp__*') {
        $reason = Get-BlockedToolReason -ToolName $toolName -ToolInput $toolInput
    }

    if ($reason) {
        [Console]::Error.WriteLine("Blocked by the maintainer's agent guard: $reason")
        exit 2
    }
    exit 0
} catch {
    [Console]::Error.WriteLine("Agent guard error, so the call was blocked: $($_.Exception.Message)")
    exit 2
}
