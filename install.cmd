@echo off
setlocal
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1" %*
set "CRUMMY_EXIT=%ERRORLEVEL%"
echo.
if "%CRUMMY_EXIT%"=="0" (
  echo Setup finished. Double-click run.cmd to start CrummyMaterials.
) else (
  echo Setup failed with code %CRUMMY_EXIT%.
)
if not defined CRUMMY_NO_PAUSE pause
exit /b %CRUMMY_EXIT%
