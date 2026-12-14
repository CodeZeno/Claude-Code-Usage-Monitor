# Creates or updates the repository's labels from .github/labels.json. Labels
# that are not in the file are listed and left alone: this script never
# deletes a label, so renaming one in the file creates a new label.
#
#   ./scripts/Sync-Labels.ps1 -DryRun
#   ./scripts/Sync-Labels.ps1
[CmdletBinding()]
param(
    [string]$Repository = 'CodeZeno/Claude-Code-Usage-Monitor',
    [string]$Path = (Join-Path (Split-Path -Parent $PSScriptRoot) '.github/labels.json'),
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'

function Invoke-Gh {
    param([string[]]$Arguments)
    $previous = [Console]::OutputEncoding
    [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
    try {
        $output = & gh @Arguments
        if ($LASTEXITCODE -ne 0) { throw "gh $($Arguments -join ' ') failed with exit code $LASTEXITCODE." }
    } finally {
        [Console]::OutputEncoding = $previous
    }
    @($output)
}

# Windows PowerShell 5.1 returns a JSON array as one object; ForEach-Object unrolls it.
$wanted = @([System.IO.File]::ReadAllText($Path, [System.Text.Encoding]::UTF8) | ConvertFrom-Json | ForEach-Object { $_ })
$names = @{}
foreach ($label in $wanted) {
    if (-not $label.name -or $label.color -notmatch '^[0-9a-f]{6}$' -or $label.description.Length -gt 100) {
        throw "Invalid label in ${Path}: '$($label.name)' needs a name, a six-digit lowercase hex color and a description of at most 100 characters."
    }
    if ($names.ContainsKey($label.name.ToLowerInvariant())) { throw "Duplicate label in ${Path}: $($label.name)" }
    $names[$label.name.ToLowerInvariant()] = $true
}

$existing = @{}
foreach ($line in (Invoke-Gh @('api', '--paginate', "repos/$Repository/labels", '--jq', '.[] | @json'))) {
    if (-not $line) { continue }
    $label = $line | ConvertFrom-Json
    $existing[$label.name.ToLowerInvariant()] = $label
}

foreach ($label in $wanted) {
    $current = $existing[$label.name.ToLowerInvariant()]
    if (-not $current) {
        Write-Host "create  $($label.name)"
        if (-not $DryRun) { [void](Invoke-Gh @('label', 'create', $label.name, '--repo', $Repository, '--color', $label.color, '--description', $label.description)) }
    } elseif ($current.name -cne $label.name -or $current.color -ne $label.color -or [string]$current.description -cne $label.description) {
        Write-Host "update  $($label.name)"
        if (-not $DryRun) { [void](Invoke-Gh @('label', 'edit', $current.name, '--repo', $Repository, '--name', $label.name, '--color', $label.color, '--description', $label.description)) }
    } else {
        Write-Host "same    $($label.name)"
    }
}

foreach ($key in $existing.Keys) {
    if (-not $names.ContainsKey($key)) { Write-Host "extra   $($existing[$key].name) (not in labels.json; left in place)" }
}
if ($DryRun) { Write-Host 'Dry run: nothing was changed.' }
