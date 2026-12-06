@echo off
setlocal EnableExtensions

cd /d "%~dp0"
title Fonix Launcher

:menu
cls
echo.
echo ============================================
echo            FONIX LAUNCHER
echo ============================================
echo.
echo   1. Install  (dependencies, UI build, runtimes)
echo   2. Run
echo   3. Install and Run
echo   4. Website (install + dev server)
echo   0. Exit
echo.
set "choice="
set /p choice=Select an option:

if "%choice%"=="1" goto install
if "%choice%"=="2" goto run
if "%choice%"=="3" goto install_run
if "%choice%"=="4" goto website
if "%choice%"=="0" goto exit
echo.
echo Invalid option.
timeout /t 2 >nul
goto menu

:check_node
where node >nul 2>nul
if errorlevel 1 (
  echo [ERROR] Node.js is not installed or not in PATH. Install Node 20+ from https://nodejs.org
  pause
  exit /b 1
)
exit /b 0

:ensure_uv
rem uv builds the Python venvs (voice / computer). Try to install it if missing.
where uv >nul 2>nul
if not errorlevel 1 exit /b 0
if exist "%USERPROFILE%\.local\bin\uv.exe" exit /b 0
if exist "%LOCALAPPDATA%\Microsoft\WinGet\Links\uv.exe" exit /b 0
echo [INFO] uv not found. Installing via winget...
winget install --id astral-sh.uv -e --accept-package-agreements --accept-source-agreements
exit /b 0

:install
call :check_node
if errorlevel 1 goto menu
call :ensure_uv

echo.
echo [1/5] Installing app dependencies...
call npm install
if errorlevel 1 goto install_fail

echo.
echo [2/5] Installing UI dependencies...
call npm --prefix "Desktop UI" install
if errorlevel 1 goto install_fail

echo.
echo [INFO] Verifying Rust^/Cargo (Tauri)...
call :ensure_rust
if errorlevel 1 goto install_fail

echo.
echo [3/5] Building UI...
call npm run build:ui
if errorlevel 1 goto install_fail

echo.
echo [4/5] Preparing Python runtimes (first run downloads packages, can take a while)...
call node scripts\start.js python-runtime
if errorlevel 1 goto install_fail
call node scripts\start.js python-embed
if errorlevel 1 goto install_fail
call node scripts\start.js voice-runtime --if-missing
if errorlevel 1 goto install_fail
call node scripts\start.js computer-runtime --if-missing
if errorlevel 1 goto install_fail

echo.
echo [5/5] Precompiling Python bytecode...
call node scripts\start.js bytecode
if errorlevel 1 goto install_fail

echo.
echo [OK] Install complete.
if "%~1"=="return" exit /b 0
pause
goto menu

:install_fail
echo.
echo [ERROR] Install step failed. See the messages above.
pause
if "%~1"=="return" exit /b 1
goto menu

:ensure_rust
rem Tauri dev run needs cargo (Rust) + a C linker (MinGW). Add the usual
rem winget/rustup locations even if this terminal predates the installs.
if exist "%USERPROFILE%\.cargo\bin\cargo.exe" set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
where cargo >nul 2>nul
if not errorlevel 1 exit /b 0
echo [ERROR] Rust^/cargo not found. Install https://rustup.rs and MinGW
echo         ^(winget install BrechtSanders.WinLibs.POSIX.UCRT^), then reopen this launcher.
exit /b 1

:run
call :check_node
if errorlevel 1 goto menu
call :ensure_rust
if errorlevel 1 (
  pause
  goto menu
)
echo.
echo Starting Fonix...
call npm start
pause
goto menu

:install_run
call :install return
if errorlevel 1 goto menu
goto run

:website
call :check_node
if errorlevel 1 goto menu
if not exist "Fonix Ai Webside\package.json" (
  echo [ERROR] "Fonix Ai Webside" folder not found.
  pause
  goto menu
)
pushd "Fonix Ai Webside"
if not exist node_modules call npm install
call npm run dev
popd
pause
goto menu

:exit
echo Goodbye.
endlocal
exit /b 0
