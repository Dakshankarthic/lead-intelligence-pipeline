$ErrorActionPreference = "Stop"
$ProjectRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location -LiteralPath $ProjectRoot
$Python = Join-Path $ProjectRoot ".venv\Scripts\python.exe"
if (-not (Test-Path -LiteralPath $Python)) { throw "Run INSTALL_WINDOWS.ps1 first." }
& $Python -m pytest -q
if ($LASTEXITCODE -ne 0) { throw "Tests failed." }
