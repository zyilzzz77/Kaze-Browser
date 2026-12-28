// Prevents an extra console window on Windows in release.
#![cfg_attr(
    any(not(debug_assertions), feature = "webext-qa"),
    windows_subsystem = "windows"
)]

#[cfg(target_os = "windows")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> std::process::ExitCode {
    if let Some(code) = zephium_desktop_lib::run_bridge() {
        std::process::exit(code);
    }
    zephium_desktop_lib::run();
    std::process::ExitCode::SUCCESS
}
