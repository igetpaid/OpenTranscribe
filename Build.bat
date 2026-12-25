@echo off
setlocal enabledelayedexpansion
title Open Transcribe Build
cd /d "%~dp0"

set "ROOT=%~dp0"
set "EXE=%ROOT%desktop\src-tauri\target\release\OpenTranscribe.exe"
set "MCPEXE=%ROOT%desktop\src-tauri\target\release\OpenTranscribe-mcp.exe"
set "CLIPEXE=%ROOT%desktop\src-tauri\target\release\OpenTranscribe-cli.exe"
set "VENVPY=%ROOT%engine\.venv\Scripts\python.exe"
set "ENGINEEXE=%ROOT%engine\OpenTranscribe-engine.exe"
set "DIST=%ROOT%engine\dist\OpenTranscribe-engine"

echo ========================================
echo   Open Transcribe - Build and Deploy
echo ========================================

if not exist "%VENVPY%" (
    echo [ERROR] venv python not found
    goto :fail
)

echo.
echo [1/8] Killing running Open Transcribe processes so files are never locked...
taskkill /IM OpenTranscribe.exe /F >nul 2>&1
taskkill /IM OpenTranscribe-engine.exe /F >nul 2>&1
taskkill /IM boltun.exe /F >nul 2>&1
taskkill /IM boltun-engine.exe /F >nul 2>&1
timeout /t 1 /nobreak >nul

echo.
echo [2/8] Building engine with PyInstaller...
cd /d "%ROOT%engine"
"%VENVPY%" -m PyInstaller OpenTranscribe-engine.spec --noconfirm --clean
if errorlevel 1 goto :fail
if not exist "%DIST%\OpenTranscribe-engine.exe" (
    echo [ERROR] engine dist missing
    goto :fail
)

echo.
echo [3/8] Deploying engine and verifying it...
if exist "%ROOT%engine\_internal" rmdir /s /q "%ROOT%engine\_internal"
if exist "%ENGINEEXE%" del /q "%ENGINEEXE%"
xcopy /E /I /Y "%DIST%\*" "%ROOT%engine\" >nul
if errorlevel 1 (
    echo [ERROR] engine copy failed
    goto :fail
)
"%VENVPY%" "%ROOT%engine\verify_engine.py" "%ENGINEEXE%" "%ROOT%engine"
if errorlevel 1 (
    echo [ERROR] engine verification failed
    goto :fail
)
echo   Packing engine runtime (_internal) for installer...
"%VENVPY%" -c "import os, zipfile; d=r'%DIST%'; src=os.path.join(d,'_internal'); dst=os.path.join(d,'_internal.zip'); z=zipfile.ZipFile(dst,'w',zipfile.ZIP_DEFLATED,compresslevel=6); [z.write(os.path.join(r,f), os.path.relpath(os.path.join(r,f), d)) for r,ds,fs in os.walk(src) for f in fs]; z.close()"
if errorlevel 1 (
    echo [ERROR] engine runtime packing failed
    goto :fail
)
if not exist "%DIST%\_internal.zip" (
    echo [ERROR] engine runtime archive missing
    goto :fail
)

echo.
echo [4/8] Verifying Neo assets (SHA-256)...
powershell -NoProfile -ExecutionPolicy Bypass -File "%ROOT%engine\neo\verify.ps1"
if errorlevel 1 (
    echo [ERROR] Neo asset verification failed
    goto :fail
)

echo.
echo [5/8] Installing node deps and building the app...
cd /d "%ROOT%desktop"
call npm install
if errorlevel 1 (
    echo [ERROR] npm install failed
    goto :fail
)
call npm run build
if errorlevel 1 (
    echo [ERROR] frontend build failed
    goto :fail
)
cd /d "%ROOT%desktop\src-tauri"
cargo build --release --bins
if errorlevel 1 (
    echo [ERROR] Rust build failed
    goto :fail
)
cd /d "%ROOT%desktop"
call npx tauri bundle --bundles nsis
if errorlevel 1 (
    echo [ERROR] app bundle failed
    goto :fail
)
if not exist "%EXE%" (
    echo [ERROR] release exe missing
    goto :fail
)
if not exist "%MCPEXE%" (
    echo [ERROR] MCP bridge exe missing after build
    goto :fail
)
if not exist "%CLIPEXE%" (
    echo [ERROR] CLI bridge exe missing after build
    goto :fail
)

echo.
echo [6/8] Deploying OpenTranscribe.exe, OpenTranscribe-mcp.exe and OpenTranscribe-cli.exe to project root...
copy /Y "%EXE%" "%ROOT%OpenTranscribe.exe" >nul
if errorlevel 1 (
    echo [ERROR] deploy copy failed
    goto :fail
)
copy /Y "%MCPEXE%" "%ROOT%OpenTranscribe-mcp.exe" >nul
if errorlevel 1 (
    echo [ERROR] MCP bridge deploy copy failed
    goto :fail
)
copy /Y "%CLIPEXE%" "%ROOT%OpenTranscribe-cli.exe" >nul
if errorlevel 1 (
    echo [ERROR] CLI bridge deploy copy failed
    goto :fail
)
if not exist "%ROOT%OpenTranscribe.exe" (
    echo [ERROR] root OpenTranscribe.exe missing after copy
    goto :fail
)

echo.
echo [7/8] Ensuring the desktop shortcut points to the root exe...
powershell -NoProfile -Command "$ws = New-Object -ComObject WScript.Shell; $p = Join-Path ([Environment]::GetFolderPath('Desktop')) 'Open Transcribe.lnk'; $sc = $ws.CreateShortcut($p); $sc.TargetPath = '%ROOT%OpenTranscribe.exe'; $sc.WorkingDirectory = '%ROOT%'; $sc.Description = 'Open Transcribe'; $sc.Save()"
if errorlevel 1 (
    echo [WARN] shortcut recreate failed - check it manually
)

echo.
echo [8/8] Done.
echo   app     : %ROOT%OpenTranscribe.exe
echo   mcp     : %ROOT%OpenTranscribe-mcp.exe
echo   cli     : %ROOT%OpenTranscribe-cli.exe
echo   engine  : %ENGINEEXE%
echo   shortcut: Desktop\Open Transcribe.lnk
echo.
echo ========================================
echo   BUILD OK
echo ========================================
goto :finish

:fail
echo.
echo   ###########################################
echo   # BUILD FAILED - see the messages above   #
echo   ###########################################
pause
exit /b 1

:finish
start "" /D "%ROOT%" "%ROOT%OpenTranscribe.exe" >nul 2>&1
if "%1"=="--ci" exit /b 0
pause