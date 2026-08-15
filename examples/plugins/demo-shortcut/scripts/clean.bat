@echo off
rem 示例脚本：演示 shortcut 插件可执行包内相对路径脚本
rem 写入标记文件（%TEMP%\customtoolbox-demo-bat-ran.txt）便于自动化验证
echo %date% %time% > "%TEMP%\customtoolbox-demo-bat-ran.txt"
