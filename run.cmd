@echo off
setlocal
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0run.ps1" %*
set "CRUMMY_EXIT=%ERRORLEVEL%"
if not "%CRUMMY_EXIT%"=="0" (
  echo.
  echo CrummyMaterials exited with code %CRUMMY_EXIT%.
  if not defined CRUMMY_NO_PAUSE pause
)
exit /b %CRUMMY_EXIT%
