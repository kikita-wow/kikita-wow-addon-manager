//! Удаление: всех наших следов или одного продукта.
//!
//! Сначала [`plan`] составляет точный список путей (только чтение), затем
//! [`Uninstaller::run`] удаляет ровно его. Что считать своим, сообщают данные
//! ([`Request`]): по маске имени ничего не выбирается. Ссылки и junction не
//! проходятся и не удаляются. Всё идемпотентно: после обрыва новый план
//! содержит только оставшееся.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, TryLockError};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Deserialize;

use crate::archive::{safe_component, toc_dependencies};
use crate::client::Client;
use crate::detect::{find_ci, join_ci};
use crate::fsops::FsOps;
use crate::install::Retry;
use crate::platform::{self, IoClass, Platform, classify};
use crate::running::run_state;

const WORK: &str = ".kikita";
const OLD_BACKUPS: &str = ".KikitaBackups";
const OLD_STAGE: &str = ".kikita-stage-";

/* ---------- Что своё ---------- */

/// Продукт каталога.
#[derive(Clone, Debug, Default)]
pub struct Product {
    pub id: String,
    /// Папка аддона и её прежние имена.
    pub folders: Vec<String>,
    /// ID продуктов, без которых этот не работает в полную силу.
    pub needs: Vec<String>,
    /// Общая часть: сама по себе не нужна, уходит вместе с последним зависимым.
    pub library: bool,
}

/// Какие из продуктов лежат в игре (хотя бы одна папка).
pub fn installed<'a>(game: &Path, client: &Client, products: &'a [Product]) -> Vec<&'a str> {
    let addons = join_ci(game, client.addons);
    products
        .iter()
        .filter(|p| p.folders.iter().any(|f| find_ci(&addons, &[f]).is_some()))
        .map(|p| p.id.as_str())
        .collect()
}

/// Что удалить вместе с `target`: он сам и общие части, больше никому не нужные.
/// `Err` — `target` ещё нужен перечисленным установленным продуктам.
pub fn removal_set<'a>(
    products: &'a [Product],
    installed: &[&str],
    target: &str,
) -> Result<Vec<&'a Product>, Vec<&'a str>> {
    let needing = |id: &str, gone: &[&Product]| -> Vec<&'a str> {
        products
            .iter()
            .filter(|p| installed.contains(&p.id.as_str()))
            .filter(|p| p.needs.iter().any(|n| n == id))
            .filter(|p| !gone.iter().any(|g| g.id == p.id))
            .map(|p| p.id.as_str())
            .collect()
    };
    let Some(first) = products.iter().find(|p| p.id == target) else {
        return Ok(Vec::new());
    };
    let users = needing(target, &[first]);
    if !users.is_empty() {
        return Err(users);
    }
    let mut set = vec![first];
    let mut next = 0;
    while next < set.len() {
        for id in &set[next].needs {
            let Some(dep) = products.iter().find(|p| p.id == *id) else {
                continue;
            };
            if dep.library
                && installed.contains(&id.as_str())
                && !set.iter().any(|p| p.id == dep.id)
                && needing(id, &set).is_empty()
            {
                set.push(dep);
            }
        }
        next += 1;
    }
    Ok(set)
}

/// Папка, без которой не загрузится остающийся аддон.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Needed {
    pub folder: String,
    /// Папки аддонов, которым она нужна.
    pub by: Vec<String>,
}

/// Больше этого TOC не читается.
const MAX_TOC: u64 = 1024 * 1024;

/// Какие из `folders` обязательны (`Dependencies`, `RequiredDeps`) для аддонов,
/// которых в `folders` нет. Необязательные зависимости не считаются.
pub fn needed_by(game: &Path, client: &Client, folders: &[String]) -> Vec<Needed> {
    let addons = join_ci(game, client.addons);
    let mut needs: Vec<(String, Vec<String>)> = Vec::new();
    for entry in fs::read_dir(&addons).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        /* чужой аддон может лежать и по ссылке: здесь его только читают */
        let Some(toc) = find_ci(&entry.path(), &[&format!("{name}.toc")]) else {
            continue;
        };
        let mut text = Vec::new();
        if fs::File::open(toc)
            .and_then(|f| f.take(MAX_TOC).read_to_end(&mut text))
            .is_ok()
        {
            needs.push((name, toc_dependencies(&String::from_utf8_lossy(&text))));
        }
    }
    needs.sort();
    let mut kept: Vec<Needed> = Vec::new();
    loop {
        /* оставленная папка и сама может требовать другую */
        let leaves = |name: &str, kept: &[Needed]| {
            folders.iter().any(|f| same(f, name)) && !kept.iter().any(|k| same(&k.folder, name))
        };
        let next = folders.iter().find_map(|folder| {
            if !leaves(folder, &kept) || find_ci(&addons, &[folder]).is_none() {
                return None;
            }
            let by: Vec<String> = needs
                .iter()
                .filter(|(name, deps)| !leaves(name, &kept) && deps.iter().any(|d| same(d, folder)))
                .map(|(name, _)| name.clone())
                .collect();
            (!by.is_empty()).then(|| Needed {
                folder: folder.clone(),
                by,
            })
        });
        match next {
            Some(next) => kept.push(next),
            None => return kept,
        }
    }
}

/* ---------- Что удалять ---------- */

/// Этапы в порядке выполнения.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    /// Остановка Voice.
    Voice,
    /// Старые копии аддонов и журнал замен.
    Copies,
    Addons,
    /// SavedVariables наших аддонов.
    Settings,
    /// Модели речи.
    Models,
    Passwords,
    Shortcuts,
    Autostart,
    /// Настройки и кэш программы.
    Data,
    /// Сам файл программы.
    Program,
}

/// Папка с данными вне игры. Удаляется только перечисленное в ней.
#[derive(Clone, Debug)]
pub struct DataRoot {
    pub step: Step,
    pub dir: PathBuf,
    /// Имена файлов; `*` в конце — начало имени.
    pub files: Vec<String>,
    /// Подпапка и начала имён своих файлов в ней (пустое начало — любые файлы).
    pub dirs: Vec<(String, Vec<String>)>,
    /// Файлы, нужные для повтора: удаляются, только когда всё остальное удалено.
    pub last: Vec<String>,
    /// Убрать саму папку, если она опустела.
    pub remove_dir: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Request {
    pub games: Vec<(PathBuf, Client)>,
    /// Папки наших аддонов, включая прежние имена.
    pub folders: Vec<String>,
    /// Удалить и их SavedVariables.
    pub settings: bool,
    /// Удаляется всё: вместе с журналом и служебными папками.
    pub whole: bool,
    pub data: Vec<DataRoot>,
}

/* ---------- План ---------- */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Busy,
    Denied,
    /// Ссылка или junction: не трогаем.
    Link,
    /// Появилось то, чего не было в плане.
    NotEmpty,
    OutsideRoot,
    /// Диск с игрой отключён.
    Unavailable,
    /// С этой игрой сейчас работает другая операция.
    AnotherOperation,
    /// Оставлено: нужно для повтора или чужому аддону ([`needed_by`]).
    Kept,
    /// Удаление отменено.
    Cancelled,
    Io,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Left {
    pub step: Step,
    pub path: PathBuf,
    pub reason: Reason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    /// Наша папка: неожиданный остаток в ней — ошибка.
    Dir,
    /// Общая папка-контейнер: убирается, только если пуста.
    Container,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub step: Step,
    pub path: PathBuf,
    pub size: u64,
    pub kind: Kind,
    root: usize,
    /// Элементы одной группы удаляются без повторной проверки игры.
    unit: usize,
    last: bool,
}

#[derive(Clone, Debug)]
struct Root {
    dir: PathBuf,
    client: Option<Client>,
    remove_self: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Plan {
    /// Ровно то, что будет удалено, в порядке удаления.
    pub items: Vec<Item>,
    /// Замеченное ещё при составлении плана, что удалено не будет.
    pub left: Vec<Left>,
    roots: Vec<Root>,
    /// По нему после удаления проверяется, не появилось ли новое.
    request: Request,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.left.is_empty()
    }

    pub fn size(&self, step: Step) -> u64 {
        self.items
            .iter()
            .filter(|i| i.step == step)
            .map(|i| i.size)
            .sum()
    }

    pub fn has(&self, step: Step) -> bool {
        /* пустые контейнеры сами по себе не повод сообщать об этапе */
        self.items
            .iter()
            .any(|i| i.step == step && i.kind != Kind::Container)
    }
}

struct Planner {
    plan: Plan,
    /// Папки игр: целиком не удаляются, где бы ни лежали.
    games: Vec<PathBuf>,
    units: usize,
}

fn is_link(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

fn starts(name: &str, prefix: &str) -> bool {
    name.get(..prefix.len())
        .is_some_and(|start| same(start, prefix))
}

/// Номер, который программа 0.4.2 дописывала к именам: `<pid>-<время>`.
fn stamp(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_digit())
        && text.chars().all(|c| c.is_ascii_digit() || c == '-')
}

impl Planner {
    fn leave(&mut self, step: Step, path: &Path, reason: Reason) {
        let left = Left {
            step,
            path: path.to_path_buf(),
            reason,
        };
        if !self.plan.left.contains(&left) {
            self.plan.left.push(left);
        }
    }

    fn leave_io(&mut self, step: Step, path: &Path, e: &io::Error) {
        if e.kind() != io::ErrorKind::NotFound {
            self.leave(step, path, reason(e));
        }
    }

    fn unit(&mut self) -> usize {
        self.units += 1;
        self.units
    }

    fn push(&mut self, step: Step, root: usize, path: PathBuf, size: u64, kind: Kind) {
        let unit = self.units;
        self.plan.items.push(Item {
            step,
            path,
            size,
            kind,
            root,
            unit,
            last: false,
        });
    }

    /// Записи папки без ссылок; ссылки на пути к ней и в ней самой не проходятся.
    fn list(&mut self, step: Step, dir: &Path) -> Vec<(String, PathBuf, fs::Metadata)> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) => {
                self.leave_io(step, dir, &e);
                return Vec::new();
            }
        };
        let mut list = Vec::new();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    self.leave_io(step, dir, &e);
                    continue;
                }
            };
            let path = entry.path();
            match fs::symlink_metadata(&path) {
                Ok(meta) => {
                    list.push((entry.file_name().to_string_lossy().into_owned(), path, meta))
                }
                Err(e) => self.leave_io(step, &path, &e),
            }
        }
        list.sort_by(|a, b| a.0.cmp(&b.0));
        list
    }

    /// Запись папки без учёта регистра; ошибка чтения — в остаток, а не «её нет».
    fn child(&mut self, step: Step, dir: &Path, name: &str) -> Option<PathBuf> {
        let direct = dir.join(name);
        match fs::symlink_metadata(&direct) {
            Ok(_) => Some(direct),
            Err(e) if e.kind() == io::ErrorKind::NotFound => self
                .list(step, dir)
                .into_iter()
                .find(|(n, ..)| same(n, name))
                .map(|(_, path, _)| path),
            Err(e) => {
                self.leave_io(step, &direct, &e);
                None
            }
        }
    }

    /// Папка по частям от `base`; ссылка на пути попадает в остаток.
    fn open(&mut self, step: Step, base: &Path, parts: &[&str]) -> Option<PathBuf> {
        let mut dir = base.to_path_buf();
        for part in parts {
            dir = self.child(step, &dir, part)?;
            match fs::symlink_metadata(&dir) {
                Ok(meta) if is_link(&meta) => {
                    self.leave(step, &dir, Reason::Link);
                    return None;
                }
                Ok(meta) if meta.is_dir() => {}
                Ok(_) => return None,
                Err(e) => {
                    self.leave_io(step, &dir, &e);
                    return None;
                }
            }
        }
        Some(dir)
    }

    /// Всё дерево: сначала содержимое, потом сама папка. Файл из `first` (TOC) —
    /// раньше остальных, из `last` (пометка копии) — позже.
    fn tree(&mut self, step: Step, root: usize, path: &Path, first: Option<&str>, last: &str) {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(e) => return self.leave_io(step, path, &e),
        };
        if is_link(&meta) {
            return self.leave(step, path, Reason::Link);
        }
        if !meta.is_dir() {
            return self.push(step, root, path.to_path_buf(), meta.len(), Kind::File);
        }
        let key = PathBuf::from(platform::path_key(path));
        if self.games.iter().any(|g| g.starts_with(&key)) {
            return self.leave(step, path, Reason::OutsideRoot);
        }
        let mut entries = self.list(step, path);
        entries.sort_by_key(|(name, ..)| {
            let toc = first.is_some_and(|ext| {
                Path::new(name)
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case(ext))
            });
            (if toc { 0 } else { 1 }) + if same(name, last) { 2 } else { 0 }
        });
        for (_, child, _) in entries {
            self.tree(step, root, &child, first, "");
        }
        self.push(step, root, path.to_path_buf(), 0, Kind::Dir);
    }

    /// Копии программы и журнал в одной игре.
    fn copies(&mut self, root: usize, interface: &Path, request: &Request) {
        let step = Step::Copies;
        let ours = |name: &str| request.folders.iter().any(|f| same(f, name));
        if let Some(work) = self.open(step, interface, &[WORK]) {
            /* сначала журнал и staging: иначе после обрыва восстановление вернуло бы аддон */
            let journal = fs::read(work.join("journal.json"))
                .ok()
                .and_then(|d| serde_json::from_slice::<Journal>(&d).ok());
            let concerned = journal.is_some_and(|j| ours(&j.folder));
            self.unit();
            for (name, path, meta) in self.list(step, &work) {
                let journal = same(&name, "journal.json") || same(&name, "journal.json.tmp");
                let bad = request.whole && starts(&name, "journal.bad-");
                if meta.is_file() && ((journal && (request.whole || concerned)) || bad) {
                    self.push(step, root, path, meta.len(), Kind::File);
                }
            }
            if let Some(staging) = self.open(step, &work, &["staging"]) {
                for (_, tx, meta) in self.list(step, &staging) {
                    if is_link(&meta) || !meta.is_dir() {
                        continue;
                    }
                    let mut found = false;
                    for (name, path, _) in self.list(step, &tx) {
                        if ours(&name) {
                            found = true;
                            self.unit();
                            self.tree(step, root, &path, Some("toc"), "");
                        }
                    }
                    if found || (request.whole && empty(&tx)) {
                        self.push(step, root, tx, 0, Kind::Container);
                    }
                }
                self.push(step, root, staging, 0, Kind::Container);
            }
            if let Some(backups) = self.open(step, &work, &["backups"]) {
                for folder in &request.folders {
                    let Some(dir) = self.open(step, &backups, &[folder]) else {
                        continue;
                    };
                    for (id, copy, meta) in self.list(step, &dir) {
                        /* только копии с пометкой этой программы */
                        if !is_link(&meta) && meta.is_dir() && marked(&copy, &id, folder) {
                            self.unit();
                            self.tree(step, root, &copy, None, "backup.json");
                        }
                    }
                    self.push(step, root, dir, 0, Kind::Container);
                }
                self.push(step, root, backups, 0, Kind::Container);
            }
        }
        /* копии и временные папки программы 0.4.2 */
        if let Some(old) = self.open(step, interface, &[OLD_BACKUPS]) {
            for (name, path, _) in self.list(step, &old) {
                let copy = request.folders.iter().any(|f| {
                    let prefix = format!("{f}-");
                    starts(&name, &prefix) && {
                        let rest = &name[prefix.len()..];
                        stamp(rest) || rest.strip_prefix("removed-").is_some_and(stamp)
                    }
                });
                if copy {
                    self.unit();
                    self.tree(step, root, &path, None, "");
                }
            }
            self.push(step, root, old, 0, Kind::Container);
        }
        if request.whole {
            for (name, path, _) in self.list(step, interface) {
                if starts(&name, OLD_STAGE) && stamp(&name[OLD_STAGE.len()..]) {
                    self.unit();
                    self.tree(step, root, &path, None, "");
                }
            }
        }
    }

    fn addons(&mut self, root: usize, game: &Path, client: &Client, request: &Request) {
        let Some(addons) = self.open(Step::Addons, game, client.addons) else {
            return;
        };
        for folder in &request.folders {
            if let Some(path) = self.child(Step::Addons, &addons, folder) {
                self.unit();
                self.tree(Step::Addons, root, &path, Some("toc"), "");
            }
        }
    }

    /// `WTF/Account/<аккаунт>[/<мир>/<персонаж>]/SavedVariables/<аддон>.lua[.bak]`.
    fn settings(&mut self, root: usize, game: &Path, client: &Client, request: &Request) {
        let step = Step::Settings;
        let parts: Vec<&str> = client.settings.iter().copied().chain(["Account"]).collect();
        let Some(accounts) = self.open(step, game, &parts) else {
            return;
        };
        let names: Vec<String> = request
            .folders
            .iter()
            .flat_map(|f| [format!("{f}.lua"), format!("{f}.lua.bak")])
            .collect();
        self.unit();
        for account in self.folders(step, &accounts) {
            self.saved(root, &account, &names);
            for realm in self.folders(step, &account) {
                if realm
                    .file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("SavedVariables"))
                {
                    continue;
                }
                for character in self.folders(step, &realm) {
                    self.saved(root, &character, &names);
                }
            }
        }
    }

    fn folders(&mut self, step: Step, dir: &Path) -> Vec<PathBuf> {
        let mut list = Vec::new();
        for (_, path, meta) in self.list(step, dir) {
            if is_link(&meta) {
                /* что внутри, не узнать, не пройдя по ссылке */
                self.leave(step, &path, Reason::Link);
            } else if meta.is_dir() {
                list.push(path);
            }
        }
        list
    }

    fn saved(&mut self, root: usize, owner: &Path, names: &[String]) {
        let Some(dir) = self.open(Step::Settings, owner, &["SavedVariables"]) else {
            return;
        };
        for (name, path, meta) in self.list(Step::Settings, &dir) {
            if !names.iter().any(|n| same(n, &name)) {
                continue;
            }
            if is_link(&meta) {
                self.leave(Step::Settings, &path, Reason::Link);
            } else if meta.is_file() {
                self.push(Step::Settings, root, path, meta.len(), Kind::File);
            }
        }
    }

    /// Служебные файлы игры, которые уходят после всего остального в ней.
    fn tail(&mut self, root: usize, interface: &Path) {
        let Some(work) = self.open(Step::Copies, interface, &[WORK]) else {
            return;
        };
        self.unit();
        let lock = work.join("lock");
        if fs::symlink_metadata(&lock).is_ok_and(|m| m.is_file()) {
            self.push(Step::Copies, root, lock, 0, Kind::File);
        }
        self.push(Step::Copies, root, work, 0, Kind::Container);
    }

    /// Настоящий путь корня. Не проверить — в остаток; папки нет — нечего и удалять.
    fn root(&mut self, platform: &dyn Platform, step: Step, dir: &Path) -> Option<PathBuf> {
        if dir.as_os_str().is_empty() {
            return None;
        }
        if !dir.is_absolute() {
            self.leave(step, dir, Reason::OutsideRoot);
            return None;
        }
        if !platform.volume_present(dir) {
            self.leave(step, dir, Reason::Unavailable);
            return None;
        }
        match platform::canonical(dir) {
            Ok(dir) => Some(dir),
            Err(e) => {
                self.leave_io(step, dir, &e);
                None
            }
        }
    }

    fn data(&mut self, platform: &dyn Platform, data: &DataRoot) {
        let step = data.step;
        let Some(dir) = self.root(platform, step, &data.dir) else {
            return;
        };
        let root = self.plan.roots.len();
        self.plan.roots.push(Root {
            dir: dir.clone(),
            client: None,
            remove_self: data.remove_dir,
        });
        self.unit();
        let file = |name: &str| {
            data.files.iter().any(|f| match f.strip_suffix('*') {
                Some(prefix) => starts(name, prefix),
                None => same(name, f),
            })
        };
        let mut last = Vec::new();
        for (name, path, meta) in self.list(step, &dir) {
            let wanted_last = data.last.iter().any(|f| same(f, &name));
            if !wanted_last && !file(&name) {
                continue;
            }
            if is_link(&meta) {
                self.leave(step, &path, Reason::Link);
            } else if meta.is_file() {
                if wanted_last {
                    last.push((path, meta.len()));
                } else {
                    self.push(step, root, path, meta.len(), Kind::File);
                }
            }
        }
        for (sub, prefixes) in &data.dirs {
            if !safe_component(sub) {
                continue;
            }
            let Some(sub) = self.open(step, &dir, &[sub]) else {
                continue;
            };
            let all = prefixes.iter().any(String::is_empty);
            if all && dir.parent().is_none() {
                /* `models` в корне диска — не наша папка */
                self.leave(step, &sub, Reason::OutsideRoot);
                continue;
            }
            for (name, path, _) in self.list(step, &sub) {
                if all || prefixes.iter().any(|p| starts(&name, p)) {
                    self.tree(step, root, &path, None, "");
                }
            }
            self.push(step, root, sub, 0, Kind::Container);
        }
        for (path, size) in last {
            self.push(step, root, path, size, Kind::File);
            if let Some(item) = self.plan.items.last_mut() {
                item.last = true;
            }
        }
        if data.remove_dir {
            self.push(step, root, dir, 0, Kind::Container);
        }
    }
}

#[derive(Deserialize)]
struct Journal {
    folder: String,
}

#[derive(Deserialize)]
struct Marker {
    created_by: String,
    id: String,
    folder: String,
}

fn marked(copy: &Path, id: &str, folder: &str) -> bool {
    let path = copy.join("backup.json");
    fs::symlink_metadata(&path).is_ok_and(|m| m.is_file())
        && fs::read(path)
            .ok()
            .and_then(|d| serde_json::from_slice::<Marker>(&d).ok())
            .is_some_and(|m| m.created_by == "kikita-game" && m.id == id && same(&m.folder, folder))
        || empty(copy)
}

fn empty(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|mut e| e.next().is_none())
}

fn reason(e: &io::Error) -> Reason {
    match classify(e) {
        IoClass::Busy => Reason::Busy,
        IoClass::Denied => Reason::Denied,
        IoClass::NoSpace | IoClass::Other => Reason::Io,
    }
}

/// Только чтение диска.
pub fn plan(platform: &dyn Platform, request: &Request) -> Plan {
    let mut planner = Planner {
        plan: Plan::default(),
        games: Vec::new(),
        units: 0,
    };
    let folders: Vec<String> = request
        .folders
        .iter()
        .filter(|f| safe_component(f))
        .cloned()
        .collect();
    let request = &Request {
        folders,
        ..request.clone()
    };
    planner.plan.request = request.clone();
    let mut games = Vec::new();
    let mut seen = HashSet::new();
    for (dir, client) in &request.games {
        let Some(dir) = planner.root(platform, Step::Addons, dir) else {
            continue;
        };
        if !seen.insert((platform::path_key(&dir), client.id)) {
            continue;
        }
        let root = planner.plan.roots.len();
        planner.plan.roots.push(Root {
            dir: dir.clone(),
            client: Some(*client),
            remove_self: false,
        });
        let addons = join_ci(&dir, client.addons);
        let interface = addons.parent().unwrap_or(&dir).to_path_buf();
        planner.games.push(platform::path_key(&dir).into());
        /* без общей папки чужой аддон не загрузится: она остаётся со всем своим */
        let needed = needed_by(&dir, client, &request.folders);
        for n in &needed {
            planner.leave(Step::Addons, &addons.join(&n.folder), Reason::Kept);
        }
        let mut request = request.clone();
        request
            .folders
            .retain(|f| !needed.iter().any(|n| same(&n.folder, f)));
        games.push((root, dir, *client, interface, request));
    }
    /* ссылка вместо Interface не проходится и здесь */
    let mut reachable = Vec::new();
    for (root, dir, client, interface, request) in &games {
        let parts: Vec<&str> = client.addons[..client.addons.len().saturating_sub(1)].to_vec();
        if planner.open(Step::Addons, dir, &parts).is_some() {
            planner.copies(*root, interface, request);
            reachable.push((*root, interface.clone()));
        }
    }
    for (root, dir, client, _, request) in &games {
        planner.addons(*root, dir, client, request);
    }
    if request.settings {
        for (root, dir, client, _, request) in &games {
            planner.settings(*root, dir, client, request);
        }
    }
    if request.whole {
        for (root, interface) in &reachable {
            planner.tail(*root, interface);
        }
    }
    let mut data: Vec<&DataRoot> = request.data.iter().collect();
    data.sort_by_key(|d| d.step);
    for root in data {
        planner.data(platform, root);
    }
    planner.plan
}

/* ---------- Вне файлов: границы ---------- */

/// То, что удаляется не как файл: остановка Voice, пароли, ярлыки, автозапуск,
/// сам EXE. Пока не подключено, реализации нет, и об этом ничего не сообщается.
pub trait Outside: Send + Sync {
    fn step(&self) -> Step;
    /// Что есть сейчас; пусто — удалять нечего.
    fn found(&self) -> Vec<String>;
    fn remove(&self) -> Result<(), Reason>;
}

/* ---------- Исполнение ---------- */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// Открыта игра: ждём закрытия.
    Waiting,
    Step(Step),
}

#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub left: Vec<Left>,
    /// Сколько файлов и папок удалено.
    pub removed: usize,
    /// Отменено до первого удаления.
    pub untouched: bool,
}

pub struct Uninstaller<'a> {
    pub platform: &'a dyn Platform,
    pub fs: FsOps,
    pub retry: Retry,
    pub poll: Duration,
}

impl<'a> Uninstaller<'a> {
    pub fn new(platform: &'a dyn Platform) -> Self {
        Self {
            platform,
            fs: FsOps::default(),
            retry: Retry::default(),
            poll: Duration::from_millis(500),
        }
    }

    /// Корень — та же папка, что в плане. `Ok(false)` — папки данных уже нет.
    fn root_state(&self, root: &Root) -> Result<bool, Reason> {
        if !self.platform.volume_present(&root.dir) {
            return Err(Reason::Unavailable);
        }
        match platform::canonical(&root.dir) {
            Ok(now) if platform::path_key(&now) == platform::path_key(&root.dir) => Ok(true),
            Ok(_) => Err(Reason::Link),
            /* пропавшая игра — не удалённая: её могли перенести или отключить */
            Err(e) if e.kind() == io::ErrorKind::NotFound => match root.client {
                Some(_) => Err(Reason::Unavailable),
                None => Ok(false),
            },
            Err(e) => Err(reason(&e)),
        }
    }

    /// Недоступную игру не ждём: её файлы останутся в остатке.
    fn open_game(&self, root: &Root) -> bool {
        root.client.is_some_and(|c| {
            !matches!(
                self.root_state(root),
                Err(Reason::Unavailable | Reason::Link)
            ) && run_state(self.platform, &c, &root.dir).blocks()
        })
    }

    /// `false` — ожидание отменено.
    fn wait<'r>(
        &self,
        roots: impl Iterator<Item = &'r Root> + Clone,
        stop: &AtomicBool,
        report: &mut dyn FnMut(Progress),
    ) -> bool {
        let mut told = false;
        loop {
            if stop.load(Ordering::SeqCst) {
                return false;
            }
            if !roots.clone().any(|r| self.open_game(r)) {
                return true;
            }
            if !told {
                report(Progress::Waiting);
                told = true;
            }
            std::thread::sleep(self.poll);
        }
    }

    /// Замок установщика: не удалять, пока идёт замена.
    fn lock(
        root: &Root,
        held: &BTreeMap<PathBuf, fs::File>,
    ) -> Result<Option<(PathBuf, fs::File)>, Reason> {
        let Some(client) = root.client else {
            return Ok(None);
        };
        let addons = join_ci(&root.dir, client.addons);
        let path = addons.parent().unwrap_or(&root.dir).join(WORK).join("lock");
        /* одна папка может быть записана под двумя клиентами */
        if held.contains_key(&path) || !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
            return Ok(None);
        }
        let file = fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .map_err(|e| reason(&e))?;
        match file.try_lock() {
            Ok(()) => Ok(Some((path, file))),
            Err(TryLockError::WouldBlock) => Err(Reason::AnotherOperation),
            Err(TryLockError::Error(e)) => Err(reason(&e)),
        }
    }

    /// Путь всё ещё внутри своего корня и без ссылок. `Ok(false)` — уже удалён.
    fn check(&self, root: &Root, item: &Item) -> Result<bool, Reason> {
        match item.path.strip_prefix(&root.dir) {
            Ok(rest) if rest.as_os_str().is_empty() => {
                if !(root.remove_self && item.kind == Kind::Container) {
                    return Err(Reason::OutsideRoot);
                }
            }
            Ok(rest) if rest.components().all(|c| matches!(c, Component::Normal(_))) => {}
            _ => return Err(Reason::OutsideRoot),
        }
        if !self.root_state(root)? {
            return Ok(false);
        }
        for part in item.path.ancestors().take_while(|p| *p != root.dir) {
            match fs::symlink_metadata(part) {
                Ok(meta) if is_link(&meta) => return Err(Reason::Link),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(e) => return Err(reason(&e)),
            }
        }
        Ok(true)
    }

    /// `Ok(false)` — уже удалено; `Err(None)` — папка не пуста.
    fn remove(&self, root: &Root, item: &Item) -> Result<bool, Option<Reason>> {
        let mut attempt = 1;
        loop {
            /* и перед повтором: за время ожидания папку могли подменить */
            if !self.check(root, item)? {
                return Ok(false);
            }
            let result = match item.kind {
                Kind::File => self.fs.remove_file(&item.path),
                Kind::Dir | Kind::Container => self.fs.remove_dir(&item.path),
            };
            match result {
                Ok(()) => return Ok(true),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    return match self.check(root, item)? {
                        true => Err(Some(Reason::Io)),
                        false => Ok(false),
                    };
                }
                Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => return Err(None),
                Err(e)
                    if matches!(classify(&e), IoClass::Busy | IoClass::Denied)
                        && attempt < self.retry.attempts =>
                {
                    attempt += 1;
                    std::thread::sleep(self.retry.delay);
                }
                Err(e) => return Err(Some(reason(&e))),
            }
        }
    }

    /// Что наше всё ещё лежит в играх, но в остатке не названо: игра, которую
    /// ждали, при выходе могла записать файлы, которых не было в плане.
    fn appeared(&self, plan: &Plan, outcome: &mut Outcome) {
        let request = Request {
            data: Vec::new(),
            ..plan.request.clone()
        };
        let now = self::plan(self.platform, &request);
        let found = now
            .items
            .into_iter()
            .filter(|i| i.kind != Kind::Container)
            .map(|i| Left {
                step: i.step,
                path: i.path,
                reason: Reason::NotEmpty,
            });
        for left in now.left.into_iter().chain(found) {
            let told = outcome
                .left
                .iter()
                .any(|l| l.path.starts_with(&left.path) || left.path.starts_with(&l.path));
            if !told {
                outcome.left.push(left);
            }
        }
    }

    pub fn run(
        &self,
        plan: &Plan,
        outside: &[&dyn Outside],
        stop: &AtomicBool,
        report: &mut dyn FnMut(Progress),
    ) -> Outcome {
        let mut outcome = Outcome {
            left: plan.left.clone(),
            ..Outcome::default()
        };
        let games = || plan.roots.iter().filter(|r| r.client.is_some());
        if !self.wait(games(), stop, report) {
            outcome.untouched = true;
            return outcome;
        }
        let mut locks = BTreeMap::new();
        let mut refused = BTreeMap::new();
        for (n, root) in plan.roots.iter().enumerate() {
            let state = match root.client {
                Some(_) => self.root_state(root),
                None => Ok(true),
            };
            match state.and_then(|_| Self::lock(root, &locks)) {
                Ok(Some((path, file))) => {
                    locks.insert(path, file);
                }
                Ok(None) => {}
                Err(reason) => {
                    refused.insert(n, reason);
                    outcome.left.push(Left {
                        step: Step::Addons,
                        path: root.dir.clone(),
                        reason,
                    });
                }
            }
        }

        /* внешние этапы встают между файловыми по своему порядку */
        let mut outside: Vec<&&dyn Outside> =
            outside.iter().filter(|o| !o.found().is_empty()).collect();
        outside.sort_by_key(|o| o.step());
        let mut outside = outside.into_iter().peekable();

        let (items, last): (Vec<&Item>, Vec<&Item>) = plan.items.iter().partition(|i| !i.last);
        let mut step = None;
        let mut unit = 0;
        let mut cancelled = false;
        for item in items {
            while let Some(other) = outside.next_if(|o| !cancelled && o.step() < item.step) {
                self.outside(*other, &mut outcome, report);
            }
            let Some(root) = plan.roots.get(item.root) else {
                continue;
            };
            if refused.contains_key(&item.root) {
                continue;
            }
            if step != Some(item.step) {
                step = Some(item.step);
                report(Progress::Step(item.step));
            }
            if unit != item.unit {
                unit = item.unit;
                /* игру могли открыть посреди удаления */
                if !cancelled && root.client.is_some() && self.open_game(root) {
                    cancelled = !self.wait(std::iter::once(root), stop, report);
                    report(Progress::Step(item.step));
                }
                cancelled |= stop.load(Ordering::SeqCst);
            }
            if cancelled {
                if item.kind != Kind::Container {
                    outcome.left.push(Left {
                        step: item.step,
                        path: item.path.clone(),
                        reason: Reason::Cancelled,
                    });
                }
                continue;
            }
            locks.remove(&item.path);
            self.item(root, item, &mut outcome);
        }
        drop(locks);
        if !cancelled {
            self.appeared(plan, &mut outcome);
        }
        for other in outside {
            if cancelled {
                outcome.left.push(Left {
                    step: other.step(),
                    path: other.found().into_iter().next().unwrap_or_default().into(),
                    reason: Reason::Cancelled,
                });
                continue;
            }
            /* программа не удаляет себя, пока есть что повторить */
            if other.step() == Step::Program && !outcome.left.is_empty() {
                continue;
            }
            self.outside(*other, &mut outcome, report);
        }
        for item in last {
            let Some(root) = plan.roots.get(item.root) else {
                continue;
            };
            if outcome.left.is_empty() && !cancelled {
                self.item(root, item, &mut outcome);
            } else {
                outcome.left.push(Left {
                    step: item.step,
                    path: item.path.clone(),
                    reason: Reason::Kept,
                });
            }
        }
        /* папка данных могла не опустеть из-за отложенных файлов */
        for item in &plan.items {
            if let Some(root) = plan.roots.get(item.root)
                && root.remove_self
                && item.path == root.dir
                && !cancelled
                && self.check(root, item) == Ok(true)
            {
                let _ = self.fs.remove_dir(&item.path);
            }
        }
        outcome
    }

    fn outside(
        &self,
        other: &dyn Outside,
        outcome: &mut Outcome,
        report: &mut dyn FnMut(Progress),
    ) {
        report(Progress::Step(other.step()));
        if let Err(reason) = other.remove() {
            outcome.left.push(Left {
                step: other.step(),
                path: other.found().into_iter().next().unwrap_or_default().into(),
                reason,
            });
        }
    }

    fn item(&self, root: &Root, item: &Item, outcome: &mut Outcome) {
        match self.remove(root, item) {
            Ok(true) => outcome.removed += 1,
            Ok(false) => {}
            Err(None) => {
                /* чужое в контейнере — не ошибка; причина в нашей папке уже названа */
                let explained = outcome.left.iter().any(|l| l.path.starts_with(&item.path));
                if item.kind == Kind::Dir && !explained {
                    outcome.left.push(Left {
                        step: item.step,
                        path: item.path.clone(),
                        reason: Reason::NotEmpty,
                    });
                }
            }
            Err(Some(reason)) => {
                /* пропавшая папка игры называется один раз, а не каждым файлом */
                let path = match reason {
                    Reason::Unavailable => &root.dir,
                    _ => &item.path,
                };
                if !outcome
                    .left
                    .iter()
                    .any(|l| l.path == *path && l.reason == reason)
                {
                    outcome.left.push(Left {
                        step: item.step,
                        path: path.clone(),
                        reason,
                    });
                }
            }
        }
    }
}
