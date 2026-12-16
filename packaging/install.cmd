@echo off
setlocal
rem IsleDesk 安装：只往 %LOCALAPPDATA%\IsleDesk 拷贝文件 + 开始菜单快捷方式。
rem 硬约束：本脚本【不写任何注册表项】、不改系统设置、不设开机自启。
rem 卸载请跑同目录的 uninstall.cmd（跑完零残留）。

set "SRC=%~dp0"
if not exist "%SRC%isled.exe" (
  echo [x] 找不到 isled.exe，请在解压后的目录里运行本脚本。
  exit /b 1
)

set "DEST=%LOCALAPPDATA%\IsleDesk"
set "LINK=%APPDATA%\Microsoft\Windows\Start Menu\Programs\IsleDesk.lnk"

echo [1/3] 复制文件到 %DEST%
if not exist "%DEST%" mkdir "%DEST%" || exit /b 1
copy /y "%SRC%isled.exe" "%DEST%\isled.exe" >nul || exit /b 1
if exist "%SRC%isled-shell.exe" copy /y "%SRC%isled-shell.exe" "%DEST%\isled-shell.exe" >nul

echo [2/3] 创建开始菜单快捷方式
powershell -NoProfile -ExecutionPolicy Bypass -Command ^
  "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('%LINK%'); $s.TargetPath='%DEST%\isled.exe'; $s.WorkingDirectory='%DEST%'; $s.Description='IsleDesk'; $s.Save()" || exit /b 1

echo [3/3] 完成
echo.
echo   启动：  "%DEST%\isled.exe"
echo   退出：  "%DEST%\isled.exe" --quit
echo   卸载：  uninstall.cmd
echo.
echo 注意：本安装器不设开机自启。想开机启动请自行把快捷方式放进 shell:startup。
exit /b 0