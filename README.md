# `versioninfo_extract`

<img width="64" "resources/logos/app.png" />

a quick information extractor from VersionInfo block in Windows binary files.

<hr/>

I needed to update AutoHotKey,  
the release had no uniformed "same name artifact",  
but had the version as part of the filename,  
at least it matched the release name.

as I don't use Github API,  
`curl` and `HEAD` request, to the `releases/latest`,  
would let the URL redirect to the end-release, the version can be extracted from the release-name (with a little string manipulation (and switching / with \ with lets the URL be parsed as `folder\file`..)

```cmd
@echo off
chcp 65001 1>nul 2>nul
pushd "%~dp0"

::-----------------------------------------------
set "EXIT_CODE="
set "LATEST_RELEASE_VERSION="
for /F "usebackq delims=" %%E IN (`call "curl.exe" --disable --silent --head --ipv4 --max-redirs 1 --location --output nul --write-out "%%{url_effective}" --url "https://github.com/AutoHotkey/AutoHotkey/releases/latest" 2^>nul`) do (
  set "EXIT_CODE=%ErrorLevel%"
  set "LATEST_RELEASE_VERSION=%%E"

  goto EXIT_LOOP_LATEST_RELEASE_VERSION
)
:EXIT_LOOP_LATEST_RELEASE_VERSION

if ["%EXIT_CODE%"] neq ["0"] ( 
  echo [ERROR] could not download latest release. 1>&2
  goto END
)

::--- remove '/' suffix if any, extract last part, remove 'v' prefix if any. result is just the version.
set "LATEST_RELEASE_VERSION=%LATEST_RELEASE_VERSION:/=\%"
set "LATEST_RELEASE_VERSION=%LATEST_RELEASE_VERSION%###"
set "LATEST_RELEASE_VERSION=%LATEST_RELEASE_VERSION:\###=%"
set "LATEST_RELEASE_VERSION=%LATEST_RELEASE_VERSION:###=%"
for %%A in ("%LATEST_RELEASE_VERSION%") do ( set "LATEST_RELEASE_VERSION=%%~nxA" )
set "LATEST_RELEASE_VERSION=###%LATEST_RELEASE_VERSION%"
set "LATEST_RELEASE_VERSION=%LATEST_RELEASE_VERSION:###v=%"
set "LATEST_RELEASE_VERSION=%LATEST_RELEASE_VERSION:###=%"

echo %LATEST_RELEASE_VERSION%
```

now all I have do to to avoid simply downloading again and again is to check the current version of  
`AutoHotkey32.exe` (or `AutoHotkey64.exe`), but I just noticed it has no such option,  
at least the exe files had VersionInfo with that meta-data.  

normally I'll do it manually with ResourceHacker (sometimes even file properties will do).  

<img width="300" "resources/logos/resourcehacker.png" />

as for Windows API:
- `StringFileInfo` BLOCK statement - https://learn.microsoft.com/en-us/windows/win32/menurc/stringfileinfo-block
- `StringTable` structure - https://learn.microsoft.com/en-us/windows/win32/menurc/stringtable
- `VS_VERSIONINFO` structure - https://learn.microsoft.com/en-us/windows/win32/menurc/vs-versioninfo
- `VerQueryValueW` function (`winver.h`) - https://learn.microsoft.com/en-us/windows/win32/api/winver/nf-winver-verqueryvaluew
- `GetFileVersionInfoExW` function (`winver.h`) - https://learn.microsoft.com/en-us/windows/win32/api/winver/nf-winver-getfileversioninfoexw
- `GetFileVersionInfoSizeExW` function (`winver.h`) - https://learn.microsoft.com/en-us/windows/win32/api/winver/nf-winver-getfileversioninfosizeexw

the `Ex` version supports two flags `FILE_VER_GET_LOCALISED` and `FILE_VER_GET_NEUTRAL` to help with translated resources, it supports (external) MUI file.

<hr/>

it seems like a good idea to implement this as a simple client application (`cli`) for future scripts.  
currently, only supported on Windows, but I assume `libc` or raw binary inspection would be possible in any OS.


