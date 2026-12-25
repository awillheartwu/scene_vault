@echo off
setlocal
cd /d "%~dp0"

rem Use all available logical CPUs by default with min(16, logical CPUs) Cargo build jobs.
rem The application still keeps its internal background-processing thread limit
rem and runtime affinity restoration (when launched from a pinned environment).
set "PATH=C:\Windows\System32;C:\Program Files\nodejs;%APPDATA%\npm;%USERPROFILE%\.cargo\bin;%PATH%"
set "SCENE_VAULT_DEV_RESTORE_AFFINITY=1"
if defined CARGO_BUILD_JOBS goto :jobs_ready
set "CARGO_BUILD_JOBS=%NUMBER_OF_PROCESSORS%"
if not defined CARGO_BUILD_JOBS set "CARGO_BUILD_JOBS=16"
if %CARGO_BUILD_JOBS% gtr 16 set "CARGO_BUILD_JOBS=16"
:jobs_ready

echo Building Scene Vault with %CARGO_BUILD_JOBS% Cargo build job(s)...
pnpm tauri dev
exit /b %errorlevel%
