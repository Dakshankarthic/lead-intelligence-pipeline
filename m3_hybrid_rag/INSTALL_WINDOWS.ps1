$ErrorActionPreference = "Stop"
$ProjectRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $ProjectRoot

Write-Host "Lead Engine — Hybrid RAG | Windows setup" -ForegroundColor Cyan

try {
    $pythonVersion = & py -3.11 --version 2>&1
} catch {
    throw "Python 3.11 was not found. Install Python 3.11 from python.org with the Python Launcher, then run this script again."
}
if ($LASTEXITCODE -ne 0 -or "$pythonVersion" -notmatch "Python 3\.11\.") {
    throw "Python 3.11 is required. Detected: $pythonVersion"
}
Write-Host "Using $pythonVersion" -ForegroundColor Green

if (-not (Test-Path (Join-Path $ProjectRoot ".venv\Scripts\python.exe"))) {
    & py -3.11 -m venv .venv
    if ($LASTEXITCODE -ne 0) { throw "Could not create the Python virtual environment." }
}

$Python = Join-Path $ProjectRoot ".venv\Scripts\python.exe"
& $Python -m pip install --upgrade pip
if ($LASTEXITCODE -ne 0) { throw "pip upgrade failed." }
& $Python -m pip install -r requirements.txt
if ($LASTEXITCODE -ne 0) { throw "Runtime dependency installation failed. Keep the terminal output and share it for diagnosis." }
& $Python -m pip install -r requirements-test.txt
if ($LASTEXITCODE -ne 0) { throw "Test dependency installation failed." }

if (-not (Test-Path ".env")) {
    Copy-Item ".env.example" ".env"
    Write-Host "Created local .env from .env.example" -ForegroundColor Green
}
if (-not (Test-Path "data")) { New-Item -ItemType Directory -Path "data" | Out-Null }

Write-Host "Running the automated test suite..." -ForegroundColor Cyan
& $Python -m pytest -q
if ($LASTEXITCODE -ne 0) { throw "Tests failed. Do not upload this version until the failures are resolved." }

Write-Host "Setup complete. Run .\START_WINDOWS.ps1 to launch the local dashboard." -ForegroundColor Green
