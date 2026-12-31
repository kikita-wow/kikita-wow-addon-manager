#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(unsafe_op_in_unsafe_fn)]
#[cfg(windows)]
mod ui;

fn main() {
    #[cfg(debug_assertions)]
    if std::env::args().any(|a| a == "--ui-smoke")
        || std::env::current_exe().is_ok_and(|p| {
            p.file_stem()
                .is_some_and(|s| s == "KikitaWoWAddonManager-ui-smoke")
        })
    {
        // Изолированные данные для проверки окна без игры и микрофона.
        let root = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join("ui-smoke-data");
        unsafe {
            std::env::set_var("KIKITA_UI_SMOKE", "1");
            std::env::set_var("KIKITA_WOW_VOICE_HOME", root);
        }
    }
    std::panic::set_hook(Box::new(|error| {
        use std::io::Write;
        let path = std::env::current_exe()
            .unwrap_or_default()
            .with_file_name("KikitaWoWAddonManager.log");
        let full = std::fs::metadata(&path).is_ok_and(|m| m.len() > 512 * 1024);
        if let Ok(mut log) = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(!full)
            .truncate(full)
            .open(path)
        {
            let _ = writeln!(
                log,
                "version={} {error}\n{}",
                env!("CARGO_PKG_VERSION"),
                std::backtrace::Backtrace::force_capture()
            );
        }
    }));
    #[cfg(windows)]
    ui::run();
}
