//! Последние удачные ответы о релизах и срок действия лимита.

use std::{collections::BTreeMap, fs, path::Path};

use serde::{Deserialize, Serialize};

use crate::Error;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub sha256: Option<String>,
    pub size: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    pub assets: Vec<Asset>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub etag: Option<String>,
    /// Секунды Unix.
    pub fetched_at: u64,
    /// Пусто — релизов нет.
    pub releases: Vec<Release>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Cache {
    pub repos: BTreeMap<String, Entry>,
    /// До этого времени (секунды Unix) API не спрашиваем.
    pub limited_until: Option<u64>,
}

impl Cache {
    /// Повреждённый или отсутствующий файл — пустой кэш.
    pub fn load(path: &Path) -> Self {
        fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), Error> {
        let bytes = serde_json::to_vec(self).map_err(|_| Error::Disk {
            path: path.into(),
            kind: std::io::ErrorKind::InvalidData,
        })?;
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir).map_err(|e| Error::disk(dir, &e))?;
        }
        let temporary = path.with_extension("tmp");
        fs::write(&temporary, bytes)
            .and_then(|()| fs::rename(&temporary, path))
            .map_err(|e| Error::disk(path, &e))
    }
}
