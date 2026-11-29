//! Raw FFI declarations and safe wrappers for the Win32 version-resource APIs.
//!
//! This module declares the few `version.dll` and `kernel32.dll` functions needed
//! to read the `VS_VERSIONINFO` resource embedded in a PE file (`.exe`, `.dll`,
//! `.sys`, and so on). Each raw function is wrapped by a small Rust function that
//! checks return values, converts errors into [`anyhow`] errors, and returns
//! owned or bounds-checked borrowed data.
//!
//! # Safety model
//!
//! All `unsafe` code is confined to this module. Every wrapper validates its
//! inputs before calling into Windows, and every slice returned to the caller is
//! verified to lie entirely within the buffer it was read from.

use anyhow::{ensure, Context, Result};
use std::{ffi::c_void, io, mem, ptr};

// ---------------------------------------------------------------------------
// Raw imports from version.dll
// ---------------------------------------------------------------------------

// Raw declarations for the functions exported by `version.dll`.
//
// These are not meant to be called directly. Use the safe wrappers in this
// module instead, which validate inputs and translate failures into `Result`s.
#[link(name = "version")]
unsafe extern "system" {
    /// Returns the size in bytes of the version information block for a file.
    ///
    /// Wraps `GetFileVersionInfoSizeExW`. The `handle` out-parameter is
    /// documented as reserved by Windows and is ignored by this crate.
    ///
    /// Returns `0` on failure. Call `GetLastError` (via [`std::io::Error::last_os_error`])
    /// to retrieve the reason.
    #[link_name = "GetFileVersionInfoSizeExW"]
    fn raw_get_file_version_info_size_ex_w(
        flags: u32,
        file_name: *const u16,
        handle: *mut u32,
    ) -> u32;

    /// Copies the version information block for a file into a caller-supplied buffer.
    ///
    /// Wraps `GetFileVersionInfoExW`. The `handle` argument must be `0` (reserved).
    /// `len` must be at least the size reported by
    /// [`raw_get_file_version_info_size_ex_w`].
    ///
    /// Returns a nonzero value on success and `0` on failure.
    #[link_name = "GetFileVersionInfoExW"]
    fn raw_get_file_version_info_ex_w(
        flags: u32,
        file_name: *const u16,
        handle: u32,
        len: u32,
        data: *mut c_void,
    ) -> i32;

    /// Looks up a value inside a version information block by sub-block path.
    ///
    /// Wraps `VerQueryValueW`. On success, `buffer` points into `block` and
    /// `len` describes the value. For string values `len` counts UTF-16 code
    /// units. For binary values such as `VS_FIXEDFILEINFO` it counts bytes.
    ///
    /// Returns a nonzero value if the sub-block exists, `0` otherwise.
    #[link_name = "VerQueryValueW"]
    fn raw_ver_query_value_w(
        block: *const c_void,
        sub_block: *const u16,
        buffer: *mut *mut c_void,
        len: *mut u32,
    ) -> i32;

    /// Retrieves the localized, human-readable name of a language identifier.
    ///
    /// Wraps `VerLanguageNameW`, which returns names such as `English (United States)`
    /// in the current user's display language.
    ///
    /// Returns the number of characters written, excluding the terminating NUL,
    /// or `0` on failure.
    #[link_name = "VerLanguageNameW"]
    fn raw_ver_language_name_w(
        language_id: u32,
        language_name: *mut u16,
        size: u32,
    ) -> u32;
}

// ---------------------------------------------------------------------------
// Raw imports from kernel32.dll
// ---------------------------------------------------------------------------

// Raw declarations for the functions exported by `kernel32.dll` used by this crate.
//
// Use the safe wrappers in this module instead of calling these directly.
#[link(name = "kernel32")]
unsafe extern "system" {
    /// Retrieves the current user's preferred UI languages.
    ///
    /// Wraps `GetUserPreferredUILanguages`. The `flags` argument selects the output
    /// format, for example [`MUI_LANGUAGE_NAME`]. The buffer is a double-NUL-terminated
    /// list of strings.
    ///
    /// Returns a nonzero value on success and `0` on failure.
    #[link_name = "GetUserPreferredUILanguages"]
    fn raw_get_user_preferred_ui_languages(
        flags: u32,
        language_count: *mut u32,
        language_buffer: *mut u16,
        buffer_chars: *mut u32,
    ) -> i32;

    /// Converts a legacy LCID into a BCP-47 locale name such as `en-US`.
    ///
    /// Wraps `LCIDToLocaleName`. `cch` is the capacity of `name` in UTF-16 code
    /// units, including the terminating NUL (Strictly, `LCIDToLocaleName` takes a 32-bit LCID, 
    /// and a 16-bit `LANGID` is only valid because its sort bits are zero).
    ///
    /// Returns the number of characters written, including the NUL, or `0` on failure.
    #[link_name = "LCIDToLocaleName"]
    fn raw_lcid_to_locale_name(
        locale: u32,
        name: *mut u16,
        cch: i32,
        flags: u32,
    ) -> i32;
}

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Flag for [`get_file_version_info_ex_w`]: request the **localized** (MUI) version
/// resources, which carry the translated strings for a specific language.
pub const FILE_VER_GET_LOCALISED: u32 = 0x01;

/// Flag for [`get_file_version_info_ex_w`]: request the **language-neutral** version
/// resources embedded directly in the file.
pub const FILE_VER_GET_NEUTRAL: u32 = 0x02;

/// Flag for [`get_user_preferred_ui_languages`]: return language names such as
/// `en-US` rather than numeric IDs.
pub const MUI_LANGUAGE_NAME: u32 = 0x08;

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/// Describes how the length returned by [`ver_query_value_w`] should be interpreted.
///
/// `VerQueryValueW` reports lengths differently depending on the type of value
/// requested, so callers must specify which unit applies.
#[derive(Clone, Copy, Debug)]
pub enum LengthUnit {
    /// The reported length is in bytes. Use this for binary structures such as
    /// `VS_FIXEDFILEINFO`, and for the `\VarFileInfo\Translation` array.
    Bytes,

    /// The reported length is in UTF-16 code units, including the terminating NUL.
    /// Use this for `StringFileInfo` string values.
    Utf16Units,
}

// ---------------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------------

/// Checks that a UTF-16 buffer is a well-formed Windows string.
///
/// A valid buffer must be non-empty, end with a single NUL terminator, and contain
/// no other NUL characters. Windows APIs stop reading at the first NUL, so an
/// interior NUL would silently truncate the string.
///
/// # Errors
///
/// Returns an error if the buffer is empty, is not NUL-terminated, or contains an
/// interior NUL.
fn validate_wide_string(value: &[u16]) -> Result<()> {
    ensure!(
        !value.is_empty() && value.last() == Some(&0),
        "Windows string must be NUL-terminated"
    );
    ensure!(
        !value[..value.len() - 1].contains(&0),
        "Windows string contains an interior NUL"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Version information
// ---------------------------------------------------------------------------

/// Reads the complete version information block for a file.
///
/// This performs the two-step Win32 pattern: first it asks for the required buffer
/// size, then it fills a buffer of exactly that size. The returned bytes can be
/// passed to [`ver_query_value_w`].
///
/// # Arguments
///
/// * `file_name` - The NUL-terminated UTF-16 path of the file to read.
/// * `flags` - Either [`FILE_VER_GET_LOCALISED`], [`FILE_VER_GET_NEUTRAL`], or both.
///
/// # Errors
///
/// Returns an error if `file_name` is not a valid wide string, if Windows reports
/// no version information for the file, or if the second call fails.
pub fn get_file_version_info_ex_w(
    file_name: &[u16],
    flags: u32,
) -> Result<Vec<u8>> {
    validate_wide_string(file_name).context("invalid file name")?;

    // The handle parameter is reserved and must be zero, so we discard the
    // out-parameter Windows writes to.
    let mut ignored_handle = 0u32;

    // Step 1: ask how many bytes the version block needs.
    let size = unsafe {
        raw_get_file_version_info_size_ex_w(
            flags,
            file_name.as_ptr(),
            &mut ignored_handle,
        )
    };
    if size == 0 {
        let error = io::Error::last_os_error();
        return Err(error)
            .context("GetFileVersionInfoSizeExW failed");
    }

    // Step 2: allocate exactly that many bytes and copy the block into them.
    let mut data = vec![0u8; size as usize];
    let success = unsafe {
        raw_get_file_version_info_ex_w(
            flags,
            file_name.as_ptr(),
            0,
            size,
            data.as_mut_ptr().cast(),
        )
    };
    if success == 0 {
        let error = io::Error::last_os_error();
        return Err(error).context("GetFileVersionInfoExW failed");
    }

    Ok(data)
}

/// Looks up a value inside a version information block.
///
/// `sub_block` is a path such as `\StringFileInfo\040904b0\FileVersion` or
/// `\VarFileInfo\Translation`. The returned slice borrows from `block`, so it
/// cannot outlive the buffer it came from.
///
/// This is a missing-value-friendly wrapper. A path that does not exist yields
/// `Ok(None)`, not an error.
///
/// # Arguments
///
/// * `block` - The version information bytes returned by [`get_file_version_info_ex_w`].
/// * `sub_block` - The NUL-terminated UTF-16 query path.
/// * `length_unit` - How to interpret the length `VerQueryValueW` reports.
///
/// # Errors
///
/// Returns an error if `sub_block` is malformed, if the length computation
/// overflows, or if Windows returns a pointer outside `block`. The last case
/// indicates memory corruption or a broken API contract, and is treated as fatal
/// rather than being read through.
pub fn ver_query_value_w<'a>(
    block: &'a [u8],
    sub_block: &[u16],
    length_unit: LengthUnit,
) -> Result<Option<&'a [u8]>> {
    validate_wide_string(sub_block)
        .context("invalid version-resource query path")?;

    let mut buffer: *mut c_void = ptr::null_mut();
    let mut length = 0u32;

    let success = unsafe {
        raw_ver_query_value_w(
            block.as_ptr().cast(),
            sub_block.as_ptr(),
            &mut buffer,
            &mut length,
        )
    };

    // A zero return or a null pointer means the sub-block is absent.
    if success == 0 || buffer.is_null() {
        return Ok(None);
    }

    // Convert the reported length to bytes. String lengths are in UTF-16 units,
    // so each unit is two bytes. The multiplication is checked for overflow.
    let byte_len = match length_unit {
        LengthUnit::Bytes => length as usize,
        LengthUnit::Utf16Units => (length as usize)
            .checked_mul(mem::size_of::<u16>())
            .context("version-resource value length overflow")?,
    };

    // Confirm that the returned range lies entirely within `block`. Windows
    // should always satisfy this, but the check guarantees that the slice
    // constructed below is sound.
    let block_start = block.as_ptr() as usize;
    let block_end = block_start
        .checked_add(block.len())
        .context("version-resource buffer address overflow")?;
    let value_start = buffer as usize;
    let value_end = value_start
        .checked_add(byte_len)
        .context("version-resource value address overflow")?;
    ensure!(
        value_start >= block_start && value_end <= block_end,
        "version API returned a value outside its buffer"
    );

    // SAFETY: The range [value_start, value_end) was just verified to lie within
    // `block`, and `block` is borrowed for `'a`, so the slice is valid for `'a`.
    Ok(Some(unsafe {
        std::slice::from_raw_parts(buffer.cast::<u8>(), byte_len)
    }))
}

// ---------------------------------------------------------------------------
// User language preferences
// ---------------------------------------------------------------------------

/// Returns the current user's preferred UI languages.
///
/// `flag` controls the output format. Pass [`MUI_LANGUAGE_NAME`] to get names
/// such as `en-US`. The Win32 API returns a double-NUL-terminated list, which is
/// split into individual strings here.
///
/// The first call is a size query. Windows reports `ERROR_INSUFFICIENT_BUFFER`
/// (122) for it, and that error is expected and ignored.
///
/// # Errors
///
/// Returns an error if the size query fails with any error other than
/// insufficient buffer, or if the second call fails.
pub fn get_user_preferred_ui_languages(
    flag: u32
) -> Result<Vec<String>> {
    let mut count = 0u32;
    let mut chars = 0u32;

    // Size query: a null buffer makes Windows report the required size in `chars`.
    let ok = unsafe {
        raw_get_user_preferred_ui_languages(
            flag,
            &mut count,
            ptr::null_mut(),
            &mut chars,
        )
    };

    // A failure with ERROR_INSUFFICIENT_BUFFER (122) is the expected result of a
    // size query, so only other errors are treated as real failures.
    if ok == 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(122) {
            return Err(e).context(
                "GetUserPreferredUILanguages size query failed",
            );
        }
    }

    // No languages configured.
    if chars == 0 {
        return Ok(Vec::new());  //Windows returns TRUE in that case.
    }

    // Data fetch: fill a buffer of the reported size.
    let mut buf = vec![0u16; chars as usize];
    let ok = unsafe {
        raw_get_user_preferred_ui_languages(
            flag,
            &mut count,
            buf.as_mut_ptr(),
            &mut chars,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error())
            .context("GetUserPreferredUILanguages failed");
    }

    // The buffer holds NUL-separated strings, ending with an extra NUL. Split on
    // NUL, drop the empty trailing piece, and convert each piece to a String.
    Ok(buf
        .split(|&u| u == 0)
        .filter(|p| !p.is_empty())
        .map(String::from_utf16_lossy)
        .collect())
}

/// Returns the current user's preferred UI languages as BCP-47 tags such as `en-US`.
///
/// This is a convenience wrapper around [`get_user_preferred_ui_languages`]
/// with [`MUI_LANGUAGE_NAME`].
///
/// # Errors
///
/// Propagates any error from [`get_user_preferred_ui_languages`].
pub fn get_user_preferred_ui_language_names() -> Result<Vec<String>>
{
    get_user_preferred_ui_languages(MUI_LANGUAGE_NAME)
}

// ---------------------------------------------------------------------------
// Language identifiers
// ---------------------------------------------------------------------------

/// Converts a legacy language identifier (LCID-style `u16`) into a BCP-47 locale name.
///
/// For example, `0x0409` becomes `en-US`.
/// The buffer size of 85 is `LOCALE_NAME_MAX_LENGTH`, 
/// which is the largest possible locale name including the NUL.
///
/// # Errors
///
/// Returns an error if Windows does not recognize the identifier.
pub fn locale_name(language_id: u16) -> Result<String> {
    let mut buf = vec![0u16; 85];
    let n = unsafe {
        raw_lcid_to_locale_name(
            u32::from(language_id),
            buf.as_mut_ptr(),
            buf.len() as i32,
            0,
        )
    };
    ensure!(n > 0, "LCIDToLocaleName failed: {}", io::Error::last_os_error());

    // `n` includes the NUL terminator, so the string is the first `n - 1` units.
    Ok(String::from_utf16_lossy(&buf[..(n - 1) as usize]))
}

/// Returns the localized, human-readable name of a language identifier.
///
/// The name is produced in the current user's display language, for example
/// `English (United States)` or `Anglais (États-Unis)`.
///
/// # Errors
///
/// Returns an error if Windows returns no name for the identifier.
pub fn ver_language_name_w(language_id: u16) -> Result<String> {
    let mut buffer = vec![0u16; 128];
    let length = unsafe {
        raw_ver_language_name_w(
            u32::from(language_id),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
        )
    } as usize;
    ensure!(
        length != 0,
        "VerLanguageNameW returned no language name: {}",
        io::Error::last_os_error()
    );
    // Clamp to the buffer in case the reported length exceeds it, then stop at
    // the first NUL in case the API included a terminator in the count.
    let units = buffer[..length.min(buffer.len())]
        .iter()
        .copied()
        .take_while(|&unit| unit != 0)
        .collect::<Vec<_>>();
    Ok(String::from_utf16_lossy(&units))
}
