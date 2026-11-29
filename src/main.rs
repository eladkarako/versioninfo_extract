//! `versioninfo_extract`: read one string from a Windows PE file's version resource.
//!
//! The tool opens a binary file, reads its `VS_VERSIONINFO` block, and prints the
//! value of a single `StringFileInfo` key such as `FileVersion` or `CompanyName`.
//! Files can carry several translations (languages and code pages), and this
//! program can list them all, rank them by preference, and print the best match.
//!
//! # Output
//!
//! By default the program prints only the top-ranked value, followed by a newline.
//! When `--query-multi-language` is given, it prints a tab-separated table with one
//! row per translation.
//!
//! # Exit codes
//!
//! | Code | Meaning                                                        |
//! |------|----------------------------------------------------------------|
//! | `0`  | Success                                                        |
//! | `1`  | A fatal error occurred. The message is written to stderr.      |
//! | `4`  | The file was read, but the requested key was not found.        |

#![cfg(windows)]

mod bindings;

use anyhow::{anyhow, ensure, Context, Result};
use clap::Parser;
use std::{
    collections::HashSet,
    ffi::OsStr,
    io::{self, Write},
    os::windows::ffi::OsStrExt,
    path::PathBuf,
    process::ExitCode,
    thread,
};

/// Command-line arguments for `versioninfo_extract`.
///
/// Field doc comments become the descriptions shown by `--help`. The first
/// paragraph of each comment is used for the short `-h` output.
#[derive(Parser, Debug, Clone)]
#[command(name = env!("CARGO_PKG_NAME"))]
#[command(version = env!("CARGO_PKG_VERSION"))]
#[command(author = env!("CARGO_PKG_AUTHORS"))]
#[command(about = env!("CARGO_PKG_DESCRIPTION"), long_about = None)]
#[command(after_help = concat!(
"Repository:    ", env!("CARGO_PKG_REPOSITORY"), "\n",
"Homepage:      ", env!("CARGO_PKG_HOMEPAGE"), "\n",
"Use --list-types to see every supported file type.",
))]
struct Args {
    /// The VersionInfo string key to read.
    ///
    /// Common keys include `FileVersion`, `ProductVersion`, `ProductName`,
    /// `CompanyName`, `FileDescription`, `OriginalFilename`, `LegalCopyright`,
    /// and `Comments`. Known keys are matched case-insensitively and normalized to
    /// their standard spelling. Any other value is passed through unchanged, so
    /// custom keys also work.
    #[arg(long)]
    key: String,

    /// Path to the binary file to read.
    ///
    /// Any PE image that contains a version resource is supported, including
    /// `.exe`, `.dll`, `.sys`, `.ocx`, and `.cpl` files.
    file: PathBuf,

    /// Print every matching translation as a tab-separated table.
    ///
    /// Each row has these columns: `is-prefered`, `is-same-as-user`, `type`,
    /// `code`, `language-name`, `language-tag`, and `value`. Rows are sorted with
    /// preferred entries first. `--limit-number` still applies.
    #[arg(long)]
    query_multi_language: bool,

    /// Print only the number of matching translations, then exit.
    ///
    /// The count covers localized and neutral resources combined, so the same
    /// language may be counted twice if it appears in both.
    #[arg(long)]
    query_number_of_results: bool,

    /// Maximum number of rows to print in `--query-multi-language` mode.
    ///
    /// Accepts a positive integer, `all`, or any value of zero or less, which is
    /// treated as unlimited. This setting does not affect the default single-value
    /// output, which always prints the top result.
    #[arg(long, default_value = "1", value_name = "N|all")]
    limit_number: String,

    /// Rank localized (MUI) resources above neutral ones.
    ///
    /// Localized resources are the translated strings stored in MUI satellite
    /// files. Use this when you want the language-specific version of the metadata.
    #[arg(long)]
    prefer_mui: bool,

    /// Rank language-neutral resources above localized ones.
    ///
    /// Neutral resources are the strings embedded directly in the file itself,
    /// independent of any MUI satellite files.
    #[arg(long)]
    prefer_native: bool,

    /// Rank translations that match one of the user's preferred UI languages higher.
    ///
    /// The user's languages come from Windows display language settings, for
    /// example `en-US` or `fr-FR`.
    #[arg(long)]
    prefer_same: bool,

    /// Rank a specific language ID higher. This option can be repeated.
    ///
    /// Accepts a decimal value (`1033`) or a hexadecimal value with a `0x` prefix
    /// (`0x0409`). For example, `0x0409` is `en-US`.
    #[arg(long = "prefer-code", value_name = "ID")]
    prefer_codes: Vec<String>,

    /// Rank a language higher by display name or BCP-47 tag. This option can be repeated.
    ///
    /// Matching is case-insensitive. Use either the Windows display name, such as
    /// `English (United States)`, or the tag, such as `en-US`.
    #[arg(long = "prefer-language", value_name = "NAME_OR_TAG")]
    prefer_languages: Vec<String>,

    /// Print `FileVersion` or `ProductVersion` as the numeric fixed version.
    ///
    /// Reads the `VS_FIXEDFILEINFO` structure and formats it as four dot-separated
    /// numbers, such as `26.11.29.0`. This setting has no effect on other keys.
    #[arg(long)]
    from_numeric_version: bool,

    /// Drop the fourth component of `FileVersion` or `ProductVersion`.
    ///
    /// Keeps only the first three components, so `1.2.3.4` becomes `1.2.3`. This
    /// setting has no effect on other keys.
    #[arg(long)]
    ignore_revision: bool,
}

/// Selects which version resources a translation was read from.
///
/// The two modes are read separately, and each produces its own rows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RetrievalMode {
    /// Localized (MUI) resources. Values are the translated strings for a language.
    Localized,

    /// Language-neutral resources. Values are the strings embedded in the file.
    Neutral,
}

impl RetrievalMode {
    /// Returns the lowercase label used in output and sorting, either `localized` or `neutral`.
    fn label(self) -> &'static str {
        match self {
            Self::Localized => "localized",
            Self::Neutral => "neutral",
        }
    }

    /// Returns the flag to pass to [`bindings::get_file_version_info_ex_w`] for this mode.
    fn flag(self) -> u32 {
        match self {
            Self::Localized => bindings::FILE_VER_GET_LOCALISED,
            Self::Neutral => bindings::FILE_VER_GET_NEUTRAL,
        }
    }
}

/// One fully resolved version string, together with the metadata needed to rank and print it.
#[derive(Debug)]
struct Translation {
    /// The Windows language identifier (LANGID), for example `0x0409` for en-US.
    language_id: u16,

    /// The code page from the translation pair. It is kept for display, and is not used for ranking.
    code_page: u16,

    /// The human-readable language name from `VerLanguageNameW`, for example `English (United States)`.
    language_name: String,

    /// The BCP-47 tag from `LCIDToLocaleName`, for example `en-US`. This is empty if the lookup fails.
    language_tag: String,

    /// The value of the requested key, after any numeric or revision transformations.
    value: String,

    /// Whether this value came from localized or neutral resources.
    mode: RetrievalMode,
}

/// A `(language, code page)` pair from the `\VarFileInfo\Translation` table.
///
/// Each pair names one `StringFileInfo` block, such as `040904b0`.
#[derive(Clone, Copy)]
struct TranslationPair {
    /// The language identifier (LANGID) of the block.
    language_id: u16,

    /// The Windows code page of the block, for example `1200` for UTF-16 or `1252` for Western European.
    code_page: u16,
}

/// Converts an [`OsStr`] into a NUL-terminated UTF-16 buffer for Win32 calls.
///
/// The returned vector is the path as UTF-16 code units, followed by a single
/// `0` terminator.
fn wide_nul(value: &OsStr) -> Vec<u16> {
    value
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Converts a Rust string into a NUL-terminated UTF-16 buffer for Win32 calls.
///
/// The returned vector is the text as UTF-16 code units, followed by a single
/// `0` terminator.
fn wide_string_nul(value: &str) -> Vec<u16> {
    value
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect()
}

/// Normalizes a user-supplied key to its canonical spelling.
///
/// If `key` matches a well-known `StringFileInfo` name ignoring ASCII case, the
/// standard spelling is returned, for example `filedescription` becomes
/// `FileDescription`. Unknown keys are returned unchanged, so custom keys still
/// work.
fn canonical_key(key: &str) -> String {
    const KNOWN_KEYS: &[&str] = &[
        "Comments",
        "CompanyName",
        "FileDescription",
        "FileVersion",
        "InternalName",
        "LegalCopyright",
        "LegalTrademarks",
        "OriginalFilename",
        "PrivateBuild",
        "ProductName",
        "ProductVersion",
        "SpecialBuild",
    ];

    KNOWN_KEYS
        .iter()
        .find(|known| known.eq_ignore_ascii_case(key))
        .copied()
        .unwrap_or(key)
        .to_owned()
}

/// Returns `true` if `key` is one of the version keys that the numeric and revision options apply to.
///
/// Only `FileVersion` and `ProductVersion` contain version numbers that can be
/// reformatted.
fn is_version_key(key: &str) -> bool {
    key == "FileVersion" || key == "ProductVersion"
}

/// Reads the list of translations from the `\VarFileInfo\Translation` table.
///
/// The table is an array of 4-byte entries. Each entry is a little-endian
/// `(language_id, code_page)` pair. A file with no translation table returns an
/// empty list rather than an error.
///
/// # Errors
///
/// Returns an error if the table length is not a multiple of four bytes, which
/// would mean the resource is malformed.
fn read_translations(data: &[u8]) -> Result<Vec<TranslationPair>> {
    let query = wide_string_nul(r"\VarFileInfo\Translation");

    // A missing table means the file has no translations to report.
    let Some(bytes) = bindings::ver_query_value_w(
        data,
        &query,
        bindings::LengthUnit::Bytes,
    )?
    else {
        return Ok(Vec::new());
    };

    ensure!(
        bytes.len() % 4 == 0,
        "translation array length is not a multiple of four"
    );

    // Each 4-byte chunk holds two little-endian u16 values: language, then code page.
    Ok(bytes
        .chunks_exact(4)
        .map(|chunk| TranslationPair {
            language_id: u16::from_le_bytes([chunk[0], chunk[1]]),
            code_page: u16::from_le_bytes([chunk[2], chunk[3]]),
        })
        .collect())
}

/// Reads one string value from the `StringFileInfo` block for a translation.
///
/// The query path has the form `\StringFileInfo\LLLLCCCC\Key`, where `LLLL` is
/// the language ID and `CCCC` is the code page, both as four hex digits. The
/// value is read as UTF-16 and cut at the first NUL.
///
/// Returns `Ok(None)` if the key is not present in this block.
///
/// # Errors
///
/// Returns an error if the value has an odd number of bytes or is not valid UTF-16.
fn read_string_value(
    data: &[u8],
    pair: TranslationPair,
    key: &str,
) -> Result<Option<String>> {
    let query = format!(
        r"\StringFileInfo\{:04x}{:04x}\{}",
        pair.language_id, pair.code_page, key
    );
    let query = wide_string_nul(&query);

    let Some(bytes) = bindings::ver_query_value_w(
        data,
        &query,
        bindings::LengthUnit::Utf16Units,
    )?
    else {
        return Ok(None);
    };

    ensure!(
        bytes.len() % 2 == 0,
        "version string has an odd number of bytes"
    );

    // Decode little-endian UTF-16 units and stop at the first NUL. Windows strings
    // can carry trailing NULs that are not part of the text.
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
        .take_while(|&unit| unit != 0)
        .collect();

    Ok(Some(
        String::from_utf16(&units)
            .context("version string is invalid UTF-16")?,
    ))
}

/// Reads the numeric `FileVersion` and `ProductVersion` from `VS_FIXEDFILEINFO`.
///
/// The root block `\` contains a 52-byte fixed structure. This function checks
/// its signature and returns the two 64-bit version values.
///
/// Each value packs four 16-bit components as `major.minor.build.revision`, with
/// the most significant component first. The layout is:
///
/// | Offset | Field                 |
/// |--------|-----------------------|
/// | `0`    | `dwSignature`         |
/// | `8`    | `dwFileVersionMS`     |
/// | `12`   | `dwFileVersionLS`     |
/// | `16`   | `dwProductVersionMS`  |
/// | `20`   | `dwProductVersionLS`  |
///
/// # Returns
///
/// `Ok(Some((file_version, product_version)))` on success, or `Ok(None)` if the
/// root block is absent.
///
/// # Errors
///
/// Returns an error if the structure is shorter than 52 bytes or if its signature
/// is not `0xFEEF04BD`.
fn read_fixed_file_versions(
    data: &[u8]
) -> Result<Option<(u64, u64)>> {
    let query = wide_string_nul("\\");
    let Some(bytes) = bindings::ver_query_value_w(
        data,
        &query,
        bindings::LengthUnit::Bytes,
    )?
    else {
        return Ok(None);
    };

    ensure!(bytes.len() >= 52, "VS_FIXEDFILEINFO is too short");

    // Read a little-endian u32 at the given byte offset.
    let u32_at = |offset: usize| {
        u32::from_le_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ])
    };

    ensure!(
        u32_at(0) == 0xFEEF_04BD,
        "unexpected VS_FIXEDFILEINFO signature"
    );

    // Each version is stored as a high and low 32-bit word. Combine them into one u64.
    let file_version =
        ((u32_at(8) as u64) << 32) | (u32_at(12) as u64);
    let product_version =
        ((u32_at(16) as u64) << 32) | (u32_at(20) as u64);

    Ok(Some((file_version, product_version)))
}

/// Formats a packed 64-bit version as four dot-separated components.
///
/// The top 16 bits are the major number, followed by minor, build, and revision.
/// For example, `0x001A_000B_001D_0000` becomes `26.11.29.0`.
fn format_version(value: u64) -> String {
    format!(
        "{}.{}.{}.{}",
        value >> 48,
        (value >> 32) & 0xFFFF,
        (value >> 16) & 0xFFFF,
        value & 0xFFFF,
    )
}

/// Drops the fourth (revision) component of a dotted version string.
///
/// Keeps at most the first three dot-separated components. For example,
/// `1.2.3.4` becomes `1.2.3`, and `1.2` stays `1.2`. This is used for
/// `--ignore-revision`.
fn trim_revision(value: &str) -> String {
    value
        .split('.')
        .take(3)
        .collect::<Vec<_>>()
        .join(".")
}

/// Collects every translation that contains `key`, from both localized and neutral resources.
///
/// The function does the following:
///
/// 1. Fetches the user's preferred UI languages, lowercased for case-insensitive matching.
/// 2. Reads the version block twice, once for [`RetrievalMode::Localized`] and once
///    for [`RetrievalMode::Neutral`]. A failure in one mode is recorded and skipped,
///    so the other mode can still contribute rows.
/// 3. Takes the numeric fixed version from the first block that parses
///    successfully. The value is used by `--from-numeric-version`.
/// 4. For each translation pair, reads `key` and, when present, resolves the
///    language name and BCP-47 tag and records a [`Translation`].
///
/// # Returns
///
/// A tuple of the collected rows, the lowercased user language tags, and the
/// optional `(FileVersion, ProductVersion)` pair.
///
/// # Errors
///
/// Returns an error if the user's language list cannot be read, if the version
/// block cannot be read in either mode, or if a translation's data is malformed.
/// A language name lookup that fails is treated as fatal. A language tag lookup
/// that fails is replaced with an empty string.
fn collect_rows(
    path: &OsStr,
    key: &str,
) -> Result<(Vec<Translation>, HashSet<String>, Option<(u64, u64)>)>
{
    // Lowercased so that comparisons with BCP-47 tags ignore case.
    let user_languages: HashSet<String> =
        bindings::get_user_preferred_ui_language_names()
            .context("getting the user's preferred UI languages")?
            .into_iter()
            .map(|name| name.to_lowercase())
            .collect();

    let path_wide = wide_nul(path);
    let mut rows = Vec::new();
    let mut mode_errors = Vec::new();
    let mut fixed = None;

    for mode in [RetrievalMode::Localized, RetrievalMode::Neutral] {
        // A failed read is recorded so that the other mode can still succeed.
        let data = match bindings::get_file_version_info_ex_w(
            &path_wide,
            mode.flag(),
        ) {
            Ok(data) => data,
            Err(error) => {
                mode_errors.push(format!(
                    "{}\n  mode: {error:#}",
                    mode.label()
                ));
                continue;
            }
        };

        // Keep the fixed version from the first mode that provides it.
        if fixed.is_none() {
            fixed = read_fixed_file_versions(&data)?;
        }

        for pair in read_translations(&data)? {
            if let Some(value) = read_string_value(&data, pair, key)?
            {
                let language_name =
                    bindings::ver_language_name_w(pair.language_id)
                        .with_context(|| {
                            format!(
                                "getting language name for ID {}",
                                pair.language_id
                            )
                        })?;

                // A missing BCP-47 tag is not fatal, so fall back to an empty string.
                let language_tag =
                    bindings::locale_name(pair.language_id)
                        .unwrap_or_default();

                rows.push(Translation {
                    language_id: pair.language_id,
                    code_page: pair.code_page,
                    language_name,
                    language_tag,
                    value,
                    mode,
                });
            }
        }
    }

    // If neither mode could be read at all, there is nothing to report.
    if rows.is_empty() && mode_errors.len() == 2 {
        return Err(anyhow!(
            "could not retrieve version information: {}",
            mode_errors.join("; ")
        ));
    }

    Ok((rows, user_languages, fixed))
}

/// Parses the `--prefer-code` values into a set of language IDs.
///
/// Each value is either a decimal number such as `1033` or a hexadecimal number
/// with a `0x` or `0X` prefix such as `0x0409`.
///
/// # Errors
///
/// Returns an error naming the offending value if any entry is not a valid `u16`.
fn parse_preferred_codes(values: &[String]) -> Result<HashSet<u16>> {
    values
        .iter()
        .map(|value| {
            let parsed = if let Some(hex) = value
                .strip_prefix("0x")
                .or_else(|| value.strip_prefix("0X"))
            {
                u16::from_str_radix(hex, 16)
            } else {
                value.parse::<u16>()
            };

            parsed.with_context(|| {
                format!("invalid language code: {value}")
            })
        })
        .collect()
}

/// Returns `true` if the translation's BCP-47 tag matches one of the user's UI languages.
///
/// The comparison ignores case. A translation with an empty tag never matches.
fn is_same_as_user(
    row: &Translation,
    user_languages: &HashSet<String>,
) -> bool {
    user_languages.contains(&row.language_tag.to_lowercase())
}

/// Returns `true` if a translation matches any of the active ranking preferences.
///
/// A translation is preferred if any of these hold:
///
/// * `--prefer-mui` is set and the row is localized.
/// * `--prefer-native` is set and the row is neutral.
/// * `--prefer-same` is set and the row matches a user UI language.
/// * Its language ID appears in `--prefer-code`.
/// * Its display name or tag appears in `--prefer-language`, compared case-insensitively.
fn is_preferred(
    row: &Translation,
    args: &Args,
    preferred_codes: &HashSet<u16>,
    user_languages: &HashSet<String>,
) -> bool {
    (args.prefer_mui && row.mode == RetrievalMode::Localized)
        || (args.prefer_native && row.mode == RetrievalMode::Neutral)
        || (args.prefer_same && is_same_as_user(row, user_languages))
        || preferred_codes.contains(&row.language_id)
        || args
        .prefer_languages
        .iter()
        .any(|name| {
            name.eq_ignore_ascii_case(&row.language_name)
                || name.eq_ignore_ascii_case(&row.language_tag)
        })
}

/// Parses the `--limit-number` value.
///
/// Returns `Ok(None)` for `all`, or for any number less than or equal to zero,
/// which means no limit. A positive number returns `Ok(Some(n))`.
///
/// # Errors
///
/// Returns an error if the value is neither `all` nor an integer.
fn result_limit(value: &str) -> Result<Option<usize>> {
    if value.eq_ignore_ascii_case("all") {
        return Ok(None);
    }

    let number = value.parse::<i64>().with_context(|| {
        format!("invalid --limit-number value: {value}")
    })?;

    if number <= 0 {
        Ok(None)
    } else {
        Ok(Some(number as usize))
    }
}

/// Escapes tab characters so a value can be safely placed in a tab-separated column.
///
/// Each tab is replaced with the two-character sequence `\t`. Other characters
/// are left unchanged.
fn tsv_value(value: &str) -> String {
    value.replace('\t', "\\t")
}

/// Runs the program and returns the process exit code.
///
/// The steps are:
///
/// 1. Parse arguments and normalize the key.
/// 2. Read all translations on a worker thread, so that the main thread stays free.
/// 3. Apply the numeric and revision transformations to version keys.
/// 4. Sort the rows by preference, then by user language, language name, language
///    ID, code page, mode, and value.
/// 5. Print the requested output: a count, a table, or the top value.
///
/// # Returns
///
/// * `Ok(0)` if output was written.
/// * `Ok(4)` if the key was not found in any translation.
///
/// # Errors
///
/// Returns an error for invalid arguments, unreadable files, or a panicked worker thread.
fn run() -> Result<u8> {
    let args = Args::parse();
    let key = canonical_key(&args.key);
    let preferred_codes = parse_preferred_codes(&args.prefer_codes)?;
    let limit = result_limit(&args.limit_number)?;

    // Read the version data on a separate thread. The worker owns its inputs.
    let path = args.file.clone();
    let key_for_worker = key.clone();
    let worker = thread::spawn(move || {
        collect_rows(path.as_os_str(), &key_for_worker)
    });

    let (mut rows, user_languages, fixed) =
        worker.join().map_err(|_| {
            anyhow!("version-resource worker thread panicked")
        })??;

    // Numeric and revision options only apply to version keys.
    if is_version_key(&key) {
        if args.from_numeric_version {
            if let Some((file_version, product_version)) = fixed {
                let numeric =
                    format_version(if key == "FileVersion" {
                        file_version
                    } else {
                        product_version
                    });
                for row in rows.iter_mut() {
                    row.value = numeric.clone();
                }
            }
        }

        if args.ignore_revision {
            for row in rows.iter_mut() {
                row.value = trim_revision(&row.value);
            }
        }
    }

    // Preferred rows come first. Ties are broken by user language, then by name,
    // IDs, mode, and value, so the output is stable across runs.
    rows.sort_by(|left, right| {
        let left_preferred = is_preferred(
            left,
            &args,
            &preferred_codes,
            &user_languages,
        );
        let right_preferred = is_preferred(
            right,
            &args,
            &preferred_codes,
            &user_languages,
        );

        right_preferred
            .cmp(&left_preferred)
            .then_with(|| {
                is_same_as_user(right, &user_languages)
                    .cmp(&is_same_as_user(left, &user_languages))
            })
            .then_with(|| {
                left.language_name
                    .to_lowercase()
                    .cmp(&right.language_name.to_lowercase())
            })
            .then_with(|| left.language_id.cmp(&right.language_id))
            .then_with(|| left.code_page.cmp(&right.code_page))
            .then_with(|| {
                left.mode
                    .label()
                    .cmp(right.mode.label())
            })
            .then_with(|| left.value.cmp(&right.value))
    });

    // Count-only mode prints the number of rows and exits.
    if args.query_number_of_results {
        println!("{}", rows.len());
        return Ok(0);
    }

    // Table mode prints a header and up to `limit` rows.
    if args.query_multi_language {
        println!(
            "is-prefered\tis-same-as-user\ttype\tcode\tlanguage-name\tlanguage-tag\tvalue"
        );

        let count = limit
            .unwrap_or(rows.len())
            .min(rows.len());
        for row in rows.iter().take(count) {
            let preferred = is_preferred(
                row,
                &args,
                &preferred_codes,
                &user_languages,
            );
            let same_as_user = is_same_as_user(row, &user_languages);

            println!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}",
                preferred,
                same_as_user,
                row.mode.label(),
                row.language_id,
                tsv_value(&row.language_name),
                tsv_value(&row.language_tag),
                tsv_value(&row.value),
            );
        }
        return Ok(0);
    }

    // Default mode prints only the top-ranked value.
    if let Some(row) = rows.first() {
        let stdout = io::stdout();
        let mut stdout = stdout.lock();
        writeln!(stdout, "{}", row.value)
            .context("writing value to stdout")?;
        return Ok(0);
    }

    eprintln!("No value found for key: {key}");
    Ok(4)
}

/// Program entry point.
///
/// Calls [`run`] and maps its result to a process exit code. Errors are printed
/// to stderr with their full context chain and produce exit code `1`.
fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::from(1)
        }
    }
}
