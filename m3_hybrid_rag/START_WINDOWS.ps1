$ErrorActionPreference = "Stop"
$ProjectRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $ProjectRoot
$Python = Join-Path $ProjectRoot ".venv\Scripts\python.exe"
if (-not (Test-Path $Python)) {
    throw "The environment is not installed. Run: powershell -NoProfile -ExecutionPolicy Bypass -File .\INSTALL_WINDOWS.ps1"
}
if (-not (Test-Path ".env")) { Copy-Item ".env.example" ".env" }
if (-not (Test-Path "data")) { New-Item -ItemType Directory -Path "data" | Out-Null }
Write-Host "Starting Lead Engine — Hybrid RAG at http://127.0.0.1:8787" -ForegroundColor Green
Write-Host "Keep this terminal open. Press Ctrl+C to stop the server." -ForegroundColor Yellow
Write-Host "After the server starts, open http://127.0.0.1:8787 in Chrome or Edge." -ForegroundColor Cyan
& $Python -m uvicorn app.main:app --host 127.0.0.1 --port 8787
