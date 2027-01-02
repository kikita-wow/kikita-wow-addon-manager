//! Язык речи фонового модуля: что показывать и что можно просить.
//! Список языков и наборов присылает окружение (каталог моделей).

use super::env::{Language, SpeechDownload};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ModelUpdate {
    #[default]
    None,
    Available,
    /// Новой версии набора нужен более новый движок.
    NeedsProgram,
}

/// Набор моделей: общий у нескольких языков.
#[derive(Debug, PartialEq, Eq)]
pub struct Pack {
    pub key: String,
    pub bytes: u64,
    pub installed: bool,
    /// Названия языков через запятую.
    pub names: String,
}

#[derive(Default)]
pub struct Speech {
    /// Действующий язык.
    pub active: String,
    pub languages: Vec<Language>,
    pub download: Option<SpeechDownload>,
    /// Язык, который не удалось получить: для «Повторить».
    pub failed: Option<String>,
    pub update: ModelUpdate,
}

impl Speech {
    pub fn find(&self, code: &str) -> Option<&Language> {
        self.languages.iter().find(|l| l.code == code)
    }

    pub fn current(&self) -> Option<&Language> {
        self.find(&self.active)
    }

    pub fn active_name(&self) -> &str {
        self.current().map_or("", |l| &l.name)
    }

    /// Набор действующего языка на месте. Пока каталог не пришёл, не пугаем «восстановлением».
    pub fn ready(&self) -> bool {
        self.current().is_none_or(|l| l.installed)
    }

    /// Скачанные языки первыми, дальше по порядку каталога.
    pub fn sorted(&self) -> Vec<&Language> {
        let mut list: Vec<_> = self.languages.iter().collect();
        list.sort_by_key(|l| !l.installed);
        list
    }

    /// Быстрый переход по букве: следующий после `from` язык на эту букву.
    pub fn jump(&self, from: usize, letter: &str) -> Option<usize> {
        let letter = letter.to_lowercase();
        let list = self.sorted();
        (1..=list.len())
            .map(|step| (from + step) % list.len())
            .find(|&i| list[i].name.to_lowercase().starts_with(&letter))
    }

    pub fn packs(&self) -> Vec<Pack> {
        let mut packs: Vec<Pack> = Vec::new();
        for l in &self.languages {
            match packs.iter_mut().find(|p| p.key == l.pack) {
                Some(p) => {
                    p.names.push_str(", ");
                    p.names.push_str(&l.name);
                }
                None => packs.push(Pack {
                    key: l.pack.clone(),
                    bytes: l.bytes,
                    installed: l.installed,
                    names: l.name.clone(),
                }),
            }
        }
        packs
    }
}
