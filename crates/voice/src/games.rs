//! Какая из запущенных игр получает Voice: с аддоном, а из нескольких — активная.

use std::path::{Path, PathBuf};

use kikita_game::platform::{Platform, Process};
use kikita_game::running::{RunState, run_state};
use kikita_game::{CLIENTS, Client};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub pid: u32,
    pub dir: PathBuf,
}

/// Запущенные клиенты из таблицы `kikita-game`, в папке которых `has_addon` нашёл аддон.
/// `known` — известные папки игр: игру от имени другого пользователя система показывает
/// без пути, и найти её можно только по имени файла в них.
pub fn running(
    platform: &dyn Platform,
    known: &[PathBuf],
    has_addon: &dyn Fn(&Client, &Path) -> bool,
) -> Vec<Game> {
    let Ok(processes) = platform.processes() else {
        return Vec::new();
    };
    let dir_of = |p: &Process| p.exe.as_ref()?.parent().map(Path::to_path_buf);
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut games = Vec::new();
    for dir in processes.iter().filter_map(dir_of) {
        if seen.contains(&dir) {
            continue;
        }
        seen.push(dir.clone());
        for client in CLIENTS {
            if !has_addon(client, &dir) {
                continue;
            }
            let RunState::Running(pid) = run_state(platform, client, &dir) else {
                continue;
            };
            // Из одной папки могут работать несколько копий: выбирает `choose`.
            let name = processes.iter().find(|p| p.pid == pid).map(|p| &p.name);
            let copies = processes
                .iter()
                .filter(|p| Some(&p.name) == name && dir_of(p).as_ref() == Some(&dir));
            games.extend(copies.map(|p| Game {
                pid: p.pid,
                dir: dir.clone(),
            }));
            break;
        }
    }
    for dir in known.iter().filter(|d| !seen.contains(d)) {
        let hidden = processes
            .iter()
            .find(|p| p.exe.is_none() && !p.name.is_empty() && dir.join(&p.name).is_file());
        let Some(process) = hidden else { continue };
        if CLIENTS.iter().any(|client| {
            has_addon(client, dir) && run_state(platform, client, dir) == RunState::Unknown
        }) {
            games.push(Game {
                pid: process.pid,
                dir: dir.clone(),
            });
        }
    }
    games
}

/// Активная игра; без неё прежняя, иначе самая ранняя.
pub fn choose(
    games: Vec<Game>,
    current: Option<u32>,
    focused: &dyn Fn(u32) -> bool,
) -> Option<Game> {
    let found = |want: &dyn Fn(&Game) -> bool| games.iter().find(|g| want(g)).cloned();
    found(&|g| focused(g.pid))
        .or_else(|| found(&|g| Some(g.pid) == current))
        .or_else(|| games.iter().min_by_key(|g| g.pid).cloned())
}
