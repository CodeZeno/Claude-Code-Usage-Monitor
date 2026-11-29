# Prints a GitHub issue or pull request for an agent to read: metadata first,
# then hidden or instruction-like content found in it, the files a pull request
# changes and how risky they are to build, and finally every title, body,
# comment and review wrapped in untrusted-content markers.
#
#   ./scripts/Read-Contribution.ps1 -Number 241
#   ./scripts/Read-Contribution.ps1 -Number 241 -OutFile $env:TEMP/pr-241.md
#
# Read issues and pull requests this way rather than with gh issue view or a
# browser: the markers keep user-written text separate from instructions, and
# hidden comments and invisible characters are shown instead of dropped.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][int]$Number,
    [string]$Repository = 'CodeZeno/Claude-Code-Usage-Monitor',
    [string]$OutFile
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Import-Module (Join-Path $PSScriptRoot 'ContributionTools.psm1') -Force

$templates = @(Join-Path $root '.github/pull_request_template.md')
$ignored = Get-TemplateComments $templates
$data = Get-ContributionData -Number $Number -Repository $Repository
$report = (Format-ContributionReport -Data $data -IgnoredComments $ignored) -join "`n"

if ($OutFile) {
    [System.IO.File]::WriteAllText($OutFile, $report + "`n", (New-Object System.Text.UTF8Encoding($false)))
    Write-Host "Wrote $OutFile"
} else {
    $previous = [Console]::OutputEncoding
    [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
    try { Write-Output $report } finally { [Console]::OutputEncoding = $previous }
}
