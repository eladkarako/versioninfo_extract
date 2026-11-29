# versioninfo_extract

extract a single value out of a Windows binary's `VersionInfo` resource, in any language the file ships, without a GUI, without the GitHub API, and without ResourceHacker.

<hr/>

`versioninfo_extract` is a small command-line client that reads the `VS_VERSIONINFO` resource of a PE file (`.exe`, `.dll`) and prints one `StringFileInfo` value, such as `FileVersion` or `ProductVersion`. It understands multiple translations and MUI (Multilingual User Interface) satellite resources, and it can list every translation so a script can choose one.

It is written in Rust and currently targets Windows only.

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


That solves "what is the latest version", but not "what version do I already have on disk". The AutoHotkey executables (`AutoHotkey32.exe`, `AutoHotkey64.exe`) have no `--version` switch. They do, however, carry a `VersionInfo` resource with `FileVersion` and `ProductVersion` in their `StringFileInfo` block. Normally that gets read by hand with ResourceHacker, or through the Explorer Properties dialog. Scripting it means calling the Win32 version API directly, which is what this project does.

The relevant Windows API surface is:

- `StringFileInfo` block: https://learn.microsoft.com/en-us/windows/win32/menurc/stringfileinfo-block
- `StringTable` structure: https://learn.microsoft.com/en-us/windows/win32/menurc/stringtable
- `VS_VERSIONINFO` structure: https://learn.microsoft.com/en-us/windows/win32/menurc/vs-versioninfo
- `VerQueryValueW` (`winver.h`): https://learn.microsoft.com/en-us/windows/win32/api/winver/nf-winver-verqueryvaluew
- `GetFileVersionInfoExW` (`winver.h`): https://learn.microsoft.com/en-us/windows/win32/api/winver/nf-winver-getfileversioninfoexw
- `GetFileVersionInfoSizeExW` (`winver.h`): https://learn.microsoft.com/en-us/windows/win32/api/winver/nf-winver-getfileversioninfosizeexw

The `Ex` variants accept two flags that matter for translated resources:

| Flag | Value | Meaning |
|---|---|---|
| `FILE_VER_GET_LOCALISED` | `0x01` | Return the localised resources, including external MUI files |
| `FILE_VER_GET_NEUTRAL` | `0x02` | Return the language-neutral resources embedded in the binary |

This tool queries both and merges the results.

---

## Features

- Reads any `StringFileInfo` key, with known keys matched case-insensitively (`filedescription` becomes `FileDescription`). Unknown keys are passed through unchanged.
- Queries both localised (MUI) and neutral resources in a single run.
- Lists every translation with language name, locale tag, code page, and retrieval mode.
- Ranks translations so that a preferred one comes first, which is what the default output prints.
- Converts `FileVersion` and `ProductVersion` to a numeric `a.b.c.d` form from `VS_FIXEDFILEINFO`, or trims them to `a.b.c`.
- Validates UTF-16 strings, `VS_FIXEDFILEINFO` signatures, and buffer bounds, so a malformed binary produces an error rather than undefined behaviour.
- Uses a worker thread for version resource collection and `panic = "abort"` in the release profile.

---

## Supported platforms

| Target | Status |
|---|---|
| `x86_64-pc-windows-msvc` | Supported |
| `i686-pc-windows-msvc` | Supported |
| `aarch64-pc-windows-msvc` | Supported |
| Other OSes | Not supported (the crate is `#![cfg(windows)]`) |

Minimum Rust version is **1.93.0**, edition **2024**.

---

## Installation

Download the zip for your architecture from the latest release and extract `versioninfo_extract.exe` somewhere on your `PATH`.

```cmd
curl.exe --location --output versioninfo_extract.zip --url "https://github.com/eladkarako/versioninfo_extract/releases/latest/download/x86_64-pc-windows-msvc.zip"
tar.exe -xf versioninfo_extract.zip
```

To build from source:

```cmd
git clone https://github.com/eladkarako/versioninfo_extract
cd versioninfo_extract
cargo build --release --target x86_64-pc-windows-msvc
```

The release profile enables `lto = true`, `codegen-units = 1`, `opt-level = 3`, `strip = true`, and `panic = "abort"`.

---

## Usage

```
versioninfo_extract --key <KEY> <FILE> [OPTIONS]
```

### Help output

```
extracts a value from binary file VersionInfo-StringFileInfo section. it supports multiple languages (native and MUI).

Usage: versioninfo_extract [OPTIONS] --key <KEY> <FILE>

Arguments:
  <FILE>  

Options:
      --key <KEY>                           
      --query-multi-language                
      --query-number-of-results             
      --limit-number <LIMIT_NUMBER>         [default: 1]
      --prefer-mui                          
      --prefer-native                       
      --prefer-same                         
      --prefer-code <PREFER_CODES>          
      --prefer-language <PREFER_LANGUAGES>  
      --from-numeric-version                
      --ignore-revision                     
  -h, --help                                Print help
  -V, --version                             Print version

Repository:    https://github.com/eladkarako/versioninfo_extract
Homepage:      https://github.com/eladkarako/versioninfo_extract
Use --list-types to see every supported file type.
```

### Options in detail

| Option | Effect |
|---|---|
| `--key <KEY>` | Required. The `StringFileInfo` key to read, for example `FileVersion`, `ProductName`, or `CompanyName`. |
| `--query-multi-language` | Print every translation as a tab-separated table instead of a single value. |
| `--query-number-of-results` | Print only the number of translations found. |
| `--limit-number <N>` | Maximum rows printed in `--query-multi-language` mode. Default `1`. `all`, `0`, or any negative number means no limit. |
| `--prefer-mui` | Rank localised (MUI) translations first. |
| `--prefer-native` | Rank neutral (embedded) translations first. |
| `--prefer-same` | Rank translations whose locale matches one of the user's preferred UI languages (`GetUserPreferredUILanguages`) first. |
| `--prefer-code <ID>` | Rank a language ID first. Accepts decimal (`1033`) or hex with `0x` (`0x0409`). Can be repeated. |
| `--prefer-language <NAME>` | Rank a language first by its name (`English (United States)`) or locale tag (`en-US`), case-insensitively. Can be repeated. |
| `--from-numeric-version` | For `FileVersion` and `ProductVersion` only, replace the string with the numeric value from `VS_FIXEDFILEINFO`. |
| `--ignore-revision` | For `FileVersion` and `ProductVersion` only, keep only the first three components (`a.b.c`). |

Preference flags do not filter anything. They only reorder the results, so the first row is the one printed in default mode.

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
- `value`: the string value, with tabs escaped as `\t`.

The header spells `is-prefered` as the program emits it. Scripts that parse the header should match it exactly.

**Not found.** If no translation contains the key, the program writes `No value found for key: <KEY>` to stderr and exits with `4`.

### Exit codes

| Code | Meaning |
|---|---|
| `0` | Success |
| `1` | Error (file not readable, not a PE with version info, invalid argument, API failure) |
| `4` | Key not found in any translation |

---

## Examples

All examples use the current build. Example output values are illustrative and depend on the binary you point at.

### Read the file version of an AutoHotkey executable

```cmd
versioninfo_extract.exe --key FileVersion AutoHotkey64.exe
```

```
2.0.33.0
```

### Read the file version in short form, without the build number

```cmd
versioninfo_extract.exe --key FileVersion --from-numeric-version --ignore-revision AutoHotkey64.exe
```

```
2.0.33
```

`--ignore-revision` only keeps the first three components, so the output is `a.b.c`. `--from-numeric-version` first switches the source to the numeric `VS_FIXEDFILEINFO` value, so the string comparison is against a normalised four-part version.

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

### Check how many translations a file ships

```cmd
versioninfo_extract.exe --query-number-of-results --key ProductName AutoHotkey64.exe
```

```
2
```

### List every translation of a key

```cmd
versioninfo_extract.exe --query-multi-language --key FileDescription --limit-number all AutoHotkey64.exe
```

```
is-prefered	is-same-as-user	type	code	language-name	language-tag	value
false	false	neutral	0	Language Neutral	 	AutoHotkey
false	false	localized	1033	English (United States)	en-US	AutoHotkey
```

### Show only the translations that match the current user, in the current UI language

```cmd
versioninfo_extract.exe --query-multi-language --key ProductName --prefer-same --limit-number all AutoHotkey64.exe
```

### Force a specific language by numeric ID or hex ID

```cmd
versioninfo_extract.exe --key ProductName --prefer-code 0x0409 AutoHotkey64.exe
versioninfo_extract.exe --key ProductName --prefer-code 1033 AutoHotkey64.exe
```

### Force a specific language by name or locale tag

```cmd
versioninfo_extract.exe --key CompanyName --prefer-language "English (United States)" AutoHotkey64.exe
versioninfo_extract.exe --key CompanyName --prefer-language en-US AutoHotkey64.exe
```

### Prefer MUI resources over embedded ones

```cmd
versioninfo_extract.exe --query-multi-language --key FileDescription --prefer-mui --limit-number all some-app.exe
```

Use `--prefer-native` for the opposite effect.

### Read a key with a non-standard name

Keys not in the known list are passed through as written, so custom `StringFileInfo` entries work too:

```cmd
versioninfo_extract.exe --key "SomeCustomKey" custom.dll
```

---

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

---

## Known limitations

- Windows only. The version API is Win32-specific. Raw PE parsing (for example with `goblin` or `object`) would make a cross-platform version possible, and it is noted as a future option.
- Only `StringFileInfo` string values are read. `VS_FIXEDFILEINFO` is used only by `--from-numeric-version`.
- `--list-types` is mentioned in the help footer but is not implemented in the current source.
- The multi-language header spells `is-prefered` (sic).

---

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

---

## Roadmap

- Cross-platform raw PE parsing as a fallback when not on Windows.
- `--list-types` to enumerate every supported file type.
- JSON output for scripts.

---

## License

MIT. See `LICENSE`.
