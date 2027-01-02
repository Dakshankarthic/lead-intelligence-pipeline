$ErrorActionPreference = "Stop"
$ProjectRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location -LiteralPath $ProjectRoot

Write-Host "Lead Engine - Hybrid RAG - Windows setup" -ForegroundColor Cyan

$launcher = Get-Command py -ErrorAction SilentlyContinue
if (-not $launcher) {
    throw "Python Launcher was not found. Install Python 3.11 and enable the py launcher."
}
$pythonVersion = & py -3.11 --version 2>&1
if ($LASTEXITCODE -ne 0 -or "$pythonVersion" -notmatch "Python 3\.11\.") {
    throw "Python 3.11 is required. Detected: $pythonVersion"
}
Write-Host "Using $pythonVersion" -ForegroundColor Green

$Python = Join-Path $ProjectRoot ".venv\Scripts\python.exe"
if (-not (Test-Path -LiteralPath $Python)) {
    & py -3.11 -m venv .venv
    if ($LASTEXITCODE -ne 0) { throw "Could not create the virtual environment." }
}

& $Python -m pip install --upgrade pip
if ($LASTEXITCODE -ne 0) { throw "pip upgrade failed." }
& $Python -m pip install -r requirements.txt
if ($LASTEXITCODE -ne 0) { throw "Runtime dependency installation failed." }
& $Python -m pip install -r requirements-test.txt
if ($LASTEXITCODE -ne 0) { throw "Test dependency installation failed." }

if (-not (Test-Path -LiteralPath ".env")) {
    Copy-Item -LiteralPath ".env.example" -Destination ".env"
    Write-Host "Created local .env from .env.example" -ForegroundColor Green
}
if (-not (Test-Path -LiteralPath "data")) {
    New-Item -ItemType Directory -Path "data" | Out-Null
}

Write-Host "Running tests..." -ForegroundColor Cyan
& $Python -m pytest -q
if ($LASTEXITCODE -ne 0) { throw "Tests failed. Review the test output before running the application." }
Write-Host "Setup complete. Run .\START_WINDOWS.ps1 to start the local dashboard." -ForegroundColor Green
