//! Установка с журналом: после прерывания на любом шаге остаётся рабочая прежняя
//! или новая версия. Замена через staging и rename — по образцу `install`/`swap`
//! из `kikita-wow-addon-manager/src/lib.rs`.
//!
//! Всё служебное лежит в `<родитель папки аддонов>/.kikita` (тот же том):
//! `lock`, `journal.json`, `staging/<tx>/`, `backups/<аддон>/<tx>/`.

use std::fs::{self, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::archive::{self, AddonSpec, Limits, Package};
use crate::client::Client;
use crate::detect::{Probe, find_ci, join_ci, probe};
use crate::error::Error;
use crate::fsops::{FsOps, temp_of};
use crate::platform::{self, IoClass, Platform, classify};
use crate::running::{RunState, run_state};

const WORK: &str = ".kikita";
const JOURNAL: &str = "journal.json";
const MARKER: &str = "backup.json";
const PROGRAM: &str = "kikita-game";
const FORMAT: u32 = 1;
/// Сколько копий аддона хранить.
pub const KEEP_BACKUPS: usize = 3;

/// Повторы, когда файл занят.
#[derive(Clone, Copy, Debug)]
pub struct Retry {
    pub attempts: u32,
    pub delay: Duration,
}

impl Default for Retry {
    fn default() -> Self {
        Self {
            attempts: 5,
            delay: Duration::from_millis(200),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Request<'a> {
    pub game: &'a Path,
    pub addon: &'a AddonSpec,
    pub archive: &'a Path,
    /// SHA-256 из каталога или релиза.
    pub sha256: &'a str,
    /// Ожидаемая версия из TOC.
    pub version: &'a str,
}

#[derive(Clone, Debug)]
pub struct Installed {
    pub previous: Option<String>,
    /// Копия прежней папки.
    pub backup: Option<PathBuf>,
    /// Сохраняемые файлы, не прошедшие проверку (повреждены или пусты): в новой
    /// версии вместо них чистые, а прежние лежат рядом с копией.
    pub damaged: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddonState {
    Missing,
    /// Нет TOC или перечисленного в нём файла: предложить восстановить.
    Incomplete,
    Installed {
        version: Option<String>,
    },
}

/// Что сделало восстановление.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Recovered {
    Nothing,
    /// Замена не начиналась: убраны временные файлы, прежняя версия на месте.
    Discarded {
        folder: String,
    },
    /// Начатая замена доведена до конца.
    Completed {
        folder: String,
    },
    /// Возвращена прежняя версия.
    RolledBack {
        folder: String,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Phase {
    /// Собирается новая версия; аддон не тронут.
    Staging,
    /// Новая версия целиком на диске, идут переименования.
    Swap,
    /// Решено отказаться: временное можно удалять.
    Abort,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Journal {
    format: u32,
    tx: String,
    folder: String,
    phase: Phase,
    had_previous: bool,
}

#[derive(Deserialize, Serialize)]
struct Marker {
    created_by: String,
    format: u32,
    id: String,
    folder: String,
}

/// Перенесённые файлы: путь и прочитанное содержимое (`None` — файла не было).
type Carried = Vec<(String, Option<Vec<u8>>)>;

/// Непригодные сохраняемые файлы: путь и содержимое.
type Damaged = Vec<(String, Vec<u8>)>;

/// Больше этого сохраняемый файл не читается в память.
const MAX_DAMAGED: u64 = 16 * 1024 * 1024;

/// Есть ли в папке TOC: без него это не аддон.
fn has_toc(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|e| {
            e.path()
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("toc"))
        })
    })
}

/// Пути одной установки игры.
struct Layout {
    root: PathBuf,
    addons: PathBuf,
    work: PathBuf,
}

impl Layout {
    fn journal(&self) -> PathBuf {
        self.work.join(JOURNAL)
    }
    fn staging(&self, tx: &str) -> PathBuf {
        self.work.join("staging").join(tx)
    }
    fn backups(&self, folder: &str) -> PathBuf {
        self.work.join("backups").join(folder)
    }
    fn target(&self, folder: &str) -> PathBuf {
        join_ci(&self.addons, &[folder])
    }

    /// Ниже настоящей папки игры не должно быть ссылок.
    fn no_links(&self, path: &Path) -> Result<(), Error> {
        for part in path.ancestors().take_while(|p| *p != self.root) {
            if fs::symlink_metadata(part).is_ok_and(|m| m.file_type().is_symlink() || !m.is_dir()) {
                return Err(Error::UnsafePath {
                    path: part.to_path_buf(),
                });
            }
        }
        Ok(())
    }
}

pub struct Installer<'a> {
    pub client: &'a Client,
    pub platform: &'a dyn Platform,
    pub fs: FsOps,
    pub retry: Retry,
    pub limits: Limits,
}

impl<'a> Installer<'a> {
    pub fn new(client: &'a Client, platform: &'a dyn Platform) -> Self {
        Self {
            client,
            platform,
            fs: FsOps::default(),
            retry: Retry::default(),
            limits: Limits::default(),
        }
    }

    fn io(&self, e: &io::Error, path: &Path) -> Error {
        let path = path.to_path_buf();
        match classify(e) {
            IoClass::Busy => Error::Busy { path },
            IoClass::Denied => Error::NoPermission { path },
            IoClass::NoSpace => Error::NoSpace {
                path,
                need: None,
                free: None,
            },
            IoClass::Other => Error::Io {
                path,
                kind: e.kind(),
                code: e.raw_os_error(),
            },
        }
    }

    fn layout(&self, game: &Path) -> Result<Layout, Error> {
        let root = platform::canonical(game).map_err(|_| Error::NotGame {
            dir: game.to_path_buf(),
        })?;
        let addons = join_ci(&root, self.client.addons);
        let work = addons.parent().unwrap_or(&root).join(WORK);
        let layout = Layout { root, addons, work };
        layout.no_links(&layout.addons)?;
        layout.no_links(&layout.work)?;
        Ok(layout)
    }

    fn closed(&self, game: &Path) -> Result<(), Error> {
        match run_state(self.platform, self.client, game) {
            RunState::NotRunning => Ok(()),
            RunState::Running(pid) => Err(Error::GameRunning { pid: Some(pid) }),
            RunState::Unknown => Err(Error::GameRunning { pid: None }),
        }
    }

    /// Одна операция над игрой одновременно. Замок снимает система и после сбоя.
    fn lock(&self, layout: &Layout) -> Result<fs::File, Error> {
        self.fs
            .create_dir_all(&layout.work)
            .map_err(|e| self.io(&e, &layout.work))?;
        let path = layout.work.join("lock");
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| self.io(&e, &path))?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(TryLockError::WouldBlock) => Err(Error::AnotherOperation),
            Err(TryLockError::Error(e)) => Err(self.io(&e, &path)),
        }
    }

    /// Состояние аддона в игре.
    pub fn state(&self, game: &Path, addon: &AddonSpec) -> Result<AddonState, Error> {
        addon.validate()?;
        let addons = join_ci(game, self.client.addons);
        let Some(folder) = find_ci(&addons, &[&addon.folder]) else {
            return Ok(AddonState::Missing);
        };
        let Some(toc) = find_ci(&folder, &[&addon.toc]).and_then(|p| fs::read(p).ok()) else {
            return Ok(AddonState::Incomplete);
        };
        let toc = String::from_utf8_lossy(&toc);
        if archive::toc_files(&toc).any(|f| !find_ci(&folder, &f).is_some_and(|p| p.is_file())) {
            return Ok(AddonState::Incomplete);
        }
        Ok(AddonState::Installed {
            version: archive::toc_version(&toc),
        })
    }

    /// Ставит или восстанавливает аддон. `cancel` действует только до начала замены.
    pub fn install(&self, request: Request<'_>, cancel: &AtomicBool) -> Result<Installed, Error> {
        match self.install_once(request, cancel) {
            // Данные поменялись во время установки: перечитываем один раз.
            Err(Error::AddonModified { .. }) => self.install_once(request, cancel),
            result => result,
        }
    }

    fn install_once(&self, request: Request<'_>, cancel: &AtomicBool) -> Result<Installed, Error> {
        let spec = request.addon;
        spec.validate()?;
        let layout = self.layout(request.game)?;
        match probe(self.platform, self.client, &layout.root) {
            Probe::Game(_) => {}
            Probe::WrongVersion(found) => {
                return Err(Error::WrongVersion {
                    dir: layout.root,
                    found,
                });
            }
            Probe::NotGame => return Err(Error::NotGame { dir: layout.root }),
        }
        self.closed(&layout.root)?;
        let _lock = self.lock(&layout)?;
        self.recover_locked(&layout)?;
        let package = archive::read_package(
            request.archive,
            request.sha256,
            request.version,
            spec,
            self.client,
            &self.limits,
        )?;
        let target = layout.target(&spec.folder);
        layout.no_links(&target)?;
        layout.no_links(&layout.backups(&spec.folder))?;
        self.check_space(&layout, &package, spec)?;

        let mut journal = Journal {
            format: FORMAT,
            tx: new_id(),
            folder: spec.folder.clone(),
            phase: Phase::Staging,
            had_previous: false,
        };
        layout.no_links(&layout.staging(&journal.tx))?;
        let previous = fs::read(target.join(&spec.toc))
            .ok()
            .and_then(|t| archive::toc_version(&String::from_utf8_lossy(&t)));
        let staged = layout.staging(&journal.tx).join(&spec.folder);
        let prepared = self
            .write_journal(&layout, &journal)
            .and_then(|()| self.prepare(&layout, &package, spec, &staged, cancel))
            .and_then(|(carried, damaged)| {
                self.fs
                    .create_dir_all(&layout.addons)
                    .map_err(|e| self.io(&e, &layout.addons))?;
                journal.had_previous = target.exists();
                if journal.had_previous {
                    self.write_marker(&layout, &journal)?;
                }
                journal.phase = Phase::Swap;
                self.write_journal(&layout, &journal)?;
                // Игру могли открыть, пока распаковывали.
                self.closed(&layout.root)?;
                // И подменить папку ссылкой.
                layout.no_links(&target)?;
                layout.no_links(&staged)?;
                layout.no_links(&layout.backups(&spec.folder).join(&journal.tx))?;
                Ok((carried, damaged))
            });
        let (carried, damaged) = match prepared {
            Ok(done) => done,
            Err(e) => {
                self.abort(&layout, &mut journal);
                return Err(e);
            }
        };
        let backup = self.swap(&layout, &mut journal, &staged, &target, &carried)?;
        // Новая версия уже на месте: сбой уборки не делает установку неудачной.
        let damaged = self.keep_damaged(backup.as_deref(), damaged);
        self.finish(&layout, &journal);
        Ok(Installed {
            previous,
            backup,
            damaged,
        })
    }

    /// Кладёт непригодные файлы рядом с копией. Сама копия их тоже содержит,
    /// поэтому сбой записи здесь не теряет данные.
    fn keep_damaged(&self, backup: Option<&Path>, damaged: Damaged) -> Vec<PathBuf> {
        let Some((backup, copy)) = backup.and_then(|b| Some((b, b.parent()?))) else {
            return Vec::new();
        };
        damaged
            .into_iter()
            .map(|(path, data)| {
                let to = copy.join(format!("damaged-{}", path.replace('/', "-")));
                match self.fs.write_new(&to, &data) {
                    Ok(()) => to,
                    Err(_) => path.split('/').fold(backup.to_path_buf(), |p, s| p.join(s)),
                }
            })
            .collect()
    }

    /// Несколько аддонов по очереди: неудача одного не мешает остальным.
    pub fn install_all(
        &self,
        requests: &[Request<'_>],
        cancel: &AtomicBool,
    ) -> Vec<Result<Installed, Error>> {
        requests.iter().map(|r| self.install(*r, cancel)).collect()
    }

    fn check_space(
        &self,
        layout: &Layout,
        package: &Package,
        spec: &AddonSpec,
    ) -> Result<(), Error> {
        // Копия прежней версии — переименование и места не занимает.
        let preserved: u64 = spec.preserve.iter().map(|p| p.check.max_len()).sum();
        let need = package
            .size
            .saturating_add(preserved)
            .saturating_add(self.limits.reserve);
        // Если система не говорит, нехватка проявится ошибкой записи.
        match self.platform.free_space(&layout.work) {
            Ok(free) if free < need => Err(Error::NoSpace {
                path: layout.work.clone(),
                need: Some(need),
                free: Some(free),
            }),
            _ => Ok(()),
        }
    }

    /// Собирает новую версию в staging.
    fn prepare(
        &self,
        layout: &Layout,
        package: &Package,
        spec: &AddonSpec,
        staged: &Path,
        cancel: &AtomicBool,
    ) -> Result<(Carried, Damaged), Error> {
        let stop = || {
            if cancel.load(Ordering::Relaxed) {
                Err(Error::Cancelled)
            } else {
                Ok(())
            }
        };
        let dir = |path: &Path| self.fs.create_dir_all(path).map_err(|e| self.io(&e, path));
        let join = |parts: &[String]| parts.iter().fold(staged.to_path_buf(), |p, s| p.join(s));
        dir(staged)?;
        for parts in &package.dirs {
            dir(&join(parts))?;
        }
        for file in &package.files {
            stop()?;
            let path = join(&file.path);
            if let Some(parent) = path.parent() {
                dir(parent)?;
            }
            self.fs
                .write_new(&path, &file.data)
                .map_err(|e| self.io(&e, &path))?;
        }
        let carried = self.carry_over(layout, spec, staged)?;
        stop()?;
        Ok(carried)
    }

    /// Переносит сохраняемые файлы. Если их меняют на ходу, перечитывает ещё раз.
    fn carry_over(
        &self,
        layout: &Layout,
        spec: &AddonSpec,
        staged: &Path,
    ) -> Result<(Carried, Damaged), Error> {
        let target = layout.target(&spec.folder);
        let mut carried = Carried::new();
        let mut damaged = Damaged::new();
        for preserved in &spec.preserve {
            let parts: Vec<&str> = preserved.path.split('/').collect();
            let to = parts.iter().fold(staged.to_path_buf(), |p, s| p.join(s));
            let mut attempts = 2;
            let mut read = None;
            while let Some(from) = find_ci(&target, &parts) {
                let modified = || Error::AddonModified { path: from.clone() };
                for part in from.ancestors().take_while(|p| *p != layout.root) {
                    if fs::symlink_metadata(part).is_ok_and(|m| m.file_type().is_symlink()) {
                        return Err(Error::UnsafePath {
                            path: part.to_path_buf(),
                        });
                    }
                }
                let meta = fs::metadata(&from).map_err(|e| self.io(&e, &from))?;
                if !meta.is_file() || meta.len() > MAX_DAMAGED {
                    return Err(modified());
                }
                let old = fs::read(&from).map_err(|e| self.io(&e, &from))?;
                let Some(data) = preserved.check.accept(&old) else {
                    // Повреждённый файл не запрещает обновление: остаётся чистый из сборки.
                    damaged.push((preserved.path.clone(), old.clone()));
                    read = Some(old);
                    break;
                };
                if let Some(parent) = to.parent() {
                    self.fs
                        .create_dir_all(parent)
                        .map_err(|e| self.io(&e, parent))?;
                }
                if to.exists() {
                    self.fs.remove_file(&to).map_err(|e| self.io(&e, &to))?;
                }
                self.fs
                    .write_new(&to, &data)
                    .map_err(|e| self.io(&e, &to))?;
                if fs::read(&from).is_ok_and(|now| now == old) {
                    read = Some(old);
                    break;
                }
                attempts -= 1;
                if attempts == 0 {
                    return Err(modified());
                }
            }
            carried.push((preserved.path.clone(), read));
        }
        Ok((carried, damaged))
    }

    fn write_journal(&self, layout: &Layout, journal: &Journal) -> Result<(), Error> {
        let path = layout.journal();
        let data = serde_json::to_vec(journal).map_err(|_| Error::Recovery {
            journal: path.clone(),
        })?;
        self.fs
            .write_atomic(&path, &data)
            .map_err(|e| self.io(&e, &path))
    }

    fn write_marker(&self, layout: &Layout, journal: &Journal) -> Result<(), Error> {
        let dir = layout.backups(&journal.folder).join(&journal.tx);
        self.fs
            .create_dir_all(&dir)
            .map_err(|e| self.io(&e, &dir))?;
        let path = dir.join(MARKER);
        let marker = Marker {
            created_by: PROGRAM.into(),
            format: FORMAT,
            id: journal.tx.clone(),
            folder: journal.folder.clone(),
        };
        let data = serde_json::to_vec(&marker).map_err(|_| Error::BadSpec)?;
        self.fs
            .write_atomic(&path, &data)
            .map_err(|e| self.io(&e, &path))
    }

    /// Переименование с повторами; «нет прав» отличается от «занято».
    fn rename(&self, from: &Path, to: &Path) -> Result<(), Error> {
        let mut attempt = 1;
        loop {
            let Err(e) = self.fs.rename(from, to) else {
                return Ok(());
            };
            let class = classify(&e);
            if matches!(class, IoClass::Busy | IoClass::Denied) && attempt < self.retry.attempts {
                attempt += 1;
                std::thread::sleep(self.retry.delay);
                continue;
            }
            // Windows отвечает «отказано в доступе» и на открытый внутри папки файл.
            if class == IoClass::Denied && from.parent().is_some_and(writable) {
                return Err(Error::Busy {
                    path: from.to_path_buf(),
                });
            }
            return Err(self.io(&e, from));
        }
    }

    fn swap(
        &self,
        layout: &Layout,
        journal: &mut Journal,
        staged: &Path,
        target: &Path,
        carried: &Carried,
    ) -> Result<Option<PathBuf>, Error> {
        let backup = journal.had_previous.then(|| {
            layout
                .backups(&journal.folder)
                .join(&journal.tx)
                .join(&journal.folder)
        });
        if let Some(backup) = &backup
            && let Err(e) = self.rename(target, backup)
        {
            self.abort(layout, journal);
            return Err(e);
        }
        // Отодвинутую папку никто уже не меняет: сверяем, что перенесли последнее.
        let changed = backup.as_ref().and_then(|backup| {
            carried.iter().find(|(path, old)| {
                let parts: Vec<&str> = path.split('/').collect();
                find_ci(backup, &parts).and_then(|p| fs::read(p).ok()) != *old
            })
        });
        let aside = backup.as_deref().and_then(Path::parent);
        let placed = match changed {
            Some((path, _)) => Err(Error::AddonModified {
                path: target.join(path),
            }),
            None => self.place(staged, target, aside),
        };
        if let Err(e) = placed {
            if let Some(backup) = &backup
                && self.place(backup, target, aside).is_err()
            {
                return Err(Error::RollbackFailed {
                    backup: backup.clone(),
                    cause: Box::new(e),
                });
            }
            self.abort(layout, journal);
            return Err(e);
        }
        Ok(backup)
    }

    /// Ставит папку на место аддона. Пока прежняя отодвинута, работающий Voice может
    /// создать папку заново ради одного State.lua: такой обломок (без TOC)
    /// перекладывается к копии в `aside`, а не принимается за аддон.
    fn place(&self, from: &Path, target: &Path, aside: Option<&Path>) -> Result<(), Error> {
        let stray = || aside.filter(|_| target.is_dir() && !has_toc(target));
        for _ in 0..3 {
            if let Some(aside) = stray() {
                self.rename(target, &aside.join(format!("stray-{}", new_id())))?;
            }
            match self.rename(from, target) {
                // Папку создали между проверкой и переименованием.
                Err(_) if stray().is_some() => {}
                result => return result,
            }
        }
        self.rename(from, target)
    }

    /// Отказ от новой версии. Сначала это записывается: иначе после сбоя посреди
    /// удаления восстановление приняло бы остатки staging за готовую версию.
    /// Неудача здесь не страшна — доделает восстановление.
    fn abort(&self, layout: &Layout, journal: &mut Journal) {
        journal.phase = Phase::Abort;
        if self.write_journal(layout, journal).is_ok() {
            self.finish(layout, journal);
        }
    }

    /// Уборка после замены или отказа. Журнал удаляется последним.
    fn finish(&self, layout: &Layout, journal: &Journal) {
        let backup = layout.backups(&journal.folder).join(&journal.tx);
        self.drop_empty_copy(&backup);
        if self.fs.remove_tree(&layout.staging(&journal.tx)).is_ok() {
            let _ = self.fs.remove_file(&layout.journal());
        }
        self.prune(layout, &journal.folder, &journal.tx);
    }

    /// Папка копии, где нет ничего, кроме пометки, — от несостоявшейся замены.
    fn drop_empty_copy(&self, dir: &Path) {
        let marker = dir.join(MARKER);
        let own = [temp_of(&marker), marker];
        let only_marker = fs::read_dir(dir)
            .and_then(|entries| entries.collect::<io::Result<Vec<_>>>())
            .is_ok_and(|entries| entries.iter().all(|e| own.contains(&e.path())));
        if only_marker {
            for path in own.iter().filter(|p| p.exists()) {
                let _ = self.fs.remove_file(path);
            }
            // Непустую папку система не удалит.
            let _ = self.fs.remove_dir(dir);
        }
    }

    /// Оставляет последние копии. Удаляет только помеченные этой программой.
    /// Копия `current` остаётся всегда: часы могли перевести назад.
    fn prune(&self, layout: &Layout, folder: &str, current: &str) {
        let dir = layout.backups(folder);
        if layout.no_links(&dir).is_err() {
            return;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            return;
        };
        let mut ours: Vec<(String, PathBuf)> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let marker = e.path().join(MARKER);
                if !fs::symlink_metadata(&marker).is_ok_and(|m| m.is_file()) {
                    return None;
                }
                let marker: Marker = serde_json::from_slice(&fs::read(marker).ok()?).ok()?;
                (marker.created_by == PROGRAM && marker.id == name && marker.folder == folder)
                    .then(|| (name, e.path()))
            })
            .collect();
        ours.sort_by(|a, b| (b.0 == current, &b.0).cmp(&(a.0 == current, &a.0)));
        for (_, path) in ours.into_iter().skip(KEEP_BACKUPS) {
            // Пометка удаляется последней, чтобы недоудалённую копию опознать снова.
            let _ = self
                .fs
                .remove_tree(&path.join(folder))
                .and_then(|()| self.fs.remove_tree(&path));
        }
    }

    /// Без журнала staging — остатки прерванной уборки. Но если журнал был повреждён
    /// посреди замены, прежняя версия лежит в копии с тем же ID: сначала вернуть её.
    fn sweep(&self, layout: &Layout) -> Result<Recovered, Error> {
        let dir = layout.work.join("staging");
        layout.no_links(&dir)?;
        let mut result = Recovered::Nothing;
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let Ok(tx) = entry.file_name().into_string() else {
                continue;
            };
            let real = entry.file_type().is_ok_and(|t| t.is_dir());
            let staged = real.then(|| fs::read_dir(entry.path()).ok()).flatten();
            for folder in staged.into_iter().flatten().flatten() {
                let Ok(folder) = folder.file_name().into_string() else {
                    continue;
                };
                let copy = layout.backups(&folder).join(&tx);
                let backup = copy.join(&folder);
                let target = layout.target(&folder);
                if !backup.is_dir() || has_toc(&target) {
                    continue;
                }
                layout.no_links(&backup)?;
                layout.no_links(&target)?;
                self.closed(&layout.root)?;
                self.place(&backup, &target, Some(&copy))?;
                self.drop_empty_copy(&copy);
                result = Recovered::RolledBack { folder };
            }
            let _ = self.fs.remove_tree(&entry.path());
        }
        Ok(result)
    }

    /// Откладывает журнал в сторону, ничего не удаляя: ошибка сообщается один раз.
    fn set_aside(&self, layout: &Layout) -> Error {
        let journal = layout.journal();
        let aside = layout.work.join(format!("journal.bad-{}", new_id()));
        match self.fs.rename(&journal, &aside) {
            Ok(()) => Error::Recovery { journal: aside },
            Err(e) => self.io(&e, &journal),
        }
    }

    /// Вызывать при запуске программы для каждой известной игры.
    pub fn recover(&self, game: &Path) -> Result<Recovered, Error> {
        let layout = self.layout(game)?;
        if !layout.work.is_dir() {
            return Ok(Recovered::Nothing);
        }
        let _lock = self.lock(&layout)?;
        self.recover_locked(&layout)
    }

    fn recover_locked(&self, layout: &Layout) -> Result<Recovered, Error> {
        let path = layout.journal();
        let temp = temp_of(&path);
        if temp.exists() {
            let _ = self.fs.remove_file(&temp);
        }
        let data = match fs::read(&path) {
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return self.sweep(layout);
            }
            Err(e) => return Err(self.io(&e, &path)),
        };
        let journal = serde_json::from_slice::<Journal>(&data).ok().filter(|j| {
            j.format == FORMAT
                && archive::safe_component(&j.tx)
                && archive::safe_component(&j.folder)
        });
        let Some(mut journal) = journal else {
            return Err(self.set_aside(layout));
        };
        let folder = journal.folder.clone();
        let staged = layout.staging(&journal.tx).join(&folder);
        let backup = layout.backups(&folder).join(&journal.tx).join(&folder);
        let target = layout.target(&folder);
        layout.no_links(&staged)?;
        layout.no_links(&backup)?;
        layout.no_links(&target)?;

        let aside = backup.parent();
        // Прежняя версия в копии, а на месте аддона папка без TOC: это не аддон.
        let in_place = target.exists() && (!backup.exists() || has_toc(&target));
        let result = match journal.phase {
            Phase::Staging | Phase::Abort => {
                self.abort(layout, &mut journal);
                return Ok(Recovered::Discarded { folder });
            }
            Phase::Swap => match (in_place, staged.exists(), backup.exists()) {
                // Замена не выполнена (или прежнюю уже вернули): аддон на месте.
                (true, true, _) => {
                    self.abort(layout, &mut journal);
                    return Ok(Recovered::Discarded { folder });
                }
                (true, _, _) => Recovered::Completed { folder },
                (false, true, had_backup) => {
                    self.closed(&layout.root)?;
                    self.fs
                        .create_dir_all(&layout.addons)
                        .map_err(|e| self.io(&e, &layout.addons))?;
                    match self.place(&staged, &target, aside) {
                        Ok(()) => Recovered::Completed { folder },
                        Err(e) if had_backup => {
                            self.place(&backup, &target, aside).map_err(|_| {
                                Error::RollbackFailed {
                                    backup: backup.clone(),
                                    cause: Box::new(e),
                                }
                            })?;
                            self.abort(layout, &mut journal);
                            return Ok(Recovered::RolledBack { folder });
                        }
                        Err(e) => return Err(e),
                    }
                }
                (false, false, true) => {
                    self.closed(&layout.root)?;
                    self.place(&backup, &target, aside)?;
                    Recovered::RolledBack { folder }
                }
                (false, false, false) if journal.had_previous => {
                    // Восстанавливать нечего; журнал не должен мешать новой установке.
                    return Err(self.set_aside(layout));
                }
                (false, false, false) => {
                    self.abort(layout, &mut journal);
                    return Ok(Recovered::Discarded { folder });
                }
            },
        };
        self.finish(layout, &journal);
        Ok(result)
    }
}

/// Возрастающий ID: по нему же копии упорядочены по времени.
fn new_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!(
        "{:020}-{:010}-{:06}",
        time.as_micros(),
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Можно ли создавать файлы в папке.
pub(crate) fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".kikita-probe-{}", new_id()));
    let created = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .is_ok();
    if created {
        // Пустой файл, только что созданный нами.
        let _ = fs::remove_file(&probe);
    }
    created
}
