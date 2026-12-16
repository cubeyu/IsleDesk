@echo off
setlocal
rem IsleDesk 卸载：杀进程 → 删安装目录 → 删快捷方式 → 删 %APPDATA%\IsleDesk → 清历史自启值。
rem 目标：跑完零残留。

echo [1/5] 结束进程
taskkill /IM isled.exe /F >nul 2>&1
taskkill /IM isled-shell.exe /F >nul 2>&1

echo [2/5] 删除安装目录
if exist "%LOCALAPPDATA%\IsleDesk" rmdir /s /q "%LOCALAPPDATA%\IsleDesk"

echo [3/5] 删除快捷方式
if exist "%APPDATA%\Microsoft\Windows\Start Menu\Programs\IsleDesk.lnk" del /f /q "%APPDATA%\Microsoft\Windows\Start Menu\Programs\IsleDesk.lnk"

echo [4/5] 删除配置与图标缓存
if exist "%APPDATA%\IsleDesk" rmdir /s /q "%APPDATA%\IsleDesk"

echo [5/5] 清理历史版本可能留下的自启值（只删不写）
reg delete "HKCU\Software\Microsoft\Windows\CurrentVersion\Run" /v IsleDesk /f >nul 2>&1

echo.
echo 卸载完成。若任务栏没有恢复，跑一次 explorer.exe 即可。
exit /b 0