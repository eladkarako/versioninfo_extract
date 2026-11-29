# `versioninfo_extract`

<img src="resources/logos/app.png" />

extracts a value from binary file `VersionInfo` (mostly `StringFileInfo`) section. it supports multiple languages (native and MUI).

<br/>
<hr/>
<br/>

## 👇  download (direct URLs - latest release)

- [![](resources/logos/64.png)![](resources/logos/windows.png)x86_64-pc-windows-msvc.zip](https://github.com/eladkarako/close_virtual_desktop_win/releases/latest/download/x86_64-pc-windows-msvc.zip)
- [![](resources/logos/aarch64.png)![](resources/logos/windows.png)aarch64-pc-windows-msvc.zip](https://github.com/eladkarako/close_virtual_desktop_win/releases/latest/download/aarch64-pc-windows-msvc.zip)
- [![](resources/logos/32.png)![](resources/logos/windows.png)i686-pc-windows-msvc.zip](https://github.com/eladkarako/close_virtual_desktop_win/releases/latest/download/i686-pc-windows-msvc.zip)
- [![](resources/logos/txt.png)version.txt](https://github.com/eladkarako/close_virtual_desktop_win/releases/latest/download/version.txt)
- [![](resources/logos/txt.png)changelog.txt](https://github.com/eladkarako/close_virtual_desktop_win/releases/latest/download/changelog.txt)

<hr/>
<br/>


### in more detail..

`versioninfo_extract` is a small command-line client that reads the `VS_VERSIONINFO` resource of a PE file (`.exe`, `.dll`, `.ocx`, ...) and prints one `StringFileInfo` value, such as `FileVersion` or `ProductVersion`. It understands multiple translations and MUI (Multilingual User Interface) satellite resources (mostly handled by the OS. those files are placed in dedicated folders such as `en-US` in same path as the program or in other system folders), and it can list every translation so a script can choose one.

written in Rust, safely wraps Windows API and works from a worker thread. targets Windows OS only.

<hr/>

## Why this exists (the root cause)

The AutoHotkey project publishes its releases with no uniform "same name" artifact. The filename of the download contains the version, for example `AutoHotkey_2.0.33.zip`, but the file inside the archive changes name from release to release. The only stable thing is the release name itself, which matches the version.

The usual way to find the latest release is the GitHub API, but I do not use it. Instead, a `curl --head` request to `https://github.com/AutoHotkey/AutoHotkey/releases/latest` returns a redirect (`302`) to the tagged release page, and `--write-out "%{url_effective}"` gives the final URL. The version can be recovered from the last path segment with some string manipulation. Swapping `/` for `\` lets the URL be handled as `folder\file` by the `cmd` modifiers `%~nxA`, which return the name and extension of the last segment, and a `v` prefix is then stripped.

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


That solves "what is the latest version", but not "what version do I already have on disk". The AutoHotkey executables (`AutoHotkey32.exe`, `AutoHotkey64.exe`) have no `--version` switch. They do, however, carry a `VersionInfo` resource with `FileVersion` and `ProductVersion` in their `StringFileInfo` block. Normally that gets read by hand with ResourceHacker (https://angusj.com/resourcehacker/), or through the Explorer Properties dialog (which is limited, it doesn't shows `comments` for example).

<img src="resources/logos/resourcehacker.png" />

<img src="resources/logos/explorer_file_properties.png" />

 Scripting it means calling the Win32 version API directly, which is what this project does.

The relevant Windows API surface is:

- `StringFileInfo` block: https://learn.microsoft.com/en-us/windows/win32/menurc/stringfileinfo-block
- `StringTable` structure: https://learn.microsoft.com/en-us/windows/win32/menurc/stringtable
- `VS_VERSIONINFO` structure: https://learn.microsoft.com/en-us/windows/win32/menurc/vs-versioninfo
- `VerQueryValueW` (`winver.h`): https://learn.microsoft.com/en-us/windows/win32/api/winver/nf-winver-verqueryvaluew
- `GetFileVersionInfoExW` (`winver.h`): https://learn.microsoft.com/en-us/windows/win32/api/winver/nf-winver-getfileversioninfoexw
- `GetFileVersionInfoSizeExW` (`winver.h`): https://learn.microsoft.com/en-us/windows/win32/api/winver/nf-winver-getfileversioninfosizeexw

The `Ex` variants accept two flags that matter for translated resources:

| Flag                     | Value  | Meaning                                                      |
|--------------------------|--------|--------------------------------------------------------------|
| `FILE_VER_GET_LOCALISED` | `0x01` | Return the localised resources, including external MUI files |
| `FILE_VER_GET_NEUTRAL`   | `0x02` | Return the language-neutral resources embedded in the binary |

This tool queries both and merges the results.

<hr/>

## Features

- Reads any `StringFileInfo` key, with known keys matched case-insensitively (`filedescription` becomes `FileDescription`). Unknown keys are passed through unchanged.
- Queries both localised (MUI) and neutral resources in a single run.
- Lists every translation with language name, locale tag, code page, and retrieval mode.
- Ranks translations so that a preferred one comes first, which is what the default output prints.
- Converts `FileVersion` and `ProductVersion` to a numeric `a.b.c.d` form from `VS_FIXEDFILEINFO`, or trims them to `a.b.c`.
- Validates UTF-16 strings, `VS_FIXEDFILEINFO` signatures, and buffer bounds, so a malformed binary produces an error rather than undefined behaviour.
- Uses a worker thread for version resource collection and `panic = "abort"` in the release profile.

<hr/>

## Installation

Download the zip for your architecture from the latest release and extract `versioninfo_extract.exe` somewhere on your `PATH`.

```cmd
curl.exe --location --output versioninfo_extract.zip --url "https://github.com/eladkarako/versioninfo_extract/releases/latest/download/x86_64-pc-windows-msvc.zip"
tar.exe -xf versioninfo_extract.zip
```

<hr/>

To build from source:

```cmd
git clone https://github.com/eladkarako/versioninfo_extract
cd versioninfo_extract
cargo build --release --target x86_64-pc-windows-msvc
```

The release profile enables `lto = true`, `codegen-units = 1`, `opt-level = 3`, `strip = true`, and `panic = "abort"`.

<hr/>

## Supported platforms

| Target                    | Status                                          |
|---------------------------|-------------------------------------------------|
| `x86_64-pc-windows-msvc`  | Supported                                       |
| `i686-pc-windows-msvc`    | Supported                                       |
| `aarch64-pc-windows-msvc` | Supported                                       |
| Other OSes                | Not supported (the crate is `#![cfg(windows)]`) |

for building I've set the minimum Rust version to **1.93.0**, edition **2024** but that's mostly just for standards.

<hr/>

## Usage

```
versioninfo_extract --key <KEY> <FILE> [OPTIONS]
```

<hr/>

### Help output

```
extracts a value from binary file VersionInfo-StringFileInfo section. it supports multiple languages (native and MUI).

Usage: 

Arguments:
  <FILE>
          Path to the binary file to read.
          
          Any PE image that contains a version resource is supported, including `.exe`, `.dll`, `.sys`, `.ocx`, and `.cpl` files.

Options:
      --key <KEY>
          The VersionInfo string key to read.
          
          Common keys include `FileVersion`, `ProductVersion`, `ProductName`, `CompanyName`, `FileDescription`, `OriginalFilename`, `LegalCopyright`, and `Comments`. Known keys are matched case-insensitively and normalized to their standard spelling. Any other value is passed through unchanged, so custom keys also work.

      --query-multi-language
          Print every matching translation as a tab-separated table.
          
          Each row has these columns: `is-prefered`, `is-same-as-user`, `type`, `code`, `language-name`, `language-tag`, and `value`. Rows are sorted with preferred entries first. `--limit-number` still applies.

      --query-number-of-results
          Print only the number of matching translations, then exit.
          
          The count covers localized and neutral resources combined, so the same language may be counted twice if it appears in both.

      --limit-number <N|all>
          Maximum number of rows to print in `--query-multi-language` mode.
          
          Accepts a positive integer, `all`, or any value of zero or less, which is treated as unlimited. This setting does not affect the default single-value output, which always prints the top result.
          
          [default: 1]

      --prefer-mui
          Rank localized (MUI) resources above neutral ones.
          
          Localized resources are the translated strings stored in MUI satellite files. Use this when you want the language-specific version of the metadata.

      --prefer-native
          Rank language-neutral resources above localized ones.
          
          Neutral resources are the strings embedded directly in the file itself, independent of any MUI satellite files.

      --prefer-same
          Rank translations that match one of the user's preferred UI languages higher.
          
          The user's languages come from Windows display language settings, for example `en-US` or `fr-FR`.

      --prefer-code <ID>
          Rank a specific language ID higher. This option can be repeated.
          
          Accepts a decimal value (`1033`) or a hexadecimal value with a `0x` prefix (`0x0409`). For example, `0x0409` is `en-US`.

      --prefer-language <NAME_OR_TAG>
          Rank a language higher by display name or BCP-47 tag. This option can be repeated.
          
          Matching is case-insensitive. Use either the Windows display name, such as `English (United States)`, or the tag, such as `en-US`.

      --from-numeric-version
          Print `FileVersion` or `ProductVersion` as the numeric fixed version.
          
          Reads the `VS_FIXEDFILEINFO` structure and formats it as four dot-separated numbers, such as `26.11.29.0`. This setting has no effect on other keys.

      --ignore-revision
          Drop the fourth component of `FileVersion` or `ProductVersion`.
          
          Keeps only the first three components, so `1.2.3.4` becomes `1.2.3`. This setting has no effect on other keys.

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

<hr/>

### Options in detail

| Option                      | Effect                                                                                                                      |
|-----------------------------|-----------------------------------------------------------------------------------------------------------------------------|
| `--key <KEY>`               | Required. The `StringFileInfo` key to read, for example `FileVersion`, `ProductName`, or `CompanyName`.                     |
| `--query-multi-language`    | Print every translation as a tab-separated table (`TSV` format) instead of a single value.                                  |
| `--query-number-of-results` | Print only the number of translations found.                                                                                |
| `--limit-number <N>`        | Maximum rows printed in `--query-multi-language` mode. Default `1`. `all`, `0`, or any negative number means no limit.      |
| `--prefer-mui`              | Rank localised (MUI) translations first.                                                                                    |
| `--prefer-native`           | Rank neutral (embedded) translations first.                                                                                 |
| `--prefer-same`             | Rank translations whose locale matches one of the user's preferred UI languages (`GetUserPreferredUILanguages`) first.      |
| `--prefer-code <ID>`        | Rank a language ID first. Accepts decimal (`1033`) or hex with `0x` (`0x0409`). Can be repeated.                            |
| `--prefer-language <NAME>`  | Rank a language first by its name (`English (United States)`) or locale tag (`en-US`), case-insensitively. Can be repeated. |
| `--from-numeric-version`    | For `FileVersion` and `ProductVersion` only, replace the string with the numeric value from `VS_FIXEDFILEINFO`.             |
| `--ignore-revision`         | For `FileVersion` and `ProductVersion` only, keep only the first three components (`a.b.c`).                                |

Preference flags do not filter anything. They only reorder the results, so the first row is the one printed in default mode.

<hr/>

### Output modes

**Default.** Prints the value from the first row after ranking. Exit code `0`.

**`--query-number-of-results`.** Prints an integer count of translations found. Exit code `0`.

**`--query-multi-language`.** Prints a header and one row per translation:

```
is-prefered	is-same-as-user	type	code	language-name	language-tag	value
```

Columns:

- `is-prefered`: `true` if any preference flag matched this row.
- `is-same-as-user`: `true` if the locale tag is in the user's preferred UI languages.
- `type`: `localized` or `neutral`.
- `code`: the decimal language ID (LANGID).
- `language-name`: from `VerLanguageNameW`.
- `language-tag`: from `LCIDToLocaleName`, may be empty.
- `value`: the string value, with tabs in-value escaped as `\t`.

The header spells `is-prefered` as the program emits it. Scripts that parse the header should match it exactly.

**Not found.** If no translation contains the key, the program writes `No value found for key: <KEY>` to stderr and exits with `4`.

<hr/>

### Exit codes

| Code | Meaning                                                                              |
|------|--------------------------------------------------------------------------------------|
| `0`  | Success                                                                              |
| `1`  | Error (file not readable, not a PE with version info, invalid argument, API failure) |
| `4`  | Key not found in any translation                                                     |

<hr/>

## Examples

All examples use the current build. Example output values are illustrative and depend on the binary you point at.

<hr/>

### Read the file version of an AutoHotkey executable

```cmd
versioninfo_extract.exe --key FileVersion AutoHotkey64.exe
```

```
2.0.33.0
```

<hr/>

### Read the file version in short form, without the build number

```cmd
versioninfo_extract.exe --key FileVersion --from-numeric-version --ignore-revision AutoHotkey64.exe
```

```
2.0.33
```

`--ignore-revision` only keeps the first three components, so the output is `a.b.c`. `--from-numeric-version` first switches the source to the numeric `VS_FIXEDFILEINFO` value, so the string comparison is against a normalised four-part version.

<hr/>

### Use the version inside a batch script to skip redundant downloads

```cmd
@echo off
pushd "%~dp0"

set "CURRENT_VERSION="
if exist AutoHotkey64.exe (
  for /F "usebackq delims=" %%V in (`versioninfo_extract.exe --key FileVersion --from-numeric-version AutoHotkey64.exe`) do set "CURRENT_VERSION=%%V"
)

echo Installed: %CURRENT_VERSION%
echo Latest:    %LATEST_RELEASE_VERSION%

if "%CURRENT_VERSION%"=="" goto DOWNLOAD
if "%CURRENT_VERSION%"=="%LATEST_RELEASE_VERSION%" (
  echo Already up to date.
  goto END
)

:DOWNLOAD
echo Downloading new release...
rem ...download logic here...

:END
popd
```

`LATEST_RELEASE_VERSION` is expected to come from the redirect-parsing snippet described above.

<hr/>

### Check how many translations a file ships

```cmd
versioninfo_extract.exe --query-number-of-results --key ProductName AutoHotkey64.exe
```

```
2
```

<hr/>

### List every translation of a key

```cmd
versioninfo_extract.exe --query-multi-language --key FileDescription --limit-number all AutoHotkey64.exe
```

```
is-prefered	is-same-as-user	type	code	language-name	language-tag	value
false	false	neutral	0	Language Neutral	 	AutoHotkey
false	false	localized	1033	English (United States)	en-US	AutoHotkey
```

<hr/>

### Show only the translations that match the current user, in the current UI language

```cmd
versioninfo_extract.exe --query-multi-language --key ProductName --prefer-same --limit-number all AutoHotkey64.exe
```

<hr/>

### Force a specific language by numeric ID or hex ID

```cmd
versioninfo_extract.exe --key ProductName --prefer-code 0x0409 AutoHotkey64.exe
versioninfo_extract.exe --key ProductName --prefer-code 1033 AutoHotkey64.exe
```

<hr/>

### Force a specific language by name or locale tag

```cmd
versioninfo_extract.exe --key CompanyName --prefer-language "English (United States)" AutoHotkey64.exe
versioninfo_extract.exe --key CompanyName --prefer-language en-US AutoHotkey64.exe
```

<hr/>

### Prefer MUI resources over embedded ones

```cmd
versioninfo_extract.exe --query-multi-language --key FileDescription --prefer-mui --limit-number all some-app.exe
```

Use `--prefer-native` for the opposite effect.

<hr/>

### Read a key with a non-standard name

Keys not in the known list are passed through as written, so custom `StringFileInfo` entries work too:

```cmd
versioninfo_extract.exe --key "SomeCustomKey" custom.dll
```

<hr/>

## Ranking rules

When several translations exist, they are sorted in this order:

1. Rows matching any preference flag (`--prefer-mui`, `--prefer-native`, `--prefer-same`, `--prefer-code`, `--prefer-language`).
2. Rows whose locale matches the user's preferred UI languages.
3. Language name, case-insensitive.
4. Language ID.
5. Code page.
6. Retrieval mode (`localized` before `neutral`).
7. Value.

This means the default output is deterministic even when the same language appears in both the localised and neutral resources.

<hr/>

## Known limitations

- Windows only. The version API is Win32-specific. Raw PE parsing (for example with `goblin` or `object`) would make a cross-platform version possible, and it is noted as a future option.
- Only `StringFileInfo` string values are read. `VS_FIXEDFILEINFO` is used only by `--from-numeric-version`.
- `--list-types` is mentioned in the help footer but is not implemented in the current source.
- The multi-language header spells `is-prefered` (sic).

<hr/>

## Project layout

```
versioninfo_extract/
├── Cargo.toml          # package metadata, target-specific build-dependencies, release profile
├── build.rs            # embeds Windows resources through winres
├── resources/          # logos used in the old README
└── src/
    ├── main.rs         # clap CLI, ranking, output modes, exit codes
    └── bindings.rs     # raw FFI to version.dll and kernel32.dll, safe wrappers
```

FFI surface:

- `version.dll`: `GetFileVersionInfoSizeExW`, `GetFileVersionInfoExW`, `VerQueryValueW`, `VerLanguageNameW`
- `kernel32.dll`: `GetUserPreferredUILanguages`, `LCIDToLocaleName`

<hr/>

## documentation (based on RustDoc)

https://eladkarako.github.io/versioninfo_extract/versioninfo_extract/index.html

<hr/>

## support

feel free to open a bug report or feature request through 
https://github.com/eladkarako/versioninfo_extract/issues/new

<hr/>

## Roadmap

- Cross-platform raw PE parsing as a fallback when not on Windows.
- `--list-types` to enumerate every supported file type.
- JSON output for scripts.

<hr/>

## License

MIT. See `LICENSE`.


<hr/>
<br/>
<br/>

https://paypal.me/31adkarak0

<br/>