@echo off
perl %* no-sm3 no-sm4
exit /b %errorlevel%
