# Builds the app, then setup.exe (which packs the app inside it).
# Output: dist\Material List Setup.exe
# cargo writes progress to stderr, so rely on exit codes rather than "Stop".
$ErrorActionPreference = "Continue"
Set-Location $PSScriptRoot
cargo build --release -p mc-material-list
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo build --release -p material-list-setup
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item target\release\setup.exe "dist\Material List Setup.exe" -Force
Write-Host "Built dist\Material List Setup.exe"
