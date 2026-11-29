#![cfg(windows)]

//! Extract a string value from a Windows executable's `StringFileInfo`.
//!
//! Usage: `version-string --key FileVersion path\\to\\program.exe`
//!
//! The selected value is written to stdout. All string entries found in the
//! version resource are written to stderr as a readable `StringFileInfo` dump.

mod bindings;

use anyhow::{ensure, Context, Result};
use std::{
    env,
    error::Error,
    ffi::{OsStr, OsString},
    fmt,
    io::{self, Write},
    os::windows::ffi::OsStrExt,
    process::ExitCode,
};

/// Represents an invalid command-line invocation.
#[derive(Debug)]
struct UsageError(String);

impl fmt::Display for UsageError {
    /// Formats this command-line error for stderr.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for UsageError {}

/// A parsed node in the Windows version-resource tree.
struct Node {
    key: String,
    kind: u16,
    value: Vec<u8>,
    children: Vec<Node>,
}

/// Returns a four-byte-aligned offset, reporting arithmetic overflow.
fn align4(offset: usize) -> Result<usize> {
    offset
        .checked_add(3)
        .map(|n| n & !3)
        .context("offset overflow while aligning version resource")
}

/// Reads one little-endian UTF-16 code unit from a bounded slice.
fn read_u16(data: &[u8], at: usize, limit: usize) -> Result<u16> {
    let end = at.checked_add(2).context("offset overflow")?;
    ensure!(end <= limit && end <= data.len(), "truncated version resource");

    Ok(u16::from_le_bytes([data[at], data[at + 1]]))
}

/// Parses one `VS_VERSIONINFO`-format node and its child nodes.
fn read_node(data: &[u8], start: usize, limit: usize) -> Result<Node> {
    let header_end = start.checked_add(6).context("node offset overflow")?;
    ensure!(
        header_end <= limit && header_end <= data.len(),
        "truncated version-resource node"
    );

    let length = read_u16(data, start, limit)? as usize;
    let value_length = read_u16(data, start + 2, limit)? as usize;
    let kind = read_u16(data, start + 4, limit)?;

    ensure!(length >= 6, "invalid version-resource node length");
    let end = start.checked_add(length).context("node length overflow")?;
    ensure!(end <= limit && end <= data.len(), "node exceeds its parent");

    let mut pos = header_end;
    let mut key_units = Vec::new();

    loop {
        ensure!(pos + 2 <= end, "unterminated version-resource key");
        let unit = read_u16(data, pos, end)?;
        pos += 2;

        if unit == 0 {
            break;
        }

        key_units.push(unit);
    }

    let key = String::from_utf16(&key_units)
        .context("version-resource key is not valid UTF-16")?;

    let value_start = align4(pos)?;
    ensure!(value_start <= end, "invalid version-resource value offset");

    // For string values, wValueLength counts UTF-16 code units. For binary
    // values, it counts bytes.
    let value_size = if kind == 1 {
        value_length
            .checked_mul(2)
            .context("version-resource value length overflow")?
    } else {
        value_length
    };

    let value_end = value_start
        .checked_add(value_size)
        .context("version-resource value end overflow")?;
    ensure!(value_end <= end, "version-resource value exceeds its node");

    let value = data[value_start..value_end].to_vec();
    let mut children = Vec::new();
    let mut child_pos = align4(value_end)?;

    while child_pos + 6 <= end {
        // Padding at the end of a node is zero-filled, not another child.
        if read_u16(data, child_pos, end)? == 0 {
            break;
        }

        let child_length = read_u16(data, child_pos, end)? as usize;
        ensure!(child_length >= 6, "invalid version-resource child length");

        let child_end = child_pos
            .checked_add(child_length)
            .context("child node length overflow")?;
        ensure!(child_end <= end, "child node exceeds its parent");

        children.push(read_node(data, child_pos, child_end)?);

        // Child nodes begin on DWORD boundaries.
        child_pos = align4(child_end)?;
        ensure!(child_pos <= end, "child alignment exceeds its parent");
    }

    Ok(Node {
        key,
        kind,
        value,
        children,
    })
}

/// Collects string-valued leaf nodes beneath `StringFileInfo`.
fn collect_strings(
    node: &Node,
    inside_string_file_info: bool,
    out: &mut Vec<(String, String)>,
) -> Result<()> {
    let inside_string_file_info =
        inside_string_file_info || node.key == "StringFileInfo";

    if inside_string_file_info && node.kind == 1 && node.children.is_empty() {
        ensure!(
            node.value.len() % 2 == 0,
            "string value has an odd number of bytes"
        );

        let units: Vec<u16> = node
            .value
            .chunks_exact(2)
            .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
            .take_while(|&unit| unit != 0)
            .collect();

        let value = String::from_utf16(&units)
            .with_context(|| format!("value for {:?} is not valid UTF-16", node.key))?;

        out.push((node.key.clone(), value));
    }

    for child in &node.children {
        collect_strings(child, inside_string_file_info, out)?;
    }

    Ok(())
}

/// Converts an OS string to a NUL-terminated UTF-16 string for Windows APIs.
fn to_wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

/// Builds a command-line usage error.
fn usage_error(message: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(UsageError(message.into()))
}

/// Parses arguments, reads the resource, reports its strings, and prints the
/// requested value. Returns the process exit status to use.
fn run() -> Result<u8> {
    let mut args = env::args_os().skip(1);
    let mut key: Option<String> = None;
    let mut file: Option<OsString> = None;

    while let Some(arg) = args.next() {
        if arg == OsStr::new("--help") {
            println!("Usage: version-string --key KEY FILE");
            println!("Print a StringFileInfo value; write extracted strings to stderr.");
            return Ok(0);
        }

        if arg == OsStr::new("--version") {
            println!("version-string {}", env!("CARGO_PKG_VERSION"));
            return Ok(0);
        }

        if arg == OsStr::new("--key") {
            if key.is_some() {
                return Err(usage_error("--key may be specified only once"));
            }

            let value = args
                .next()
                .ok_or_else(|| usage_error("--key requires a value"))?;

            key = Some(
                value
                    .into_string()
                    .map_err(|_| usage_error("--key value must be valid Unicode"))?,
            );
            continue;
        }

        if arg.to_string_lossy().starts_with('-') {
            return Err(usage_error(format!(
                "unknown option: {}",
                arg.to_string_lossy()
            )));
        }

        if file.is_some() {
            return Err(usage_error("only one input file may be specified"));
        }

        file = Some(arg);
    }

    let key = key.ok_or_else(|| usage_error("missing required --key KEY"))?;
    let file = file.ok_or_else(|| usage_error("missing input FILE"))?;
    let file_wide = to_wide(&file);
    let mut unused_handle = 0u32;

    // A zero size means Windows found no version resource for this file.
    let size = unsafe {
        bindings::get_file_version_info_size_w(file_wide.as_ptr(), &mut unused_handle)
    };

    if size == 0 {
        eprintln!("No version resource found, or the file could not be read.");
        println!();
        return Ok(3);
    }

    let mut data = vec![0u8; size as usize];

    // The buffer is allocated to the size reported by the preceding API call.
    let succeeded = unsafe {
        bindings::get_file_version_info_w(
            file_wide.as_ptr(),
            0,
            size,
            data.as_mut_ptr(),
        )
    };

    ensure!(
        succeeded != 0,
        "GetFileVersionInfoW failed: {}",
        io::Error::last_os_error()
    );

    let root = read_node(&data, 0, data.len())
        .context("could not parse the file's version resource")?;

    let mut strings = Vec::new();
    collect_strings(&root, false, &mut strings)?;

    {
        let stderr = io::stderr();
        let mut stderr = stderr.lock();

        writeln!(stderr, "StringFileInfo:").context("writing diagnostic output")?;
        for (name, value) in &strings {
            writeln!(stderr, "  VALUE {:?}, {:?}", name, value)
                .context("writing diagnostic output")?;
        }
    }

    if let Some((_, value)) = strings.iter().find(|(name, _)| name == &key) {
        let stdout = io::stdout();
        let mut stdout = stdout.lock();
        writeln!(stdout, "{value}").context("writing requested value to stdout")?;
        Ok(0)
    } else {
        eprintln!("String key not found: {key}");
        println!();
        Ok(4)
    }
}

/// Runs the utility and maps usage and operational errors to distinct exit codes.
fn main() -> ExitCode {
    match run() {
        Ok(status) => ExitCode::from(status),
        Err(error) => {
            eprintln!("{error:#}");

            if error.downcast_ref::<UsageError>().is_some() {
                ExitCode::from(2)
            } else {
                ExitCode::from(1)
            }
        }
    }
}
