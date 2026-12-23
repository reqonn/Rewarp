# Everything that has to pass before a commit:
#   powershell -ExecutionPolicy Bypass -File tools/check.ps1
# Exits non-zero on the first failure.
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

function Invoke-Step($name, [scriptblock]$cmd) {
    Write-Host "==> $name" -ForegroundColor Cyan
    & $cmd
    if ($LASTEXITCODE -ne 0) { Write-Host "FAILED: $name" -ForegroundColor Red; exit $LASTEXITCODE }
}

$env:RUSTFLAGS = '-Dwarnings'
Invoke-Step 'cargo check (all targets, warnings as errors)' { cargo check --all-targets }
Remove-Item Env:RUSTFLAGS
Invoke-Step 'cargo clippy (likely bugs)' { cargo clippy --workspace --all-targets --locked -- -A clippy::all -D clippy::correctness -D clippy::suspicious }
Invoke-Step 'cargo test' { cargo test --workspace --locked }
Write-Host 'All checks passed.' -ForegroundColor Green
