//! Настройки программы: список установок игры и выбранная.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::client::LEGACY_ID;
use crate::error::Error;
use crate::fsops::FsOps;
use crate::install::writable;

const FILE: &str = "settings.json";
const FORMAT: u32 = 1;

/// Установка игры — папка и ID клиента.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Install {
    pub dir: PathBuf,
    pub client: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub format: u32,
    pub installs: Vec<Install>,
    pub selected: Option<usize>,
    /// Поле старого формата: одна папка без клиента.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game: Option<PathBuf>,
    /// Незнакомые поля не теряются.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Clone, Debug)]
pub struct Loaded {
    pub settings: Settings,
    /// Файл был повреждён; копия сохранена здесь.
    pub damaged: Option<PathBuf>,
}

/// Рядом с программой, а если туда нельзя писать — в папке пользователя.
pub fn choose_dir(program_dir: &Path, user_dir: &Path) -> PathBuf {
    if writable(program_dir) {
        program_dir.to_path_buf()
    } else {
        user_dir.to_path_buf()
    }
}

fn io(path: &Path, e: &std::io::Error) -> Error {
    Error::Io {
        path: path.to_path_buf(),
        kind: e.kind(),
        code: e.raw_os_error(),
    }
}

pub fn load(fs: &FsOps, dir: &Path) -> Result<Loaded, Error> {
    let path = dir.join(FILE);
    let data = match std::fs::read(&path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Loaded {
                settings: Settings::default(),
                damaged: None,
            });
        }
        Err(e) => return Err(io(&path, &e)),
    };
    let value = serde_json::from_slice::<serde_json::Value>(&data).ok();
    // Файл новой программы не переписываем.
    if let Some(format) = value
        .as_ref()
        .and_then(|v| v["format"].as_u64())
        .filter(|f| *f > u64::from(FORMAT))
    {
        return Err(Error::NewerSettings {
            format: u32::try_from(format).unwrap_or(u32::MAX),
        });
    }
    let Some(mut settings) = value.and_then(|v| serde_json::from_value::<Settings>(v).ok()) else {
        let mut n = 1;
        let mut copy = dir.join(format!("{FILE}.damaged-{n}"));
        while copy.exists() {
            n += 1;
            copy = dir.join(format!("{FILE}.damaged-{n}"));
        }
        fs.write_new(&copy, &data).map_err(|e| io(&copy, &e))?;
        return Ok(Loaded {
            settings: Settings::default(),
            damaged: Some(copy),
        });
    };
    if let Some(dir) = settings.game.take()
        && settings.installs.is_empty()
    {
        settings.installs.push(Install {
            dir,
            client: LEGACY_ID.into(),
        });
        settings.selected = Some(0);
    }
    Ok(Loaded {
        settings,
        damaged: None,
    })
}

pub fn save(fs: &FsOps, dir: &Path, settings: &Settings) -> Result<(), Error> {
    let path = dir.join(FILE);
    let settings = Settings {
        format: FORMAT,
        ..settings.clone()
    };
    let data = serde_json::to_vec_pretty(&settings).map_err(|_| Error::BadSpec)?;
    fs.create_dir_all(dir).map_err(|e| io(dir, &e))?;
    fs.write_atomic(&path, &data).map_err(|e| io(&path, &e))
}
