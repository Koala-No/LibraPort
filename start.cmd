@echo off
setlocal
cd /d "%~dp0"
if exist libraport.exe (
  .\libraport.exe serve
  if errorlevel 1 pause
  exit /b
)
if not exist web\dist\index.html (
  call pnpm --dir web install --frozen-lockfile || exit /b 1
  call pnpm --dir web build || exit /b 1
)
if not exist target\debug\libraport.exe cargo build --locked --bin libraport || exit /b 1
target\debug\libraport.exe serve
if errorlevel 1 pause
