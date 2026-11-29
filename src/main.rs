#![cfg(windows)]
mod bindings;
use anyhow::{Context, Result, anyhow, ensure};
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

#[derive(Parser, Debug, Clone)]
#[command(name=env!("CARGO_PKG_NAME"))]
#[command(version=env!("CARGO_PKG_VERSION"))]
#[command(author=env!("CARGO_PKG_AUTHORS"))]
#[command(about=env!("CARGO_PKG_DESCRIPTION"),long_about=None)]
#[command(after_help=concat!("Repository:    ",env!("CARGO_PKG_REPOSITORY"),"\n","Homepage:      ",env!("CARGO_PKG_HOMEPAGE"),"\n","Use --list-types to see every supported file type."))]
struct Args {
    #[arg(long)]
    key: String,
    file: PathBuf,
    #[arg(long)]
    query_multi_language: bool,
    #[arg(long)]
    query_number_of_results: bool,
    #[arg(long, default_value = "1")]
    limit_number: String,
    #[arg(long)]
    prefer_mui: bool,
    #[arg(long)]
    prefer_native: bool,
    #[arg(long)]
    prefer_same: bool,
    #[arg(long = "prefer-code")]
    prefer_codes: Vec<String>,
    #[arg(long = "prefer-language")]
    prefer_languages: Vec<String>,
    #[arg(long)]
    from_numeric_version: bool,
    #[arg(long)]
    ignore_revision: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RetrievalMode {
    Localized,
    Neutral,
}

impl RetrievalMode {
    fn label(self) -> &'static str {
        match self {
            Self::Localized => "localized",
            Self::Neutral => "neutral",
        }
    }

    fn flag(self) -> u32 {
        match self {
            Self::Localized => bindings::FILE_VER_GET_LOCALISED,
            Self::Neutral => bindings::FILE_VER_GET_NEUTRAL,
        }
    }
}

#[derive(Debug)]
struct Translation {
    language_id: u16,
    code_page: u16,
    language_name: String,
    language_tag: String,
    value: String,
    mode: RetrievalMode,
}

#[derive(Clone, Copy)]
struct TranslationPair {
    language_id: u16,
    code_page: u16,
}

fn wide_nul(value: &OsStr) -> Vec<u16> {
    value
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn wide_string_nul(value: &str) -> Vec<u16> {
    value
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect()
}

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

fn is_version_key(key: &str) -> bool {
    key == "FileVersion" || key == "ProductVersion"
}

fn read_translations(data: &[u8]) -> Result<Vec<TranslationPair>> {
    let query = wide_string_nul(r"\VarFileInfo\Translation");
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
    Ok(bytes
        .chunks_exact(4)
        .map(|chunk| TranslationPair {
            language_id: u16::from_le_bytes([chunk[0], chunk[1]]),
            code_page: u16::from_le_bytes([chunk[2], chunk[3]]),
        })
        .collect())
}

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
    let u32_at = |offset: usize| {
        u32::from_le_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ])
    };
    ensure!(
        u32_at(0) == 0xFEEF04BD,
        "unexpected VS_FIXEDFILEINFO signature"
    );
    let file_version =
        ((u32_at(8) as u64) << 32) | (u32_at(12) as u64);
    let product_version =
        ((u32_at(16) as u64) << 32) | (u32_at(20) as u64);
    Ok(Some((file_version, product_version)))
}

fn format_version(value: u64) -> String {
    format!(
        "{}.{}.{}.{}",
        value >> 48,
        (value >> 32) & 0xFFFF,
        (value >> 16) & 0xFFFF,
        value & 0xFFFF
    )
}

fn trim_revision(value: &str) -> String {
    value
        .split('.')
        .take(3)
        .collect::<Vec<_>>()
        .join(".")
}

fn collect_rows(
    path: &OsStr,
    key: &str,
) -> Result<(Vec<Translation>, HashSet<String>, Option<(u64, u64)>)>
{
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
        let data = match bindings::get_file_version_info_ex_w(
            &path_wide,
            mode.flag(),
        ) {
            Ok(data) => data,
            Err(error) => {
                mode_errors.push(format!(
                    "{}\n mode: {error:#}",
                    mode.label()
                ));
                continue;
            }
        };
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
    if rows.is_empty() && mode_errors.len() == 2 {
        return Err(anyhow!(
            "could not retrieve version information: {}",
            mode_errors.join("; ")
        ));
    }
    Ok((rows, user_languages, fixed))
}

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

fn is_same_as_user(
    row: &Translation,
    user_languages: &HashSet<String>,
) -> bool {
    user_languages.contains(&row.language_tag.to_lowercase())
}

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

fn tsv_value(value: &str) -> String {
    value.replace('\t', "\\t")
}

fn run() -> Result<u8> {
    let args = Args::parse();
    let key = canonical_key(&args.key);
    let preferred_codes = parse_preferred_codes(&args.prefer_codes)?;
    let limit = result_limit(&args.limit_number)?;
    let path = args.file.clone();
    let key_for_worker = key.clone();
    let worker = thread::spawn(move || {
        collect_rows(path.as_os_str(), &key_for_worker)
    });
    let (mut rows, user_languages, fixed) =
        worker.join().map_err(|_| {
            anyhow!("version-resource worker thread panicked")
        })??;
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
    if args.query_number_of_results {
        println!("{}", rows.len());
        return Ok(0);
    }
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

fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::from(1)
        }
    }
}
