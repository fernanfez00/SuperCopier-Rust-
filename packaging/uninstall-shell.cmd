@echo off
rem Quita las entradas del menu contextual del Explorador
"%~dp0supercopier-gui.exe" --uninstall-shell
if errorlevel 1 (echo No se pudo quitar.) else (echo Menu contextual eliminado.)
pause
