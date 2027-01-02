//! Запоминание темы и языка в папке настроек.

use std::fs;
use std::path::PathBuf;

use crate::model::i18n::Lang;

pub const THEME: &str = "theme.txt";
pub const LANGUAGE: &str = "language.txt";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Mode {
    #[default]
    System,
    Light,
    Dark,
}

/// Выбор языка: `None` — как в системе.
pub fn parse_lang(s: &str) -> Option<Lang> {
    Lang::find(s.trim())
}

pub fn lang_name(lang: Option<Lang>) -> &'static str {
    lang.map_or("system", Lang::code)
}

impl Mode {
    pub fn parse(s: &str) -> Mode {
        match s.trim() {
            "light" => Mode::Light,
            "dark" => Mode::Dark,
            _ => Mode::System,
        }
    }
    pub fn light(self, system_light: bool) -> bool {
        match self {
            Mode::System => system_light,
            Mode::Light => true,
            Mode::Dark => false,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Mode::System => "system",
            Mode::Light => "light",
            Mode::Dark => "dark",
        }
    }
}

/// `dirs` — каталоги в порядке предпочтения.
pub fn load(dirs: &[PathBuf], file: &str) -> String {
    /* запасной файл новее, если рядом с EXE писать нельзя */
    dirs.iter()
        .filter_map(|d| {
            let path = d.join(file);
            let time = fs::metadata(&path).ok()?.modified().ok()?;
            Some((time, fs::read_to_string(path).ok()?))
        })
        .max_by_key(|x| x.0)
        .map_or_else(String::new, |x| x.1)
}

/// «Как в системе» тоже записывается, чтобы старый файл в другом каталоге не вернулся.
pub fn save(dirs: &[PathBuf], file: &str, value: &str) {
    for dir in dirs {
        if fs::create_dir_all(dir).is_ok() && fs::write(dir.join(file), value).is_ok() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_fallback() {
        let root = std::env::temp_dir().join(format!("kikita-prefs-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let blocker = root.join("file");
        fs::write(&blocker, "x").unwrap();
        /* первый каталог недоступен: на его месте файл */
        let dirs = vec![blocker.join("sub"), root.join("data")];
        let mode_of = |dirs: &[PathBuf]| Mode::parse(&load(dirs, THEME));
        assert_eq!(mode_of(&dirs), Mode::System);
        for mode in [Mode::Light, Mode::Dark, Mode::System] {
            save(&dirs, THEME, mode.name());
            assert_eq!(mode_of(&dirs), mode);
        }
        save(&dirs, LANGUAGE, lang_name(Some(Lang::En)));
        assert_eq!(parse_lang(&load(&dirs, LANGUAGE)), Some(Lang::En));
        assert_eq!(parse_lang(&load(&dirs, THEME)), None);
        fs::remove_dir_all(root).unwrap();
    }
}
