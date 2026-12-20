@echo off
setlocal
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1" %*
set "PBR_EXIT=%ERRORLEVEL%"
echo.
if "%PBR_EXIT%"=="0" (
  echo Setup finished. Double-click run.cmd to start PBR Studio.
) else (
  echo Setup failed with code %PBR_EXIT%.
)
if not defined PBR_NO_PAUSE pause
exit /b %PBR_EXIT%
