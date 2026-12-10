@echo off
rem Para TODOS los usuarios: ejecutar como administrador
"%~dp0supercopier-gui.exe" --install-intercept-all-users
if errorlevel 1 (echo No se pudo instalar. Ejecuta este archivo como administrador.) else (echo Interceptacion instalada para todos los usuarios.)
pause
