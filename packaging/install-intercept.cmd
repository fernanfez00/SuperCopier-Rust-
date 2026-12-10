@echo off
rem Instala la extension de shell que intercepta copiar/mover del Explorador (usuario actual)
"%~dp0supercopier-gui.exe" --install-intercept
if errorlevel 1 (echo No se pudo instalar. Comprueba que supercopier_shellext.dll esta junto al programa.) else (echo Interceptacion instalada. Cierra y reabre las ventanas del Explorador.)
pause
