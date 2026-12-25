#[cfg(all(feature = "agentic-browser", any(target_os = "windows", test)))]
#[cfg_attr(all(target_os = "windows", not(test)), allow(dead_code))]
mod agent_cookie_preflight;
#[cfg(all(
    feature = "agentic-browser",
    any(target_os = "macos", target_os = "windows", test)
))]
mod agent_navigation;
#[cfg(any(test, all(target_os = "windows", feature = "agentic-browser")))]
mod agent_screenshot_buffer;
#[cfg(all(target_os = "macos", feature = "native-agentic-semantic-probe"))]
pub(crate) mod form_qualification;
#[cfg(all(
    feature = "agentic-browser",
    any(target_os = "macos", target_os = "windows", test)
))]
pub(crate) mod record_media;
#[cfg(all(
    feature = "agentic-browser",
    any(target_os = "macos", target_os = "windows", test)
))]
pub(crate) mod semantic_pixel_privacy;
#[cfg(all(
    feature = "agentic-browser",
    any(target_os = "macos", target_os = "windows", test)
))]
pub(crate) mod work_human_survey;
// Only the Windows runtime calls the action helpers; Windows tests keep them honest.
#[cfg(all(feature = "agentic-browser", any(target_os = "windows", test)))]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[cfg_attr(all(target_os = "windows", not(test)), allow(dead_code))]
mod agent_semantic_cdp_protocol;
#[cfg(all(feature = "agentic-browser", any(target_os = "windows", test)))]
pub(crate) mod agent_suspension;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) mod cosmetic_pull;
#[cfg(all(
    feature = "agentic-browser",
    any(target_os = "macos", target_os = "windows", test)
))]
#[cfg_attr(test, allow(dead_code))]
pub(crate) mod page_recipe;
#[cfg(all(
    feature = "agentic-browser",
    any(target_os = "macos", target_os = "windows", test)
))]
pub(crate) mod work_document_navigation;

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
pub use macos as imp;

#[cfg(target_os = "windows")]
pub mod windows;
#[cfg(target_os = "windows")]
pub use windows as imp;

#[cfg(all(unix, not(target_os = "macos")))]
pub mod linux;
#[cfg(all(unix, not(target_os = "macos")))]
pub use linux as imp;
pub(crate) mod content_pause;
pub(crate) mod content_protection;
pub(crate) mod top_document;

/// The frame's content ground in each theme (`--color-page`); native covers
/// paint it so a page that has not painted yet reads as the empty pane.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) const PAGE_GROUND_DARK: (u8, u8, u8) = (0x1a, 0x1a, 0x1d);
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) const PAGE_GROUND_LIGHT: (u8, u8, u8) = (0xf1, 0xf1, 0xf3);

/// The ground a chosen theme gives pages, light and dark; the constants above
/// while it is the default. Packed as `0x01rrggbb`, or 0 for the default.
#[cfg(target_os = "windows")]
static THEMED_GROUND: [std::sync::atomic::AtomicU32; 2] =
    [const { std::sync::atomic::AtomicU32::new(0) }; 2];

#[cfg(target_os = "windows")]
pub(crate) fn set_page_ground(light: Option<[u8; 3]>, dark: Option<[u8; 3]>) {
    for (slot, ground) in THEMED_GROUND.iter().zip([light, dark]) {
        let packed = ground.map_or(0, |[r, g, b]| u32::from_be_bytes([1, r, g, b]));
        slot.store(packed, std::sync::atomic::Ordering::Release);
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn page_ground(dark: bool) -> (u8, u8, u8) {
    let packed = THEMED_GROUND[usize::from(dark)].load(std::sync::atomic::Ordering::Acquire);
    match packed.to_be_bytes() {
        [0, ..] if dark => PAGE_GROUND_DARK,
        [0, ..] => PAGE_GROUND_LIGHT,
        [_, r, g, b] => (r, g, b),
    }
}

// The codec is the engine's one optional image dependency, which every
// production build enables.
#[cfg(all(feature = "agentic-browser", any(target_os = "windows", test)))]
pub(crate) mod preview_image;
