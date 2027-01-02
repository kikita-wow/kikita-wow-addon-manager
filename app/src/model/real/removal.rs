//! Удаление настоящим ядром. Что и откуда удалять, задают `Options`: тесты
//! подставляют временные папки.

use std::sync::MutexGuard;

use kikita_game::uninstall::{
    self, DataRoot, Left, Outside, Plan as FilePlan, Progress, Reason, Request, Step, Uninstaller,
};

use super::*;
use crate::model::data;
use crate::model::env::{RemovalEvent, RemovalPlan, RemovalRow, Scope};

/// Папки вне игры и то, что удаляется не как файл.
#[derive(Default)]
pub struct Roots {
    /// Прежние собственные папки настроек программы, кроме нынешней.
    pub data: Vec<PathBuf>,
    /// Папки данных Voice: из них берутся только модели речи.
    pub voice: Vec<PathBuf>,
    /// Файл самой программы.
    pub exe: Option<PathBuf>,
    /// Ярлыки и сам EXE; `None` — программа остаётся, о чём окно говорит.
    pub own: Option<OwnFiles>,
    /// Сверх заданного сюда добавляются остановка модулей, пароли входа, запись
    /// автозапуска, ярлыки и программа.
    pub outside: Vec<Box<dyn Outside>>,
}

#[derive(Default)]
pub(super) struct State {
    /// Список, показанный игроку: удаляется ровно он.
    planned: Mutex<Option<Planned>>,
    stop: Mutex<Arc<AtomicBool>>,
}

type Key = (Scope, String, bool);
/// Номер запроса, к чему относится, список.
type Planned = (u32, Key, FilePlan);

/// Имена, которые программа пишет в свою папку.
fn data_root(dir: &Path, dedicated: bool, folders: &[String]) -> DataRoot {
    let mut files = vec![
        "settings.json.tmp",
        "queue.json",
        "queue.json.tmp",
        "releases.json",
        "releases.tmp",
        "versions.json",
        "versions.json.tmp",
        "update-queue.json",
        "update-queue.json.tmp",
        "update-queue.json.taken",
        "theme.txt",
        "language.txt",
        "instance.lock",
        "tray.txt",
    ];
    /* рядом с EXE могут лежать чужие файлы с тем же началом имени */
    if dedicated {
        files.extend([
            "settings.json.damaged-*",
            "queue.json*",
            "releases.json*",
            "versions.json*",
            "update-queue.json*",
            "autostart.txt",
        ]);
    }
    DataRoot {
        step: Step::Data,
        dir: dir.to_path_buf(),
        files: files.into_iter().map(Into::into).collect(),
        dirs: vec![(
            DOWNLOADS.into(),
            folders.iter().map(|f| format!("{f}-")).collect(),
        )],
        last: vec!["settings.json".into()],
        remove_dir: dedicated,
    }
}

fn rows(plan: &FilePlan) -> Vec<RemovalRow> {
    let mut rows: Vec<RemovalRow> = Vec::new();
    let all: std::collections::HashSet<&Path> =
        plan.items.iter().map(|i| i.path.as_path()).collect();
    for item in &plan.items {
        if !plan.has(item.step) {
            continue;
        }
        let at = match rows.iter().position(|r| r.step == item.step) {
            Some(at) => at,
            None => {
                rows.push(RemovalRow {
                    step: item.step,
                    paths: Vec::new(),
                    files: 0,
                    bytes: 0,
                });
                rows.len() - 1
            }
        };
        let row = &mut rows[at];
        row.bytes += item.size;
        if item.kind == uninstall::Kind::File {
            row.files += 1;
        }
        let top = item.path.parent().is_none_or(|p| !all.contains(p));
        if top && item.kind != uninstall::Kind::Container {
            row.paths.push(text(&item.path));
        }
    }
    rows.sort_by_key(|r| r.step);
    rows
}

impl Core {
    fn planned(&self) -> MutexGuard<'_, Option<Planned>> {
        lock(&self.removal.planned)
    }

    /// Игры, в которых могли остаться наши файлы: и убранные из списка.
    fn removal_games(&self, scope: Scope, at: &Installation) -> Vec<(PathBuf, Client)> {
        if scope != Scope::All {
            return client_of(at.client)
                .map(|c| (PathBuf::from(&at.path), *c))
                .into_iter()
                .collect();
        }
        let mut games: Vec<(PathBuf, Client)> =
            self.games().into_iter().map(|(d, c)| (d, *c)).collect();
        for path in removed(&lock(&self.settings)) {
            games.extend(CLIENTS.iter().map(|c| (PathBuf::from(&path), *c)));
        }
        games
    }

    /// Имена своих файлов профилей входа; чужие в той же папке не трогаются.
    fn profile_files(&self) -> Vec<String> {
        kikita_login::removal::plan(&self.data, None, &NoVault)
            .map(|plan| plan.files)
            .unwrap_or_default()
            .iter()
            .filter_map(|f| Some(f.file_name()?.to_string_lossy().into_owned()))
            .collect()
    }

    /// Убранные и известные игры, клиента которых эта программа не знает.
    fn unknown_games(&self) -> Vec<String> {
        lock(&self.settings)
            .installs
            .iter()
            .filter(|i| client_of(&i.client).is_none())
            .map(|i| text(&i.dir))
            .collect()
    }

    fn removal_request(
        &self,
        scope: Scope,
        at: &Installation,
        settings: bool,
    ) -> (Request, Vec<&'static str>) {
        let products = data::products();
        let games = self.removal_games(scope, at);
        let ids: Vec<&'static str> = match scope {
            Scope::All => data::ADDONS.iter().map(|a| a.id).collect(),
            Scope::Addon(id) => {
                let installed = games
                    .first()
                    .map(|(dir, client)| uninstall::installed(dir, client, &products))
                    .unwrap_or_default();
                uninstall::removal_set(&products, &installed, id)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|p| addon_id(&p.id))
                    .collect()
            }
        };
        let folders: Vec<String> = products
            .iter()
            .filter(|p| ids.iter().any(|id| p.id == *id))
            .flat_map(|p| p.folders.clone())
            .collect();
        let whole = scope == Scope::All;
        let mut roots = Vec::new();
        if whole {
            /* настройки, журнал и наборы речи модулей лежат внутри папки программы */
            roots.extend(self.modules.iter().map(|m| {
                DataRoot {
                    step: Step::Models,
                    dir: m.places().home(),
                    files: ["config.json*", "config.migrating", "log.txt*"]
                        .map(Into::into)
                        .to_vec(),
                    dirs: vec![("models".into(), vec![String::new()])],
                    last: Vec::new(),
                    remove_dir: true,
                }
            }));
            let beside = self
                .roots
                .exe
                .as_deref()
                .and_then(Path::parent)
                .and_then(|d| platform::canonical(d).ok());
            let own = platform::canonical(&self.data).ok();
            let dedicated = beside.is_none() || beside != own;
            let mut root = data_root(&self.data, dedicated, &folders);
            root.dirs.push(("login".into(), self.profile_files()));
            roots.push(root);
            roots.extend(
                self.roots
                    .data
                    .iter()
                    .filter(|d| platform::canonical(d).ok() != own)
                    .map(|d| data_root(d, true, &folders)),
            );
            roots.extend(self.roots.voice.iter().map(|dir| {
                DataRoot {
                    step: Step::Models,
                    dir: dir.clone(),
                    files: Vec::new(),
                    dirs: ["models", "model"]
                        .map(|d| (d.to_string(), vec![String::new()]))
                        .to_vec(),
                    last: Vec::new(),
                    remove_dir: true,
                }
            }));
        }
        let request = Request {
            games,
            folders,
            settings: whole || settings,
            whole,
            data: roots,
        };
        (request, ids)
    }

    fn removal_plan(&self, seq: u32, scope: Scope, at: &Installation, settings: bool) {
        let (request, mut addons) = self.removal_request(scope, at, settings);
        let plan = uninstall::plan(&*self.platform, &request);
        let left: Vec<(Step, String, Reason)> = plan
            .left
            .iter()
            .map(|l| (l.step, text(&l.path), l.reason))
            .collect();
        /* нужное чужому аддону остаётся: удалить его не обещаем */
        addons.retain(|id| {
            let Some(info) = data::ADDONS.iter().find(|a| a.id == *id) else {
                return true;
            };
            !plan.left.iter().any(|l| {
                l.reason == Reason::Kept
                    && l.path
                        .file_name()
                        .is_some_and(|n| n.eq_ignore_ascii_case(info.folder))
            })
        });
        let mut rows = rows(&plan);
        if scope == Scope::All {
            for other in &self.roots.outside {
                let found = other.found();
                if !found.is_empty() {
                    let step = other.step();
                    rows.push(RemovalRow {
                        step,
                        files: found.len(),
                        /* имена записей паролей игроку не нужны: только их число */
                        paths: if step == Step::Passwords {
                            Vec::new()
                        } else {
                            found
                        },
                        bytes: 0,
                    });
                }
            }
            rows.sort_by_key(|r| r.step);
        }
        {
            /* опоздавший список прежнего запроса новый не вытесняет */
            let mut planned = self.planned();
            if planned.as_ref().is_none_or(|p| p.0 <= seq) {
                *planned = Some((seq, (scope, at.path.clone(), settings), plan));
            }
        }
        let event = RemovalEvent::Planned(RemovalPlan {
            rows,
            addons,
            remains: (scope == Scope::All && self.program_exe.is_none())
                .then(|| self.roots.exe.as_deref().map(text))
                .flatten(),
            left,
            unknown: if scope == Scope::All {
                self.unknown_games()
            } else {
                Vec::new()
            },
        });
        self.out.send(Event::Removal { seq, event });
    }

    fn remove(
        &self,
        seq: u32,
        scope: Scope,
        at: &Installation,
        settings: bool,
        stop: &AtomicBool,
        waiting: &AtomicBool,
    ) {
        let key = (scope, at.path.clone(), settings);
        let planned = self.planned().take();
        let Some((_, _, plan)) = planned.filter(|p| p.1 == key) else {
            /* удаляем только показанное: новый список игрок подтвердит сам */
            return self.removal_plan(seq, scope, at, settings);
        };
        let outside: Vec<&dyn Outside> = if scope == Scope::All {
            self.roots
                .outside
                .iter()
                .map(|o| &**o)
                .filter(|o| o.step() != Step::Shortcuts)
                .collect()
        } else {
            Vec::new()
        };
        let uninstaller = Uninstaller::new(&*self.platform);
        let mut outcome = uninstaller.run(&plan, &outside, stop, &mut |progress| {
            waiting.store(progress == Progress::Waiting, Ordering::SeqCst);
            let event = match progress {
                Progress::Waiting => RemovalEvent::Waiting,
                Progress::Step(step) => {
                    /* пока удаляем, программа ничего не пишет заново */
                    if scope == Scope::All {
                        self.gone.store(true, Ordering::SeqCst);
                    }
                    RemovalEvent::Step(step)
                }
            };
            self.out.send(Event::Removal { seq, event });
        });
        waiting.store(false, Ordering::SeqCst);
        if let Scope::Addon(id) = scope
            && settings
            && !outcome.untouched
            && let Some(engine) = self.engine(id)
            && !engine.reset_settings()
        {
            outcome.left.push(Left {
                step: Step::Settings,
                path: engine.places().home(),
                reason: Reason::Io,
            });
        }
        /* остаток, даже из одних ссылок, игрок должен увидеть в открытой программе */
        let mut wiped = scope == Scope::All
            && !outcome.untouched
            && outcome.left.is_empty()
            && self.unknown_games().is_empty();
        /* с остатком программа не закрывается: её ярлыки ещё нужны */
        if wiped {
            let shortcuts = self.roots.outside.iter();
            for other in shortcuts.filter(|o| o.step() == Step::Shortcuts) {
                if let Err(reason) = other.remove() {
                    outcome.left.push(Left {
                        step: Step::Shortcuts,
                        path: other.found().into_iter().next().unwrap_or_default().into(),
                        reason,
                    });
                }
            }
            wiped = outcome.left.is_empty();
        }
        /* отменённый запуск чужого состояния не трогает */
        if !outcome.untouched {
            self.gone.store(wiped, Ordering::SeqCst);
        }
        for left in &outcome.left {
            self.out
                .log(format!("remove: {:?} {}", left.reason, left.path.display()));
        }
        let event = RemovalEvent::Done {
            left: outcome
                .left
                .iter()
                .map(|l| (l.step, text(&l.path), l.reason))
                .collect(),
            untouched: outcome.untouched,
            wiped,
        };
        self.out.send(Event::Removal { seq, event });
    }
}

impl Real {
    pub(super) fn plan_removal(&self, seq: u32, scope: Scope, at: Installation, settings: bool) {
        self.aside(move |core| core.removal_plan(seq, scope, &at, settings));
    }

    pub(super) fn run_removal(&mut self, seq: u32, scope: Scope, at: Installation, settings: bool) {
        let stop = Arc::new(AtomicBool::new(false));
        *lock(&self.core.removal.stop) = stop.clone();
        let waiting = self.removal_waiting.clone();
        self.removing = self
            .spawn(self.busy.clone(), move |core| {
                core.remove(seq, scope, &at, settings, &stop, &waiting)
            })
            .or(self.removing.take());
    }

    pub(super) fn cancel_removal(&self) {
        lock(&self.core.removal.stop).store(true, Ordering::SeqCst);
    }

    /// При закрытии: ожидание игры бросается, начатое удаление доводится.
    pub(super) fn finish_removal(&mut self) {
        if self.removal_waiting.load(Ordering::SeqCst) {
            self.cancel_removal();
        }
        if let Some(thread) = self.removing.take() {
            /* паника уже превращена в событие */
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreign_files_beside_the_program_are_kept() {
        let dir = std::env::temp_dir().join(format!("kikita-beside-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let ours = ["queue.json", "releases.json", "theme.txt", "versions.json"];
        let foreign = ["versions.json.bak", "queue.json-old", "autostart.txt"];
        for name in ours.iter().chain(&foreign) {
            fs::write(dir.join(name), "x").unwrap();
        }
        let request = Request {
            whole: true,
            data: vec![data_root(&dir, false, &[])],
            ..Request::default()
        };
        let plan = uninstall::plan(&kikita_game::platform::System, &request);
        let mut names: Vec<_> = plan
            .items
            .iter()
            .filter_map(|i| i.path.file_name()?.to_str())
            .collect();
        names.sort_unstable();
        assert_eq!(names, ours[..]);
        let _ = fs::remove_dir_all(dir);
    }
}
