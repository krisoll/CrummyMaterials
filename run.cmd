@echo off
setlocal
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0run.ps1" %*
set "PBR_EXIT=%ERRORLEVEL%"
if not "%PBR_EXIT%"=="0" (
  echo.
  echo PBR Studio exited with code %PBR_EXIT%.
  if not defined PBR_NO_PAUSE pause
)
exit /b %PBR_EXIT%
