//! Узнаёт игру по содержимому папки и версии EXE, а не по названиям.
//! Основа — `is_client` и `is_client_exe` из `kikita-wow-voice-input/src/game.rs`.

use std::path::{Path, PathBuf};

use crate::client::{Client, Version};
use crate::error::Error;
use crate::platform::{self, Platform};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// Настоящий путь папки игры.
    pub dir: PathBuf,
    /// ID клиента.
    pub client: &'static str,
    pub exe: PathBuf,
    /// Версию прочитать не удалось, узнали по имени EXE: стоит уточнить у игрока.
    pub by_name: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Probe {
    Game(Found),
    /// Признаки игры есть, но версия другая.
    WrongVersion(Version),
    NotGame,
}

/// Находит существующий путь по частям без учёта регистра (нужно на Linux).
pub(crate) fn find_ci(root: &Path, parts: &[&str]) -> Option<PathBuf> {
    let mut path = root.to_path_buf();
    for part in parts {
        let direct = path.join(part);
        path = if std::fs::symlink_metadata(&direct).is_ok() {
            direct
        } else {
            std::fs::read_dir(&path)
                .ok()?
                .flatten()
                .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(part))?
                .path()
        };
    }
    Some(path)
}

/// Как [`find_ci`], но недостающие части просто дописываются.
pub(crate) fn join_ci(root: &Path, parts: &[&str]) -> PathBuf {
    parts.iter().fold(root.to_path_buf(), |path, part| {
        find_ci(&path, &[part]).unwrap_or_else(|| path.join(part))
    })
}

/// EXE игры клиента: `Some(by_name)`, `None` — не он.
pub(crate) fn client_exe(
    platform: &dyn Platform,
    client: &Client,
    exe: &Path,
) -> (Option<bool>, Option<Version>) {
    let named = exe.file_name().is_some_and(|n| {
        n.to_string_lossy()
            .eq_ignore_ascii_case(client.fallback_exe)
    });
    match platform.file_version(exe) {
        Ok(Some(v)) if v == client.exe_version => (Some(false), Some(v)),
        Ok(Some(v)) => (None, Some(v)),
        Ok(None) | Err(_) => (named.then_some(true), None),
    }
}

/// Проверяет ровно эту папку.
pub fn probe(platform: &dyn Platform, client: &Client, dir: &Path) -> Probe {
    let marked = client
        .markers
        .iter()
        .all(|m| find_ci(dir, m).is_some_and(|p| p.is_file()));
    if !marked {
        return Probe::NotGame;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Probe::NotGame;
    };
    let mut exes: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) && p.is_file())
        .collect();
    // Сначала обычное имя: его версия точнее говорит о клиенте.
    exes.sort_by_key(|p| {
        let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase());
        (
            name.as_deref() != Some(&client.fallback_exe.to_lowercase()),
            name,
        )
    });
    let mut by_name = None;
    let mut other = None;
    for exe in exes {
        match client_exe(platform, client, &exe) {
            (Some(false), _) => return Probe::Game(found(client, dir, exe, false)),
            (Some(true), _) => by_name = by_name.or(Some(exe)),
            (None, version) => other = other.or(version),
        }
    }
    match (by_name, other) {
        (Some(exe), _) => Probe::Game(found(client, dir, exe, true)),
        (None, Some(v)) => Probe::WrongVersion(v),
        (None, None) => Probe::NotGame,
    }
}

fn found(client: &Client, dir: &Path, exe: PathBuf, by_name: bool) -> Found {
    Found {
        dir: dir.to_path_buf(),
        client: client.id,
        exe,
        by_name,
    }
}

/// Разбирает выбор игрока: сама папка (или файл в ней), уровень выше, уровень ниже.
/// Ссылки раскрываются. Несколько результатов — несколько игр внутри выбранной папки.
pub fn resolve(
    platform: &dyn Platform,
    client: &Client,
    chosen: &Path,
) -> Result<Vec<Found>, Error> {
    let not_game = || Error::NotGame {
        dir: chosen.to_path_buf(),
    };
    let mut dir = platform::canonical(chosen).map_err(|_| not_game())?;
    if dir.is_file() {
        dir.pop();
    }
    let mut wrong = None;
    let mut check = |dir: &Path| match probe(platform, client, dir) {
        Probe::Game(found) => Some(found),
        Probe::WrongVersion(v) => {
            wrong.get_or_insert((dir.to_path_buf(), v));
            None
        }
        Probe::NotGame => None,
    };
    if let Some(found) = check(&dir) {
        return Ok(vec![found]);
    }
    if let Some(found) = dir.parent().and_then(&mut check) {
        return Ok(vec![found]);
    }
    let below: Vec<Found> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| check(&e.path()))
        .collect();
    if !below.is_empty() {
        return Ok(below);
    }
    Err(match wrong {
        Some((dir, found)) => Error::WrongVersion { dir, found },
        None => not_game(),
    })
}

/// Что стало с прошлым выбором.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Previous {
    Ok(Found),
    /// Диск отключён: выбор не стирать, проверить позже.
    DriveUnavailable,
    /// Папку перенесли или удалили.
    Missing,
    NotGame,
    WrongVersion(Version),
}

pub fn check_previous(platform: &dyn Platform, client: &Client, dir: &Path) -> Previous {
    if !platform.volume_present(dir) {
        return Previous::DriveUnavailable;
    }
    let Ok(real) = platform::canonical(dir) else {
        return Previous::Missing;
    };
    match probe(platform, client, &real) {
        Probe::Game(found) => Previous::Ok(found),
        Probe::WrongVersion(v) => Previous::WrongVersion(v),
        Probe::NotGame => Previous::NotGame,
    }
}
