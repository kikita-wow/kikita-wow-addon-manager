//! Поиск игры: прошлый выбор → запущенная → реестр → ярлыки → постоянные диски.
//! Основа — `find_clients`, `scan` (Voice `game.rs`) и `game_hints` (Voice `system.rs`).

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::client::Client;
use crate::detect::{Found, Probe, probe};
use crate::platform::{self, Platform};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Previous,
    Running,
    Registry,
    Shortcut,
    Disk,
}

#[derive(Clone, Debug)]
pub struct Options {
    /// Прошлые выборы игрока.
    pub previous: Vec<PathBuf>,
    /// Корни обхода; `None` — постоянные диски системы.
    pub roots: Option<Vec<PathBuf>>,
    pub max_depth: usize,
    pub time_limit: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            previous: Vec::new(),
            roots: None,
            max_depth: 6,
            time_limit: Duration::from_secs(120),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub found: Vec<(Source, Found)>,
    /// Вышло время: часть папок не просмотрена.
    pub timed_out: bool,
    pub cancelled: bool,
}

struct Search<'a, F> {
    platform: &'a dyn Platform,
    client: &'a Client,
    cancel: &'a AtomicBool,
    started: Instant,
    limit: Duration,
    seen: HashSet<String>,
    summary: Summary,
    on_found: F,
}

impl<F: FnMut(Source, &Found)> Search<'_, F> {
    fn stopped(&mut self) -> bool {
        if self.cancel.load(Ordering::Relaxed) {
            self.summary.cancelled = true;
        } else if self.started.elapsed() >= self.limit {
            self.summary.timed_out = true;
        }
        self.summary.cancelled || self.summary.timed_out
    }

    /// true — это игра (новая или уже найденная).
    fn offer(&mut self, source: Source, dir: &Path) -> bool {
        let Ok(mut real) = platform::canonical(dir) else {
            return false;
        };
        // Реестр (`GamePath`) указывает на EXE, а не на папку.
        if real.is_file() {
            real.pop();
        }
        let key = platform::path_key(&real);
        if self.seen.contains(&key) {
            return true;
        }
        let Probe::Game(found) = probe(self.platform, self.client, &real) else {
            return false;
        };
        self.seen.insert(key);
        (self.on_found)(source, &found);
        self.summary.found.push((source, found));
        true
    }

    fn hints(&mut self, options: &Options) {
        for dir in &options.previous {
            if self.stopped() {
                return;
            }
            self.offer(Source::Previous, dir);
        }
        // Неподдерживаемый или отказавший источник просто пропускается.
        let running = self.platform.processes().unwrap_or_default();
        for exe in running.iter().filter_map(|p| p.exe.as_deref()) {
            if self.stopped() {
                return;
            }
            if let Some(dir) = exe.parent() {
                self.offer(Source::Running, dir);
            }
        }
        for dir in self
            .platform
            .registry_paths(self.client.registry)
            .unwrap_or_default()
        {
            if self.stopped() {
                return;
            }
            self.offer(Source::Registry, &dir);
        }
        if self.stopped() {
            return;
        }
        for target in self.platform.shortcut_targets().unwrap_or_default() {
            // Ярлык может вести на EXE или на лаунчер в подпапке игры.
            for dir in target.ancestors().skip(1).take(2) {
                if self.stopped() {
                    return;
                }
                self.offer(Source::Shortcut, dir);
            }
        }
    }

    /// Обход в ширину: игра обычно лежит неглубоко.
    fn walk(&mut self, roots: Vec<PathBuf>, max_depth: usize) {
        // Первая часть первого признака: без неё папку можно не проверять.
        let first = self.client.markers.first().and_then(|m| m.first()).copied();
        let mut queue: VecDeque<(PathBuf, usize)> = roots.into_iter().map(|r| (r, 0)).collect();
        while let Some((dir, depth)) = queue.pop_front() {
            if self.stopped() {
                return;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut children = Vec::new();
            let mut candidate = first.is_none();
            for entry in entries.flatten() {
                if self.stopped() {
                    return;
                }
                let name = entry.file_name().to_string_lossy().to_lowercase();
                candidate |= first.is_some_and(|f| f.to_lowercase() == name);
                // Для ссылок и junction is_dir ложно: в них не ходим, чтобы не зациклиться.
                if entry.file_type().is_ok_and(|t| t.is_dir())
                    && !name.starts_with('.')
                    && !self.platform.skip_dirs().contains(&name.as_str())
                {
                    children.push(entry.path());
                }
            }
            if candidate && self.offer(Source::Disk, &dir) {
                continue;
            }
            if depth < max_depth {
                queue.extend(children.into_iter().map(|c| (c, depth + 1)));
            }
        }
    }
}

/// Поиск в текущем потоке. `on_found` вызывается сразу при каждой находке.
pub fn search(
    platform: &dyn Platform,
    client: &Client,
    options: &Options,
    cancel: &AtomicBool,
    on_found: impl FnMut(Source, &Found),
) -> Summary {
    let mut search = Search {
        platform,
        client,
        cancel,
        started: Instant::now(),
        limit: options.time_limit,
        seen: HashSet::new(),
        summary: Summary::default(),
        on_found,
    };
    search.hints(options);
    if !search.stopped() {
        let roots = options
            .roots
            .clone()
            .unwrap_or_else(|| platform.fixed_drives().unwrap_or_default());
        search.walk(roots, options.max_depth);
    }
    search.summary
}

#[derive(Clone, Debug)]
pub enum Event {
    Found(Source, Found),
    Finished(Summary),
}

/// Поиск в фоне. Отмена — [`Handle::cancel`] или уничтожение `Handle`.
pub struct Handle {
    pub events: Receiver<Event>,
    cancel: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Handle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    /// Ждёт окончания потока.
    pub fn join(mut self) {
        if let Some(thread) = self.thread.take() {
            // Паника потока видна по отсутствию события Finished.
            let _ = thread.join();
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // После join поток уже закончен, флаг ни на что не влияет.
        self.cancel();
    }
}

pub fn spawn(platform: Arc<dyn Platform>, client: Client, options: Options) -> Handle {
    let (tx, events) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let thread = std::thread::spawn(move || {
        let summary = search(&*platform, &client, &options, &flag, |source, found| {
            // Получатель мог закрыться: тогда результат никому не нужен.
            let _ = tx.send(Event::Found(source, found.clone()));
        });
        let _ = tx.send(Event::Finished(summary));
    });
    Handle {
        events,
        cancel,
        thread: Some(thread),
    }
}
