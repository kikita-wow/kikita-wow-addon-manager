//! Ошибка старта: окно с причиной, а если и окно не открыть — системное сообщение.

use std::path::PathBuf;

use slint::ComponentHandle;

use crate::model::i18n::{Arg, Lang, Msg, tr};
use crate::{FatalWindow, Theme, platform};

#[derive(Debug)]
pub enum Fatal {
    /// Папка настроек недоступна: путь и что ответила система.
    Data(PathBuf, String),
    /// Первая копия держит папку и не отвечает.
    Hung,
    Other(String),
}

impl From<String> for Fatal {
    fn from(error: String) -> Fatal {
        Fatal::Other(error)
    }
}

impl From<slint::PlatformError> for Fatal {
    fn from(error: slint::PlatformError) -> Fatal {
        Fatal::Other(error.to_string())
    }
}

/// `(что случилось и что делать, подробности)`.
pub fn message(error: &Fatal, lang: Lang) -> (String, String) {
    let detail = |text: &str| Msg::with("fatal.detail", [Arg::Text(text.into())]).render(lang);
    match error {
        Fatal::Data(dir, error) => (
            Msg::with("fatal.data", [Arg::Text(dir.display().to_string())]).render(lang),
            detail(error),
        ),
        Fatal::Hung => (tr(lang, "fatal.hung").into(), String::new()),
        Fatal::Other(error) => (tr(lang, "fatal.other").into(), detail(error)),
    }
}

/// `shot` и `exit_after` — для проверок.
pub fn show(
    error: &Fatal,
    lang: Lang,
    light: bool,
    shot: Option<PathBuf>,
    exit_after: Option<u64>,
) {
    let (text, detail) = message(error, lang);
    eprintln!("{text} {detail}");
    if window(lang, light, &text, &detail, shot, exit_after).is_err() {
        platform::message_box(tr(lang, "fatal.title"), &format!("{text}\n\n{detail}"));
    }
}

fn window(
    lang: Lang,
    light: bool,
    text: &str,
    detail: &str,
    shot: Option<PathBuf>,
    exit_after: Option<u64>,
) -> Result<(), slint::PlatformError> {
    let ui = FatalWindow::new()?;
    let theme = ui.global::<Theme>();
    theme.set_light(light);
    theme.set_t(if light { 1.0 } else { 0.0 });
    ui.set_heading(tr(lang, "fatal.title").into());
    ui.set_text(text.into());
    ui.set_detail(detail.into());
    ui.set_close_label(tr(lang, "fatal.close").into());
    ui.on_dismiss(|| {
        let _ = slint::quit_event_loop();
    });
    ui.show()?;
    if let Some(path) = shot {
        let weak = ui.as_weak();
        crate::after(1200, move || {
            if let Some(ui) = weak.upgrade()
                && let Err(e) = crate::snapshot(ui.window(), &path)
            {
                eprintln!("Снимок не сохранён: {e}");
            }
            let _ = slint::quit_event_loop();
        });
    }
    if let Some(ms) = exit_after {
        crate::after(ms, || {
            let _ = slint::quit_event_loop();
        });
    }
    slint::run_event_loop()
}

impl From<slint::EventLoopError> for Fatal {
    fn from(error: slint::EventLoopError) -> Fatal {
        Fatal::Other(error.to_string())
    }
}
