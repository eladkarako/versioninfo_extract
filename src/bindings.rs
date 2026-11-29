//! Raw bindings to the Windows version-resource API in `version.dll`.
//!
//! These declarations intentionally use only the standard library and direct
//! system bindings. Callers must uphold the pointer and buffer requirements
//! documented by the corresponding Windows API functions.

#[link(name = "version")]
unsafe extern "system" {
    /// Gets the size, in bytes, of a file's version-information resource.
    ///
    /// # Safety
    ///
    /// `file_name` must point to a valid, NUL-terminated UTF-16 string.
    /// `handle` must be null or point to writable memory for a `u32`.
    #[link_name = "GetFileVersionInfoSizeW"]
    pub unsafe fn get_file_version_info_size_w(
        file_name: *const u16,
        handle: *mut u32,
    ) -> u32;

    /// Copies a file's version-information resource into the supplied buffer.
    ///
    /// # Safety
    ///
    /// `file_name` must point to a valid, NUL-terminated UTF-16 string.
    /// `data` must point to writable memory of at least `len` bytes.
    #[link_name = "GetFileVersionInfoW"]
    pub unsafe fn get_file_version_info_w(
        file_name: *const u16,
        handle: u32,
        len: u32,
        data: *mut u8,
    ) -> i32;
}
