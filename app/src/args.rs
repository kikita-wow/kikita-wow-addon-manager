//! Аргументы командной строки: ярлыки игрока и проверки.

use std::path::PathBuf;

use crate::model::data::ADDONS;
use crate::model::i18n::{LANGUAGES, Lang};
use crate::model::sim::SCENARIOS;
use crate::prefs::parse_lang;

#[derive(Debug, PartialEq)]
pub struct Args {
    pub scenario: String,
    /// `Some(true)` — светлая; тема из аргумента не запоминается.
    pub light: Option<bool>,
    /// Язык из аргумента тоже не запоминается.
    pub lang: Option<Lang>,
    /// Тема панели задач для проверки значка вместо системной.
    pub panel: Option<bool>,
    pub size: (u32, u32),
    pub select: Option<String>,
    pub open: Option<String>,
    /// Сценарий действий для замеров и снимков: `tour` или `install`.
    pub demo: Option<String>,
    pub shot: Option<PathBuf>,
    pub shot_after: u64,
    pub exit_after: Option<u64>,
    pub maximized: bool,
    /// Запуск вместе с системой.
    pub autostart: bool,
    /// Без окна, значком у часов.
    pub minimized: bool,
    /// Имитация вместо настоящего ядра: для разработки и снимков.
    pub mock: bool,
    /// Запустить игру со входом, когда всё готово (ярлыки прежних версий).
    pub launch_game: bool,
    /// Папка игры для настоящего режима: автопоиск не запускается.
    pub game: Option<PathBuf>,
    /// Папка настроек настоящего режима.
    pub data: Option<PathBuf>,
    /// Свой каталог и ключ для сквозной проверки; только в отладочной сборке.
    pub sources: Option<PathBuf>,
}

const OPEN: [&str; 15] = [
    "report",
    "tip-mark",
    "tip-lang",
    "card",
    "details",
    "wipe",
    "wipe-addon",
    "journal",
    "settings",
    "profile",
    "folder",
    "confirm",
    "language",
    "games",
    "speech",
];

pub fn parse(items: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut a = Args {
        scenario: "updates".into(),
        light: None,
        lang: None,
        panel: None,
        size: (1000, 660),
        select: None,
        open: None,
        demo: None,
        shot: None,
        shot_after: 2200,
        exit_after: None,
        maximized: false,
        autostart: false,
        minimized: false,
        mock: false,
        launch_game: false,
        game: None,
        data: None,
        sources: None,
    };
    let mut items = items.into_iter();
    while let Some(key) = items.next() {
        if key == "--maximized" {
            a.maximized = true;
            continue;
        }
        if key == "--autostart" {
            a.autostart = true;
            continue;
        }
        if key == "--minimized" {
            a.minimized = true;
            continue;
        }
        if key == "--mock" {
            a.mock = true;
            continue;
        }
        if key == "--launch-game" {
            a.launch_game = true;
            continue;
        }
        /* прежние ярлыки, автозапуск и перезапуск: настоящий режим и так обычный */
        if key == "--real" {
            continue;
        }
        let value = items
            .next()
            .ok_or_else(|| format!("Нет значения для {key}"))?;
        let one_of = |list: &[&str]| {
            if list.contains(&value.as_str()) {
                Ok(value.clone())
            } else {
                Err(format!("{key}: «{value}», доступны: {}", list.join(", ")))
            }
        };
        let number = || {
            value
                .parse::<u64>()
                .map_err(|_| format!("{key}: нужно число"))
        };
        match key.as_str() {
            "--scenario" => a.scenario = one_of(&SCENARIOS.map(|s| s.name))?,
            "--theme" => a.light = Some(one_of(&["light", "dark"])? == "light"),
            "--panel" => a.panel = Some(one_of(&["light", "dark"])? == "light"),
            "--lang" => a.lang = parse_lang(&one_of(&LANGUAGES.map(|l| l.code))?),
            "--open" => a.open = Some(one_of(&OPEN)?),
            "--demo" => {
                a.demo = Some(one_of(&[
                    "tour",
                    "install",
                    "install-one",
                    "speech",
                    "wipe",
                    "hide",
                    "start",
                    "update-all",
                ])?)
            }
            "--select" => a.select = Some(one_of(&ADDONS.map(|x| x.id))?),
            "--shot" => a.shot = Some(PathBuf::from(value)),
            "--game" => a.game = Some(PathBuf::from(value)),
            "--data" => a.data = Some(PathBuf::from(value)),
            "--sources" if cfg!(debug_assertions) => a.sources = Some(PathBuf::from(value)),
            "--shot-after" => a.shot_after = number()?,
            "--exit-after" => a.exit_after = Some(number()?),
            "--size" => {
                a.size = value
                    .split_once(['x', 'X'])
                    .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
                    .filter(|&(w, h)| (1..=10_000).contains(&w) && (1..=10_000).contains(&h))
                    .ok_or_else(|| format!("Неверный размер «{value}»"))?;
            }
            _ => return Err(format!("Неизвестный аргумент «{key}»")),
        }
    }
    if a.mock && (a.game.is_some() || a.data.is_some()) {
        return Err("--game и --data не действуют вместе с --mock".into());
    }
    /* сценарии нажимают кнопки сами: на настоящих данных им делать нечего */
    if !a.mock && a.data.is_none() && a.demo.is_some() {
        return Err("--demo действует только вместе с --mock или --data".into());
    }
    /* проверка не должна задеть настоящие настройки и игру */
    if a.game.is_some() != a.data.is_some() {
        return Err("--game и --data задаются вместе".into());
    }
    /* чужой ключ допустим только рядом с поддельной игрой */
    if a.sources.is_some() && a.data.is_none() {
        return Err("--sources действует только вместе с --data".into());
    }
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(v: &[&str]) -> Result<Args, String> {
        parse(v.iter().map(|s| s.to_string()))
    }

    #[test]
    fn options() {
        let a = run(&[
            "--scenario",
            "first",
            "--size",
            "460x680",
            "--theme",
            "light",
            "--select",
            "login",
        ])
        .unwrap();
        assert_eq!(
            (a.scenario.as_str(), a.size, a.light),
            ("first", (460, 680), Some(true))
        );
        assert_eq!(a.select.as_deref(), Some("login"));
        assert_eq!(run(&[]).unwrap().size, (1000, 660));
    }

    #[test]
    fn rejects_bad_input() {
        for bad in [
            &["--scenario", "x"][..],
            &["--size", "0x5"],
            &["--theme"],
            &["--nope", "1"],
            &["--game", "x"],
            &["--demo", "wipe"],
            &["--mock", "--game", "x", "--data", "y"],
        ] {
            assert!(run(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn real_by_default_and_old_keys_still_work() {
        assert!(!run(&[]).unwrap().mock);
        assert!(run(&["--mock", "--demo", "wipe"]).unwrap().mock);
        for old in [
            &["--real"][..],
            &["--real", "--autostart", "--minimized"],
            &["--launch-game"],
            &["--real", "--game", "x", "--data", "y"],
        ] {
            assert!(!run(old).unwrap().mock, "{old:?}");
        }
    }
}
