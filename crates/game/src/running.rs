//! Запущена ли игра из выбранной папки (имя EXE может быть любым).
//! Основа — `running_game`/`inspect` из Voice `system.rs`.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::client::Client;
use crate::detect::client_exe;
use crate::platform::{self, Platform};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunState {
    NotRunning,
    Running(u32),
    /// Проверить не удалось: считать, что запущена.
    Unknown,
}

impl RunState {
    /// Можно ли менять файлы игры.
    pub fn blocks(self) -> bool {
        self != Self::NotRunning
    }
}

pub fn run_state(platform: &dyn Platform, client: &Client, game: &Path) -> RunState {
    let Ok(processes) = platform.processes() else {
        return RunState::Unknown;
    };
    let Ok(game) = platform::canonical(game) else {
        return RunState::Unknown;
    };
    let Ok(entries) = std::fs::read_dir(&game) else {
        return RunState::Unknown;
    };
    // Имена EXE этой папки, которые могут быть игрой: для процессов без пути.
    let names: Vec<String> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")))
        .filter(|p| {
            platform.file_version(p).is_err() || client_exe(platform, client, p).0.is_some()
        })
        .filter_map(|p| Some(p.file_name()?.to_string_lossy().to_lowercase()))
        .collect();
    let game_key = platform::path_key(&game);
    let mut unknown = false;
    for process in processes {
        let Some(exe) = process.exe else {
            unknown |= names.contains(&process.name.to_lowercase());
            continue;
        };
        // Папка не открылась (чужой сетевой или subst-диск): сравнить пути нельзя.
        let Ok(exe) = platform::canonical(&exe) else {
            unknown |= names.contains(&process.name.to_lowercase());
            continue;
        };
        if exe.parent().map(platform::path_key).as_deref() != Some(game_key.as_str()) {
            continue;
        }
        if platform.file_version(&exe).is_err() {
            unknown = true;
        } else if client_exe(platform, client, &exe).0.is_some() {
            return RunState::Running(process.pid);
        }
    }
    if unknown {
        RunState::Unknown
    } else {
        RunState::NotRunning
    }
}

/// Ждёт закрытия игры. false — ожидание отменено.
pub fn wait_until_closed(
    platform: &dyn Platform,
    client: &Client,
    game: &Path,
    cancel: &AtomicBool,
    poll: Duration,
) -> bool {
    while !cancel.load(Ordering::Relaxed) {
        if !run_state(platform, client, game).blocks() {
            return true;
        }
        std::thread::sleep(poll);
    }
    false
}
