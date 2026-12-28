// Prevents an extra console window on Windows in release.
#![cfg_attr(
    any(not(debug_assertions), feature = "webext-qa"),
    windows_subsystem = "windows"
)]

fn main() -> std::process::ExitCode {
    if let Some(code) = zephium_desktop_lib::run_bridge() {
        std::process::exit(code);
    }
    zephium_desktop_lib::run();
    std::process::ExitCode::SUCCESS
}
