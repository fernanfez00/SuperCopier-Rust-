@echo off
rem Añade "Copiar/Cortar/Pegar con SuperCopier" al menu contextual del Explorador (solo usuario actual)
"%~dp0supercopier-gui.exe" --install-shell
if errorlevel 1 (echo No se pudo instalar.) else (echo Menu contextual instalado.)
pause
