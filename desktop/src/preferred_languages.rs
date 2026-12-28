//! The person's preferred UI languages from the operating system, as BCP 47
//! tags with the most preferred first.

pub(crate) fn preferred_languages() -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        macos_preferred_languages()
    }
    #[cfg(target_os = "windows")]
    {
        windows_preferred_languages()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
fn macos_preferred_languages() -> Vec<String> {
    use objc2_foundation::NSLocale;
    NSLocale::preferredLanguages()
        .iter()
        .map(|tag| tag.to_string())
        .take(8)
        .collect()
}

#[cfg(target_os = "windows")]
fn windows_preferred_languages() -> Vec<String> {
    use windows::core::PWSTR;
    use windows::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
    let (mut count, mut length) = (0u32, 0u32);
    // SAFETY: a size query with no buffer, then a fill of exactly that size.
    unsafe {
        if GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, None, &mut length).is_err() {
            return Vec::new();
        }
        let mut buffer = vec![0u16; length as usize];
        if GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            Some(PWSTR(buffer.as_mut_ptr())),
            &mut length,
        )
        .is_err()
        {
            return Vec::new();
        }
        buffer
            .split(|unit| *unit == 0)
            .filter(|tag| !tag.is_empty())
            .take(8)
            .map(String::from_utf16_lossy)
            .collect()
    }
}
