//! Что осталось обновить после перезапуска программы. Читается один раз.

use std::{fs, path::Path};

use serde::{Deserialize, Serialize};

use crate::{Error, http::unix_now, versions};

const FORMAT: u32 = 1;
/// Перезапуск занимает минуты; более старая запись — забытая, а не только что нажатая.
const MAX_AGE: u64 = 60 * 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub kind: versions::Kind,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Queue {
    format: u32,
    /// Секунды Unix.
    saved: u64,
    /// Папка игры, для которой нажали «Обновить всё».
    pub game: Option<String>,
    pub items: Vec<Item>,
}

impl Queue {
    pub fn new(game: Option<String>, items: Vec<Item>) -> Self {
        Self {
            format: FORMAT,
            saved: unix_now(),
            game,
            items,
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), Error> {
        let bytes = serde_json::to_vec(self).map_err(|_| Error::Disk {
            path: path.into(),
            kind: std::io::ErrorKind::InvalidData,
        })?;
        versions::write_atomic(path, &bytes)
    }

    /// Забирает очередь: второй вызов вернёт `None`. Повреждённая и устаревшая
    /// отбрасываются.
    pub fn take(path: &Path) -> Option<Self> {
        let mut name = path.file_name()?.to_os_string();
        name.push(".taken");
        let taken = path.with_file_name(name);
        // Сначала забрать: сбой при разборе не должен повторяться при каждом запуске.
        fs::rename(path, &taken).ok()?;
        let bytes = fs::read(&taken);
        let _ = fs::remove_file(&taken);
        let queue: Self = serde_json::from_slice(&bytes.ok()?).ok()?;
        // Запись «из будущего» — переведённые часы: её возраст неизвестен.
        let fresh = unix_now().abs_diff(queue.saved) <= MAX_AGE;
        (queue.format == FORMAT && fresh).then_some(queue)
    }
}
