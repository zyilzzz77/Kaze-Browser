//! Who may open a file. Settings hold keys, and a person may have closed them
//! to other accounts by hand: what takes their place has to stay as closed.

use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::{
    GetKernelObjectSecurity, SetFileSecurityW, DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
};

/// Lets the same accounts open `new`, which is at `path`, as may open `old`.
pub(super) fn copy(old: &File, new: &File, path: &Path) -> io::Result<()> {
    let wanted = rules(old)?;
    // The usual case: both have what their folder gives.
    if wanted == rules(new)? {
        return Ok(());
    }
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the path is ended, and `wanted` is what the system wrote for
    // the other file; both outlive the call.
    let set = unsafe {
        SetFileSecurityW(
            PCWSTR(path.as_ptr()),
            DACL_SECURITY_INFORMATION,
            PSECURITY_DESCRIPTOR(wanted.as_ptr().cast_mut().cast()),
        )
    };
    if set.as_bool() {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// The access list as Windows keeps it, in words so that it is aligned.
fn rules(file: &File) -> io::Result<Vec<u64>> {
    let file = HANDLE(file.as_raw_handle());
    let mut length = 0;
    // SAFETY: without a buffer the call only answers the size.
    let _ =
        unsafe { GetKernelObjectSecurity(file, DACL_SECURITY_INFORMATION.0, None, 0, &mut length) };
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut rules = vec![0_u64; (length as usize).div_ceil(size_of::<u64>())];
    // SAFETY: the buffer is at least `length` bytes.
    unsafe {
        GetKernelObjectSecurity(
            file,
            DACL_SECURITY_INFORMATION.0,
            Some(PSECURITY_DESCRIPTOR(rules.as_mut_ptr().cast())),
            length,
            &mut length,
        )
    }?;
    Ok(rules)
}
