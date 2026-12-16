@echo off
setlocal EnableDelayedExpansion
title TAILSCALE-TUNNEL
cd /d "%~dp0"

REM =====================================================================
REM  CONFIG  -  para sumar otra app: copiar el bloque APPn, cambiar los
REM  valores y subir APP_COUNT. (Funnel solo acepta 443, 8443 y 10000.)
REM  CMD = script .cmd/.bat que la inicia (ej: online.cmd)
REM  EXE = ejecutable directo (si la app no tiene script de arranque)
REM  OPEN = 1 abre el navegador con la URL / 0 no lo abre
REM =====================================================================
set "APP_COUNT=2"

REM --- APP 1: Cueva (puerto 8880, HTTPS 443) ---
set "APP1_NAME=Cueva"
set "APP1_URL=https://desktop-ljismo3.tail07425b.ts.net"
set "APP1_HTTPS=443"
set "APP1_PORT=8880"
set "APP1_CMD=C:\Users\July\Documents\cueva\cueva\online.cmd"
set "APP1_EXE="
set "APP1_KEY=C:\Users\July\Documents\cueva\cueva\compartidos\.key"
set "APP1_OPEN=1"

REM --- APP 2: Amparo (puerto 8881, HTTPS 8443) ---
REM Amparo elige el primer puerto libre de 8880-8889: con Cueva en 8880
REM le toca 8881. Abre su propia ventana, por eso OPEN=0.
set "APP2_NAME=Amparo"
set "APP2_URL=https://desktop-ljismo3.tail07425b.ts.net:8443"
set "APP2_HTTPS=8443"
set "APP2_PORT=8881"
set "APP2_CMD="
set "APP2_EXE=C:\Users\July\Desktop\xza\target\release\amparo.exe"
set "APP2_KEY="
set "APP2_OPEN=0"

REM =====================================================================

echo.
echo ============================================
echo    TAILSCALE-TUNNEL
echo ============================================
echo.

where tailscale >nul 2>&1
if errorlevel 1 (
  echo [X] Tailscale no esta instalado o no esta en el PATH.
  goto :end
)

tailscale status >nul 2>&1
if errorlevel 1 (
  echo [*] Tailscale desconectado. Conectando...
  tailscale up
  tailscale status >nul 2>&1
  if errorlevel 1 (
    echo [X] No se pudo conectar Tailscale. Abri la app y autorizala.
    goto :end
  )
)

for /l %%I in (1,1,%APP_COUNT%) do call :app %%I
goto :end

REM ---------------------------------------------------------------------
:app
set "N=%~1"
call set "NAME=%%APP%N%_NAME%%"
call set "URL=%%APP%N%_URL%%"
call set "HTTPS=%%APP%N%_HTTPS%%"
call set "PORT=%%APP%N%_PORT%%"
call set "CMD=%%APP%N%_CMD%%"
call set "EXE=%%APP%N%_EXE%%"
call set "KEYF=%%APP%N%_KEY%%"
call set "OPEN=%%APP%N%_OPEN%%"

echo --- !NAME! ---

REM 1) tunel: reafirma que el puerto publico apunte a la app (idempotente)
tailscale funnel --bg --https=!HTTPS! http://127.0.0.1:!PORT! >nul 2>&1
if errorlevel 1 echo [!] No se pudo confirmar el tunel; mira "tailscale funnel status".

REM 2) app: si el puerto ya escucha no la arranca de nuevo
call :listening !PORT!
if !errorlevel! equ 0 (
  echo [=] Ya estaba corriendo en el puerto !PORT!.
) else (
  if defined EXE if exist "!EXE!" (
    echo [*] Iniciando !NAME! ...
    for %%F in ("!EXE!") do set "EXEDIR=%%~dpF"
    start "" /D "!EXEDIR!" "!EXE!"
    call :waitport !PORT!
    if !errorlevel! neq 0 (
      echo [X] !NAME! no respondio en el puerto !PORT!.
      goto :app_end
    )
  ) else if defined CMD if exist "!CMD!" (
    echo [*] Iniciando !NAME! ...
    start "!NAME!" /min cmd /c ""!CMD!""
    call :waitport !PORT!
    if !errorlevel! neq 0 (
      echo [X] !NAME! no respondio en el puerto !PORT!.
      goto :app_end
    )
  ) else (
    echo [X] No encontre CMD ni EXE para !NAME!.
    goto :app_end
  )
)

REM 3) url: si la app usa clave en el path, se agrega
if defined KEYF if exist "!KEYF!" (
  set "APPKEY="
  for /f "usebackq delims=" %%K in ("!KEYF!") do set "APPKEY=%%K"
  if defined APPKEY set "URL=!URL!/!APPKEY!"
)

echo.
echo   URL online: !URL!
echo.
if not defined NO_BROWSER if not "!OPEN!"=="0" start "" "!URL!"

:app_end
echo.
exit /b 0

REM ---------------------------------------------------------------------
:listening
netstat -ano | findstr /C:":%~1 " | findstr /C:"LISTENING" >nul
exit /b %errorlevel%

:waitport
for /l %%T in (1,1,20) do (
  call :listening %~1
  if !errorlevel! equ 0 exit /b 0
  ping -n 2 127.0.0.1 >nul
)
exit /b 1

:end
echo.
if not defined NO_PAUSE pause
endlocal
exit /b 0
