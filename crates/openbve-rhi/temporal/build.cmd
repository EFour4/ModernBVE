@echo off
setlocal
call "%~1\VC\Auxiliary\Build\vcvars64.bat" >nul
if errorlevel 1 exit /b 1
cl /nologo /std:c++20 /utf-8 /EHsc /O2 /MT /LD /W4 /I"%~3" /I"%~4\include" /I"%~5\ffx-api\include" "%~2\bridge.cpp" /Fo"%~3\bridge.obj" /link /OUT:"%~6\ModernBVETemporal.dll" /IMPLIB:"%~3\bridge.lib" "%~4\lib\x64\sl.interposer.lib" d3d12.lib dxgi.lib
