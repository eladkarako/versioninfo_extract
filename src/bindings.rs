use anyhow::{Context, Result, ensure};
use std::{ffi::c_void, io, mem, ptr};

#[link(name = "version")]
unsafe extern "system" {
    #[link_name = "GetFileVersionInfoSizeExW"]
    fn raw_get_file_version_info_size_ex_w(
        flags: u32,
        file_name: *const u16,
        handle: *mut u32,
    ) -> u32;

    #[link_name = "GetFileVersionInfoExW"]
    fn raw_get_file_version_info_ex_w(
        flags: u32,
        file_name: *const u16,
        handle: u32,
        len: u32,
        data: *mut c_void,
    ) -> i32;

    #[link_name = "VerQueryValueW"]
    fn raw_ver_query_value_w(
        block: *const c_void,
        sub_block: *const u16,
        buffer: *mut *mut c_void,
        len: *mut u32,
    ) -> i32;

    #[link_name = "VerLanguageNameW"]
    fn raw_ver_language_name_w(
        language_id: u32,
        language_name: *mut u16,
        size: u32,
    ) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    #[link_name = "GetUserPreferredUILanguages"]
    fn raw_get_user_preferred_ui_languages(
        flags: u32,
        language_count: *mut u32,
        language_buffer: *mut u16,
        buffer_chars: *mut u32,
    ) -> i32;

    #[link_name = "LCIDToLocaleName"]
    fn raw_lcid_to_locale_name(
        locale: u32,
        name: *mut u16,
        cch: i32,
        flags: u32,
    ) -> i32;

}

pub const FILE_VER_GET_LOCALISED: u32 = 0x01;

pub const FILE_VER_GET_NEUTRAL: u32 = 0x02;

pub const MUI_LANGUAGE_ID: u32 = 0x04;

#[derive(Clone, Copy, Debug)]
pub enum LengthUnit {
    Bytes,
    Utf16Units,
}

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

/// Gets version information using the requested Windows retrieval mode.
pub fn get_file_version_info_ex_w(
    file_name: &[u16],
    flags: u32,
) -> Result<Vec<u8>> {
    validate_wide_string(file_name).context("invalid file name")?;

    let mut ignored_handle = 0u32;

    // SAFETY: `file_name` is validated as NUL-terminated and `ignored_handle`
    // is a valid writable pointer.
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

    let mut data = vec![0u8; size as usize];

    // SAFETY: `data` is writable and has the size returned using the same
    // file name and flags.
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

/// Queries a value inside a version-resource buffer.
///
/// The returned slice borrows from `block`. String results use `Utf16Units`;
/// binary results such as the Translation array use `Bytes`.
pub fn ver_query_value_w<'a>(
    block: &'a [u8],
    sub_block: &[u16],
    length_unit: LengthUnit,
) -> Result<Option<&'a [u8]>> {
    validate_wide_string(sub_block)
        .context("invalid version-resource query path")?;

    let mut buffer: *mut c_void = ptr::null_mut();
    let mut length = 0u32;

    // SAFETY: `block` is a version-resource buffer, `sub_block` is
    // NUL-terminated, and the output pointers are writable.
    let success = unsafe {
        raw_ver_query_value_w(
            block.as_ptr().cast(),
            sub_block.as_ptr(),
            &mut buffer,
            &mut length,
        )
    };

    if success == 0 || buffer.is_null() {
        return Ok(None);
    }

    let byte_len = match length_unit {
        LengthUnit::Bytes => length as usize,
        LengthUnit::Utf16Units => (length as usize)
            .checked_mul(mem::size_of::<u16>())
            .context("version-resource value length overflow")?,
    };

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

    // SAFETY: the returned address range was checked to be within `block`.
    Ok(Some(unsafe {
        std::slice::from_raw_parts(buffer.cast::<u8>(), byte_len)
    }))
}

/// Returns the user's preferred UI language IDs.
pub const MUI_LANGUAGE_NAME: u32 = 0x08;

pub fn get_user_preferred_ui_languages(
    flag: u32
) -> Result<Vec<String>> {
    let mut count = 0u32;
    let mut chars = 0u32;
    let ok = unsafe {
        raw_get_user_preferred_ui_languages(
            flag,
            &mut count,
            ptr::null_mut(),
            &mut chars,
        )
    };
    if ok == 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(122) {
            return Err(e).context(
                "GetUserPreferredUILanguages size query failed",
            );
        }
    }
    if chars == 0 {
        return Ok(Vec::new());
    }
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
    Ok(buf
        .split(|&u| u == 0)
        .filter(|p| !p.is_empty())
        .map(String::from_utf16_lossy)
        .collect())
}

pub fn get_user_preferred_ui_language_ids() -> Result<Vec<u16>> {
    Ok(get_user_preferred_ui_languages(MUI_LANGUAGE_ID)?
        .iter()
        .filter_map(|s| u16::from_str_radix(s, 16).ok())
        .collect())
}

pub fn get_user_preferred_ui_language_names() -> Result<Vec<String>>
{
    get_user_preferred_ui_languages(MUI_LANGUAGE_NAME)
}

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
    ensure!(n > 0, "LCIDToLocaleName failed");
    Ok(String::from_utf16_lossy(&buf[..(n - 1) as usize]))
}

/// Gets the Windows display name for a language ID.
pub fn ver_language_name_w(language_id: u16) -> Result<String> {
    let mut buffer = vec![0u16; 128];

    // SAFETY: `buffer` is writable and its capacity is passed to the API.
    let length = unsafe {
        raw_ver_language_name_w(
            u32::from(language_id),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
        )
    } as usize;

    ensure!(
        length != 0,
        "VerLanguageNameW returned no language name"
    );

    let units = buffer[..length.min(buffer.len())]
        .iter()
        .copied()
        .take_while(|&unit| unit != 0)
        .collect::<Vec<_>>();

    Ok(String::from_utf16_lossy(&units))
}
