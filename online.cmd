@echo off
REM Cueva en linea: usa el Funnel de Tailscale ya configurado (443 -> 127.0.0.1:8890)
REM Puerto 8890: fuera del rango 8880-8889 que escanea Amparo, para que
REM una instancia previa de Amparo nunca ocupe el lugar de Cueva.
REM Si ya hay una instancia escuchando en el puerto, no arranca otra.
netstat -ano | findstr ":8890" | findstr "LISTENING" >nul && exit /b 0

set PORT=8890
set NO_OPEN=1
set PUBLIC_URL=https://desktop-ljismo3.tail07425b.ts.net
set TTL_DAYS=7
set CACHE_SECONDS=604800
cd /d "%~dp0"
"%~dp0target\release\cueva.exe" >> "%~dp0cueva.log" 2>&1
