//! Переводы: по файлу `lang/*.txt` на язык (`ключ = текст`, `\n` и `\\` экранируются).
//! Новый язык — файл и запись в `LANGUAGES`; экраны строят меню по этому списку.

use std::collections::HashMap;
use std::sync::OnceLock;

pub struct Language {
    pub code: &'static str,
    /// Название на самом языке.
    pub name: &'static str,
    source: &'static str,
    /// Номер формы в `одна|две|пять`.
    plural: fn(usize) -> usize,
}

fn east_slavic(n: usize) -> usize {
    match (n % 10, n % 100) {
        (_, 11..=14) => 2,
        (1, _) => 0,
        (2..=4, _) => 1,
        _ => 2,
    }
}

fn germanic(n: usize) -> usize {
    usize::from(n != 1)
}

pub const LANGUAGES: [Language; 2] = [
    Language {
        code: "ru",
        name: "Русский",
        source: include_str!("../../lang/ru.txt"),
        plural: east_slavic,
    },
    Language {
        code: "en",
        name: "English",
        source: include_str!("../../lang/en.txt"),
        plural: germanic,
    },
];

/// Номер записи в `LANGUAGES`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Lang(pub usize);

#[allow(non_upper_case_globals)]
impl Lang {
    pub const Ru: Lang = Lang(0);
    pub const En: Lang = Lang(1);

    pub fn find(code: &str) -> Option<Lang> {
        LANGUAGES
            .iter()
            .position(|l| l.code.eq_ignore_ascii_case(code))
            .map(Lang)
    }

    /// По метке языка системы (`ru-RU`, `ru_RU.UTF-8`, `uk-UA`): нет перевода — английский.
    pub fn from_tag(tag: &str) -> Lang {
        tag.split(['-', '_', '.', '@'])
            .next()
            .and_then(Lang::find)
            .unwrap_or(Lang::En)
    }

    pub fn code(self) -> &'static str {
        LANGUAGES[self.0].code
    }
}

fn parse(source: &'static str) -> HashMap<&'static str, String> {
    source
        .lines()
        .filter_map(|line| line.split_once(" = "))
        .map(|(key, value)| {
            let mut out = String::with_capacity(value.len());
            let mut chars = value.chars();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => match chars.next() {
                        Some('n') => out.push('\n'),
                        Some(other) => out.push(other),
                        None => {}
                    },
                    _ => out.push(c),
                }
            }
            (key, out)
        })
        .collect()
}

fn table(lang: Lang) -> &'static HashMap<&'static str, String> {
    static TABLES: [OnceLock<HashMap<&str, String>>; LANGUAGES.len()] =
        [const { OnceLock::new() }; LANGUAGES.len()];
    TABLES[lang.0].get_or_init(|| parse(LANGUAGES[lang.0].source))
}

/// Неизвестный ключ возвращается как есть, чтобы пропуск был заметен.
pub fn tr(lang: Lang, key: &str) -> &str {
    table(lang).get(key).map_or(key, String::as_str)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Arg {
    /// Непереводимое: имена, пути, версии.
    Text(String),
    Key(&'static str),
    Num(usize),
    /// Число с существительным в нужной форме.
    Count(&'static str, usize),
}

impl From<&str> for Arg {
    fn from(text: &str) -> Arg {
        Arg::Text(text.into())
    }
}

/// Сообщение без языка: переводится в момент показа.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Msg {
    pub key: &'static str,
    pub args: Vec<Arg>,
}

impl From<&'static str> for Msg {
    fn from(key: &'static str) -> Msg {
        Msg {
            key,
            args: Vec::new(),
        }
    }
}

impl Msg {
    pub fn with(key: &'static str, args: impl IntoIterator<Item = Arg>) -> Msg {
        Msg {
            key,
            args: args.into_iter().collect(),
        }
    }

    pub fn render(&self, lang: Lang) -> String {
        if self.key.is_empty() {
            return String::new();
        }
        let mut out = tr(lang, self.key).to_string();
        for (i, arg) in self.args.iter().enumerate() {
            let value = match arg {
                Arg::Text(t) => t.clone(),
                Arg::Key(k) => tr(lang, k).into(),
                Arg::Num(n) => n.to_string(),
                Arg::Count(k, n) => {
                    let word = tr(lang, k)
                        .split('|')
                        .nth((LANGUAGES[lang.0].plural)(*n))
                        .unwrap_or("");
                    format!("{n} {word}")
                }
            };
            out = out.replace(&format!("{{{i}}}"), &value);
        }
        out
    }
}

pub fn join(lang: Lang, lines: &[Msg]) -> String {
    lines
        .iter()
        .map(|m| m.render(lang))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(s: &str) -> Vec<bool> {
        (0..6).map(|i| s.contains(&format!("{{{i}}}"))).collect()
    }

    #[test]
    fn tables_match() {
        let (ru, en) = (table(Lang::Ru), table(Lang::En));
        for lang in [Lang::Ru, Lang::En] {
            let lines = LANGUAGES[lang.0].source.lines().count();
            assert_eq!(
                table(lang).len(),
                lines,
                "повтор ключа или строка без « = »"
            );
        }
        let keys = |t: &HashMap<&'static str, String>| {
            let mut k: Vec<_> = t.keys().copied().collect();
            k.sort_unstable();
            k
        };
        assert_eq!(keys(ru), keys(en));
        for (key, text) in ru {
            assert!(!text.trim().is_empty(), "пусто: {key}");
            assert!(!en[key].trim().is_empty(), "empty: {key}");
            assert_eq!(placeholders(text), placeholders(&en[key]), "{key}");
        }
    }

    #[test]
    fn plural_forms() {
        let count = |lang, n| Msg::with("sum.done", [Arg::Count("count.addons", n)]).render(lang);
        for (n, word) in [
            (1, "аддон"),
            (3, "аддона"),
            (5, "аддонов"),
            (11, "аддонов"),
            (21, "аддон"),
        ] {
            assert_eq!(count(Lang::Ru, n), format!("Готово: {n} {word}"));
        }
        assert_eq!(count(Lang::En, 1), "Done: 1 addon");
        assert_eq!(count(Lang::En, 21), "Done: 21 addons");
    }

    #[test]
    fn system_tags() {
        assert_eq!(Lang::from_tag("ru-RU"), Lang::Ru);
        assert_eq!(Lang::from_tag("ru_RU.UTF-8"), Lang::Ru);
        for other in ["uk-UA", "en-US", "be_BY", "C", "", "rus"] {
            assert_eq!(Lang::from_tag(other), Lang::En, "{other}");
        }
    }

    /// Каждый ключ из экранов есть в таблицах.
    #[test]
    fn ui_keys_exist() {
        let sources = [
            include_str!("../../ui/app.slint"),
            include_str!("../../ui/views/titlebar.slint"),
            include_str!("../../ui/views/top.slint"),
            include_str!("../../ui/views/list.slint"),
            include_str!("../../ui/views/card.slint"),
            include_str!("../../ui/views/module.slint"),
            include_str!("../../ui/views/login.slint"),
            include_str!("../../ui/views/journal.slint"),
            include_str!("../../ui/views/dialogs.slint"),
            include_str!("../../ui/views/settings.slint"),
            include_str!("../../ui/views/speech.slint"),
        ];
        for source in sources {
            for part in source.split("Tr.t(\"").skip(1) {
                let key = part.split('"').next().unwrap_or("");
                assert!(table(Lang::Ru).contains_key(key), "{key}");
            }
        }
    }
}
