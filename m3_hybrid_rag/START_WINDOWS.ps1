$ErrorActionPreference = "Stop"
$ProjectRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location -LiteralPath $ProjectRoot
$Python = Join-Path $ProjectRoot ".venv\Scripts\python.exe"

if (-not (Test-Path -LiteralPath $Python)) {
    throw "The Python environment is missing. Run .\INSTALL_WINDOWS.ps1 first."
}
if (-not (Test-Path -LiteralPath ".env")) {
    Copy-Item -LiteralPath ".env.example" -Destination ".env"
}
if (-not (Test-Path -LiteralPath "data")) {
    New-Item -ItemType Directory -Path "data" | Out-Null
}

$listeners = Get-NetTCPConnection -LocalPort 8787 -State Listen -ErrorAction SilentlyContinue
if ($listeners) {
    $owners = @($listeners | Select-Object -ExpandProperty OwningProcess -Unique)
    Write-Host "Port 8787 is already in use. Existing process IDs: $($owners -join ', ')" -ForegroundColor Yellow
    Write-Host "Open http://127.0.0.1:8787 or stop the existing server before restarting." -ForegroundColor Yellow
    exit 2
}

Write-Host "Starting Lead Engine at http://127.0.0.1:8787" -ForegroundColor Green
Write-Host "Keep this terminal open. Press Ctrl+C to stop the server." -ForegroundColor Yellow
& $Python -m uvicorn app.main:app --host 127.0.0.1 --port 8787
