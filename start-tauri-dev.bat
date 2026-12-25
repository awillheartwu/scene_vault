@echo off
setlocal
cd /d "%~dp0"

rem Use all available logical CPUs by default with 8 Cargo build jobs.
rem The application still keeps its internal background-processing thread limit
rem and runtime affinity restoration (when launched from a pinned environment).
set "PATH=C:\Windows\System32;C:\Program Files\nodejs;%APPDATA%\npm;%USERPROFILE%\.cargo\bin;%PATH%"
set "SCENE_VAULT_DEV_RESTORE_AFFINITY=1"
if "%CARGO_BUILD_JOBS%"=="" set "CARGO_BUILD_JOBS=8"

echo Building Scene Vault with %CARGO_BUILD_JOBS% Cargo build job(s)...
pnpm tauri dev
exit /b %errorlevel%
