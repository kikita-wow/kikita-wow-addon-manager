//! Настоящее ядро за границей `Environment`: kikita-game и kikita-net в рабочих потоках.
//! Поток окна только отправляет команды и забирает накопившиеся события.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use kikita_game::client::{self, CLIENTS};
use kikita_game::fsops::FsOps;
use kikita_game::platform::{self, Platform};
use kikita_game::settings::{self, Settings};
use kikita_game::{AddonSpec, AddonState, Client, Error as GameError, Installer, Recovered};
use kikita_net::cache::Cache;
use kikita_net::catalog::{self, Addon as Listed};
use kikita_net::check::{self, Candidate, Source, State};
use kikita_net::download::{self, Request as Download};
use kikita_net::github::Endpoints;
use kikita_net::versions::{self, CatalogError, Kind};
use kikita_net::{Cancel, Error as NetError, http, progress};
use serde_json::{Value, json};

use super::autostart::{Autostart, Startup};
use super::cases::{Case, from_game, from_net};
use super::data::{ADDONS, Installation};
use super::env::{
    AddonRow, Command, Environment, Event, Item, Launch, ModuleCommand, Plan, ProgramEvent,
    RunEvent, Target,
};
use super::i18n::{Arg, Msg};
use super::progress::{Eta, View};
use super::store::{Network, Stage};

mod login;
mod module;
mod own;
mod program;
mod removal;
use login::{LoginHost, NoVault};
pub use login::{LoginPort, LoginSetup};
pub use module::ModuleSetup;
use module::{Engine, Games, RemoveStartup, StopModule};
pub use own::OwnFiles;
pub use removal::Roots;
mod retire;
pub use program::ProgramSetup;
use program::ProgramState;

/// Сборка, идущая внутри программы.
pub struct Bundled {
    pub folder: &'static str,
    pub version: &'static str,
    pub archive: &'static [u8],
}

/// Кого разбудить, когда событие пришло само, без запроса окна.
pub type Wake = Arc<dyn Fn() + Send + Sync>;
const WITH_APP: &str = "with_app";

/// Пауза между опросами, пока идёт работа: она же ограничивает частоту событий.
const POLL_MS: u64 = 100;
/// Опрос окна, пока идёт только ожидание игры.
const SLOW_POLL_MS: u64 = 1000;
/// Как часто смотреть на процессы, ожидая игру или её закрытие.
const GAME_POLL: Duration = Duration::from_secs(2);
const NAMES: &str = "names";
const REMOVED: &str = "removed";
/// Сколько раз пробовать записать настройки.
const SAVE_TRIES: u32 = 10;
/// Сколько при закрытии ждать начатую команду входа: запись пароля и профиля или отмену ввода.
const LOGIN_WAIT: Duration = Duration::from_secs(3);
/// Больше этого сборка аддона быть не может.
const MAX_BUILD: u64 = 64 * 1024 * 1024;
const QUEUE: &str = "queue.json";
const CACHE: &str = "releases.json";
const DOWNLOADS: &str = "downloads";

pub struct Options {
    /// Настройки, кэш и загрузки.
    pub data: PathBuf,
    /// Папка игры задана запуском: автопоиска нет.
    pub game: Option<PathBuf>,
    pub platform: Arc<dyn Platform>,
    pub endpoints: Endpoints,
    pub http: http::Config,
    /// Системное окно выбора папки.
    pub browse: fn() -> Option<PathBuf>,
    /// Запуск EXE игры с рабочей папкой.
    pub start: fn(&Path, &Path) -> io::Result<()>,
    /// Что удаляется помимо игр и папки настроек.
    pub removal: Roots,
    pub bundled: Vec<Bundled>,
    pub modules: Vec<ModuleSetup>,
    /// `None` — запуск вместе с системой здесь не поддерживается.
    pub startup: Option<Arc<dyn Startup>>,
    pub wake: Option<Wake>,
    pub login: LoginSetup,
    pub program: ProgramSetup,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone)]
struct Out {
    tx: Sender<Event>,
    queued: Arc<AtomicUsize>,
    wake: Option<Wake>,
}

impl Out {
    fn send(&self, event: Event) {
        self.queued.fetch_add(1, Ordering::SeqCst);
        let unasked = matches!(event, Event::Module { .. } | Event::Login(_));
        /* получатель закрыт только вместе с программой */
        let _ = self.tx.send(event);
        if unasked && let Some(wake) = &self.wake {
            wake();
        }
    }

    fn log(&self, line: String) {
        self.send(Event::Log(line));
    }

    fn run(&self, run: u32, event: RunEvent) {
        self.send(Event::Run { run, event });
    }
}

struct Core {
    data: PathBuf,
    game: Option<PathBuf>,
    platform: Arc<dyn Platform>,
    endpoints: Endpoints,
    net: http::Client,
    catalog: Vec<Listed>,
    out: Out,
    settings: Mutex<Settings>,
    /// Настройки новой программы не переписываются.
    read_only: bool,
    /// Сборки из последней проверки.
    candidates: Mutex<HashMap<&'static str, Candidate>>,
    closing: Arc<AtomicBool>,
    start: fn(&Path, &Path) -> io::Result<()>,
    roots: Roots,
    removal: removal::State,
    /// Идёт или прошло полное удаление: ничего не записывать.
    gone: AtomicBool,
    bundled: Vec<Bundled>,
    modules: Vec<Arc<Engine>>,
    /// Известные игры: их получает модуль при запуске.
    known: Games,
    startup: Option<Arc<dyn Startup>>,
    program: ProgramState,
    /// EXE, который уйдёт вместе с полным удалением, и отметка, что пора.
    program_exe: Option<PathBuf>,
    delete_program: Arc<AtomicBool>,
}

struct Stop {
    net: Cancel,
    install: Arc<AtomicBool>,
}

impl Default for Stop {
    fn default() -> Self {
        Self {
            net: Cancel::default(),
            install: Arc::new(AtomicBool::new(false)),
        }
    }
}

enum Job {
    Recover,
    Local(Installation),
    Select(String),
    Check(Installation, Cancel),
    Install(Plan, Cancel, Arc<AtomicBool>),
    Rename(String, String),
    Forget(String),
    WithApp(&'static str, bool),
    CheckProgram(Cancel),
    SaveQueue(String, Vec<&'static str>),
    TakeQueue,
}

pub struct Real {
    core: Arc<Core>,
    jobs: Option<Sender<Job>>,
    worker: Option<JoinHandle<()>>,
    events: Receiver<Event>,
    /// Сколько заданий ещё выполняется.
    busy: Arc<AtomicUsize>,
    /// Долгие ожидания игры: окну хватает редкого опроса.
    lingering: Arc<AtomicUsize>,
    /// Ожидание закрытия запущенной игры и ожидание её запуска.
    watch: Arc<AtomicBool>,
    detect: Arc<AtomicBool>,
    launch: Launch,
    install: Stop,
    check: Cancel,
    wait: Arc<AtomicBool>,
    /// Системное окно выбора папки уже открыто.
    browsing: Arc<AtomicBool>,
    browse: fn() -> Option<PathBuf>,
    removing: Option<JoinHandle<()>>,
    removal_waiting: Arc<AtomicBool>,
    port: Box<dyn LoginPort>,
    /// Команды входа без ответа.
    asked: Arc<AtomicUsize>,
    /// Отмена идущего обновления программы.
    program_cancel: Cancel,
}

/// Снимает занятость и сообщает о панике вместо зависания.
fn guarded(busy: &AtomicUsize, out: &Out, crashed: Event, work: impl FnOnce()) {
    if catch_unwind(AssertUnwindSafe(work)).is_err() {
        out.send(crashed);
    }
    busy.fetch_sub(1, Ordering::SeqCst);
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn names(settings: &Settings) -> serde_json::Map<String, Value> {
    settings
        .extra
        .get(NAMES)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

fn removed(settings: &Settings) -> Vec<String> {
    settings
        .extra
        .get(REMOVED)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| Some(p.as_str()?.to_string()))
        .collect()
}

fn client_of(id: &str) -> Option<&'static Client> {
    client::by_id(id)
}

/// Аддон окна по записи каталога: связывает папка, а не название.
fn id_of(folder: &str) -> Option<&'static str> {
    ADDONS.iter().find(|a| a.folder == folder).map(|a| a.id)
}

fn addon_id(id: &str) -> Option<&'static str> {
    ADDONS.iter().find(|a| a.id == id).map(|a| a.id)
}

fn with_app(settings: &Settings) -> Vec<String> {
    settings
        .extra
        .get(WITH_APP)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| Some(p.as_str()?.to_string()))
        .collect()
}

fn spec(addon: &Listed, client: &Client) -> Option<AddonSpec> {
    let build = addon.build(client.id)?;
    let mut spec = AddonSpec::new(&addon.folder, &build.toc);
    spec.clients = vec![build.client.clone()];
    /* данные игрока заданы описанием аддона и переживают обновление */
    spec.preserve = ADDONS
        .iter()
        .find(|a| a.folder == addon.folder)
        .map(|a| a.preserved())
        .unwrap_or_default();
    Some(spec)
}

/// Пауза мелкими шагами; `false` — ожидание отменено.
fn pause(time: Duration, stop: &AtomicBool) -> bool {
    let start = Instant::now();
    while start.elapsed() < time {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    !stop.load(Ordering::SeqCst)
}

fn read_queue(data: &Path, dir: &Path) -> Vec<&'static str> {
    let Some(queue) = fs::read(data.join(QUEUE))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    else {
        return Vec::new();
    };
    if queue["path"].as_str().map(Path::new) != Some(dir) {
        return Vec::new();
    }
    queue["ids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|id| addon_id(id.as_str()?))
        .collect()
}

impl Real {
    pub fn new(options: Options) -> Result<Real, String> {
        let Options {
            data,
            game,
            platform,
            endpoints,
            mut http,
            browse,
            start,
            mut removal,
            bundled,
            modules,
            startup,
            wake,
            login,
            program,
        } = options;
        fs::create_dir_all(&data).map_err(|e| format!("{}: {e}", data.display()))?;
        let catalog = catalog::parse(catalog::SHIPPED).map_err(|e| e.to_string())?;
        let space = platform.clone();
        http.free_space = Some(Arc::new(move |dir: &Path| space.free_space(dir).ok()));

        let mut launch = Launch {
            network: Some(Network::Ok),
            ..Launch::default()
        };
        let mut read_only = false;
        let settings = match settings::load(&FsOps::default(), &data) {
            Ok(loaded) => {
                launch.incident = loaded.damaged.map(|_| Case::Z10);
                loaded.settings
            }
            Err(_) => {
                read_only = true;
                launch.incident = Some(Case::Z10);
                Settings::default()
            }
        };
        let game = game.map(|g| platform::canonical(&g).unwrap_or(g));
        if let Some(dir) = &game {
            launch.resume = read_queue(&data, dir);
            launch.resume_at = text(dir);
        } else if let Some(saved) = settings.selected.and_then(|i| settings.installs.get(i))
            && let Some(client) = client_of(&saved.client)
        {
            launch.resume = read_queue(&data, &saved.dir);
            launch.resume_at = text(&saved.dir);
            launch.selected = Some(Installation {
                path: text(&saved.dir),
                client: client.id,
            });
        }
        launch.games = settings
            .installs
            .iter()
            .filter_map(|i| {
                Some(Installation {
                    path: text(&i.dir),
                    client: client_of(&i.client)?.id,
                })
            })
            .collect();
        launch.names = names(&settings)
            .iter()
            .filter_map(|(path, name)| Some((path.clone(), name.as_str()?.to_string())))
            .collect();

        launch.with_app = with_app(&settings).into_iter().collect();
        if let Some(startup) = &startup {
            let now = startup.read();
            /* программу могли перенести: запись обновляется на нынешний путь */
            if now.on {
                let _ = startup.write(now);
            }
            launch.autostart = Some(now);
        }
        let (tx, events) = channel();
        let out = Out {
            tx,
            queued: Arc::new(AtomicUsize::new(0)),
            wake,
        };
        let known: Games = Arc::new(Mutex::new(
            settings
                .installs
                .iter()
                .map(|i| i.dir.clone())
                .chain(game.clone())
                .collect(),
        ));
        let modules: Vec<Arc<Engine>> = modules
            .into_iter()
            .map(|setup| Arc::new(Engine::new(setup, known.clone(), out.clone())))
            .collect();
        for engine in &modules {
            let name = ADDONS
                .iter()
                .find(|a| a.id == engine.id())
                .and_then(|a| a.module.as_ref())
                .map_or(engine.id(), |m| m.name);
            removal.outside.push(Box::new(StopModule {
                engine: engine.clone(),
                name: name.into(),
            }));
        }
        if let Some(startup) = &startup {
            removal
                .outside
                .push(Box::new(RemoveStartup(startup.clone())));
        }
        if let Some(vault) = &login.vault {
            removal
                .outside
                .push(Box::new(kikita_login::removal::Passwords(vault.clone())));
        }
        let delete_program = Arc::new(AtomicBool::new(false));
        let mut program_exe = None;
        if let Some(files) = removal.own.take() {
            program_exe = Some(files.exe.clone());
            removal.outside.push(Box::new(own::Shortcuts {
                exe: files.exe.clone(),
                dirs: files.shortcuts,
            }));
            removal.outside.push(Box::new(own::Program {
                exe: files.exe,
                armed: delete_program.clone(),
            }));
        }
        launch.migrate = login.migrate;
        let host = LoginHost {
            platform: platform.clone(),
            catalog: catalog.clone(),
        };
        let asked = Arc::new(AtomicUsize::new(0));
        let port = {
            let (out, asked) = (out.clone(), asked.clone());
            let sink = move |reply: kikita_login::Event| {
                if !matches!(reply, kikita_login::Event::Stage(_)) {
                    asked.fetch_sub(1, Ordering::SeqCst);
                }
                out.send(Event::Login(reply));
            };
            (login.port)(&data, Arc::new(host), Box::new(sink))
        };
        let closing = Arc::new(AtomicBool::new(false));
        let program = ProgramState::new(program, &data);
        let core = Arc::new(Core {
            program_exe,
            delete_program,
            program,
            data,
            game,
            platform,
            endpoints,
            net: http::Client::new(http),
            catalog,
            out,
            settings: Mutex::new(settings),
            read_only,
            candidates: Mutex::new(HashMap::new()),
            closing,
            start,
            roots: removal,
            removal: removal::State::default(),
            gone: AtomicBool::new(false),
            bundled,
            modules,
            known,
            startup,
        });
        let busy = Arc::new(AtomicUsize::new(0));
        let (jobs, queue) = channel::<Job>();
        let (worker_core, worker_busy) = (core.clone(), busy.clone());
        let worker = std::thread::Builder::new()
            .name("kikita-core".into())
            .spawn(move || {
                for job in queue {
                    let core = &worker_core;
                    guarded(&worker_busy, &core.out, Event::Crashed, || core.handle(job));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Real {
            core,
            jobs: Some(jobs),
            worker: Some(worker),
            events,
            busy,
            launch,
            install: Stop::default(),
            check: Cancel::default(),
            wait: Arc::new(AtomicBool::new(false)),
            browsing: Arc::default(),
            browse,
            lingering: Arc::default(),
            watch: Arc::default(),
            detect: Arc::default(),
            removing: None,
            removal_waiting: Arc::default(),
            port,
            asked,
            program_cancel: Cancel::default(),
        })
    }

    fn job(&self, job: Job) {
        if let Some(jobs) = &self.jobs {
            self.busy.fetch_add(1, Ordering::SeqCst);
            if jobs.send(job).is_err() {
                self.busy.fetch_sub(1, Ordering::SeqCst);
                self.core.out.send(Event::Crashed);
            }
        }
    }

    /// Новое слежение за игрой отменяет прежнее.
    fn restart(flag: &mut Arc<AtomicBool>) -> Arc<AtomicBool> {
        flag.store(true, Ordering::SeqCst);
        *flag = Arc::default();
        flag.clone()
    }

    /// Долгое ожидание не должно задерживать очередь рабочего потока.
    fn aside(&self, work: impl FnOnce(&Core) + Send + 'static) {
        self.thread(self.busy.clone(), work);
    }

    fn update_program(
        &mut self,
        game: Option<String>,
        ids: Vec<&'static str>,
        modules: Vec<&'static str>,
    ) {
        self.program_cancel = Cancel::default();
        let cancel = self.program_cancel.clone();
        let (core, busy) = (self.core.clone(), self.busy.clone());
        busy.fetch_add(1, Ordering::SeqCst);
        let spawned = std::thread::Builder::new()
            .name("kikita-update".into())
            .spawn(move || {
                let crashed = Event::Program(ProgramEvent::Failed {
                    key: "program.err.generic",
                    detail: "паника потока обновления".into(),
                });
                guarded(&busy, &core.out, crashed, || {
                    core.update_program(game, &ids, &modules, &cancel)
                });
            });
        if spawned.is_err() {
            self.busy.fetch_sub(1, Ordering::SeqCst);
            self.core.out.send(Event::SideCrashed);
        }
    }

    /// Ожидание игры может длиться часами: поток окна не должен из-за него частить.
    fn linger(&self, work: impl FnOnce(&Core) + Send + 'static) {
        self.thread(self.lingering.clone(), work);
    }

    fn thread(&self, busy: Arc<AtomicUsize>, work: impl FnOnce(&Core) + Send + 'static) {
        self.spawn(busy, work);
    }

    fn spawn(
        &self,
        busy: Arc<AtomicUsize>,
        work: impl FnOnce(&Core) + Send + 'static,
    ) -> Option<JoinHandle<()>> {
        let core = self.core.clone();
        busy.fetch_add(1, Ordering::SeqCst);
        let spawned = std::thread::Builder::new()
            .name("kikita-aside".into())
            .spawn({
                let busy = busy.clone();
                move || guarded(&busy, &core.out, Event::SideCrashed, || work(&core))
            });
        if spawned.is_err() {
            busy.fetch_sub(1, Ordering::SeqCst);
            self.core.out.send(Event::SideCrashed);
        }
        spawned.ok()
    }
}

impl Environment for Real {
    fn launch(&mut self) -> Launch {
        std::mem::take(&mut self.launch)
    }

    fn send(&mut self, command: Command) {
        match command {
            Command::PlanRemoval {
                seq,
                scope,
                at,
                settings,
            } => self.plan_removal(seq, scope, at, settings),
            Command::Remove {
                seq,
                scope,
                at,
                settings,
            } => self.run_removal(seq, scope, at, settings),
            Command::CancelRemoval => self.cancel_removal(),
            Command::Recover => self.job(Job::Recover),
            Command::CheckProgram => {
                self.check = Cancel::default();
                self.job(Job::CheckProgram(self.check.clone()));
            }
            Command::UpdateProgram { game, ids, modules } => {
                self.update_program(game, ids, modules);
            }
            Command::CancelProgram => self.program_cancel.cancel(),
            Command::TakeQueue => self.job(Job::TakeQueue),
            Command::SaveQueue { path, ids } => self.job(Job::SaveQueue(path, ids)),
            Command::Local(at) => self.job(Job::Local(at)),
            Command::Select(path) => self.job(Job::Select(path)),
            Command::Check(at) => {
                self.check = Cancel::default();
                self.job(Job::Check(at, self.check.clone()));
            }
            Command::Install(plan) => {
                self.install = Stop::default();
                let (net, flag) = (self.install.net.clone(), self.install.install.clone());
                self.job(Job::Install(plan, net, flag));
            }
            Command::CancelInstall => {
                self.install.net.cancel();
                self.install.install.store(true, Ordering::SeqCst);
                let _ = fs::remove_file(self.core.data.join(QUEUE));
            }
            Command::Search => self.aside(Core::search),
            Command::Browse => {
                if self.browsing.swap(true, Ordering::SeqCst) {
                    return;
                }
                let (browse, browsing) = (self.browse, self.browsing.clone());
                self.aside(move |core| {
                    let chosen = browse();
                    browsing.store(false, Ordering::SeqCst);
                    if let Some(dir) = chosen {
                        core.out.send(Event::Browsed(text(&dir)));
                    }
                });
            }
            Command::WaitGame(at) => {
                self.wait.store(true, Ordering::SeqCst);
                self.wait = Arc::new(AtomicBool::new(false));
                let stop = self.wait.clone();
                self.aside(move |core| core.wait(&at, &stop));
            }
            Command::CancelWait => {
                self.wait.store(true, Ordering::SeqCst);
                let _ = fs::remove_file(self.core.data.join(QUEUE));
            }
            Command::Play(at) => {
                let stop = Self::restart(&mut self.watch);
                self.linger(move |core| core.play(&at, &stop));
            }
            Command::Probe(at) => {
                let stop = Self::restart(&mut self.watch);
                self.linger(move |core| core.probe(&at, &stop));
            }
            Command::WatchGames(on) => {
                let stop = Self::restart(&mut self.detect);
                /* папка задана запуском: чужие процессы не трогаем */
                if on && self.core.game.is_none() {
                    self.linger(move |core| core.watch_games(&stop));
                }
            }
            Command::Rename { path, name } => self.job(Job::Rename(path, name)),
            Command::Forget(path) => self.job(Job::Forget(path)),
            Command::Module { id, command } => {
                if let ModuleCommand::WithApp(on) = command {
                    self.job(Job::WithApp(id, on));
                } else if let Some(engine) = self.core.engine(id) {
                    engine.command(command);
                }
            }
            Command::SetAutostart(value) => self.core.set_autostart(value),
            Command::Login(command) => {
                if !matches!(command, kikita_login::Command::Cancel) {
                    self.asked.fetch_add(1, Ordering::SeqCst);
                }
                self.port.send(command);
            }
        }
    }

    fn poll(&mut self, _ms: u64) -> Vec<Event> {
        let events: Vec<_> = self.events.try_iter().collect();
        self.core
            .out
            .queued
            .fetch_sub(events.len(), Ordering::SeqCst);
        events
    }

    fn next_due(&self) -> Option<u64> {
        let waiting = self.busy.load(Ordering::SeqCst) > 0
            || self.asked.load(Ordering::SeqCst) > 0
            || self.core.out.queued.load(Ordering::SeqCst) > 0;
        if waiting {
            Some(POLL_MS)
        } else {
            (self.lingering.load(Ordering::SeqCst) > 0).then_some(SLOW_POLL_MS)
        }
    }

    fn shutdown(&mut self) {
        let first = !self.core.closing.swap(true, Ordering::SeqCst);
        self.port.send(kikita_login::Command::Cancel);
        /* загрузка останавливается с сохранением, начатая замена доводится */
        self.install.net.suspend();
        self.install.install.store(true, Ordering::SeqCst);
        self.check.suspend();
        self.program_cancel.suspend();
        self.wait.store(true, Ordering::SeqCst);
        self.watch.store(true, Ordering::SeqCst);
        self.detect.store(true, Ordering::SeqCst);
        self.finish_removal();
        for engine in &self.core.modules {
            engine.close();
        }
        self.jobs = None;
        if let Some(worker) = self.worker.take() {
            /* паника уже превращена в событие */
            let _ = worker.join();
        }
        let start = Instant::now();
        while first && self.asked.load(Ordering::SeqCst) > 0 && start.elapsed() < LOGIN_WAIT {
            std::thread::sleep(Duration::from_millis(10));
        }
        /* только после удаления без остатка */
        if self.core.gone.load(Ordering::SeqCst)
            && self.core.delete_program.swap(false, Ordering::SeqCst)
            && let Some(exe) = &self.core.program_exe
        {
            let _ = own::delete_after_exit(exe);
        }
    }

    fn login_hints(&self, at: &Installation) -> (String, String) {
        client_of(at.client)
            .map(|c| login::hints(c, Path::new(&at.path)))
            .unwrap_or_default()
    }

    /* примеров путей нет: выбор всегда в системном окне */
    fn folder_choices(&self) -> Vec<(String, &'static str, bool)> {
        Vec::new()
    }
}

impl Drop for Real {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/* ---------- Задания ---------- */
impl Core {
    fn handle(&self, job: Job) {
        if self.closing.load(Ordering::SeqCst) {
            return;
        }
        match job {
            Job::Recover => self.recover(),
            Job::Local(at) => {
                if let Some(client) = client_of(at.client) {
                    let rows = self.local(client, Path::new(&at.path));
                    self.out.send(Event::Local {
                        path: at.path,
                        rows,
                    });
                }
            }
            Job::Select(path) => self.select(path),
            Job::Check(at, cancel) => self.check(at, &cancel),
            Job::Install(plan, net, flag) => self.install(&plan, &net, &flag),
            Job::Rename(path, name) => self.rename(path, name),
            Job::Forget(path) => self.forget_game(&path),
            Job::WithApp(id, on) => self.set_with_app(id, on),
            Job::CheckProgram(cancel) => {
                self.catalog_refresh(&cancel);
            }
            Job::SaveQueue(path, ids) => self.save_queue(&path, &ids),
            Job::TakeQueue => self.take_queue(),
        }
    }

    fn engine(&self, id: &str) -> Option<&Engine> {
        self.modules.iter().find(|m| m.id() == id).map(|m| &**m)
    }

    fn set_with_app(&self, id: &str, on: bool) {
        let mut settings = lock(&self.settings);
        let mut all = with_app(&settings);
        all.retain(|m| m != id);
        if on {
            all.push(id.into());
        }
        settings.extra.insert(WITH_APP.into(), json!(all));
        self.save_settings(&settings);
    }

    fn set_autostart(&self, value: Autostart) {
        let Some(startup) = &self.startup else { return };
        if let Err(e) = startup.write(value) {
            self.out.log(format!("autostart: {e}"));
        }
        self.out.send(Event::Autostart(Some(startup.read())));
    }

    fn bundle(&self, folder: &str) -> Option<&Bundled> {
        self.bundled.iter().find(|b| b.folder == folder)
    }

    fn candidate(&self, folder: &str) -> Option<Candidate> {
        use sha2::{Digest, Sha256};
        self.bundle(folder).map(|b| Candidate {
            version: b.version.into(),
            source: Source::Bundled,
            sha256: Sha256::digest(b.archive)
                .iter()
                .map(|x| format!("{x:02x}"))
                .collect(),
            size: Some(b.archive.len() as u64),
        })
    }

    fn installer<'a>(&'a self, client: &'a Client) -> Installer<'a> {
        Installer::new(client, &*self.platform)
    }

    fn remember(&self, dir: &Path, client: &'static str) {
        let mut settings = lock(&self.settings);
        let install = settings::Install {
            dir: dir.to_path_buf(),
            client: client.into(),
        };
        let at = match settings.installs.iter().position(|i| *i == install) {
            Some(at) => at,
            None => {
                settings.installs.push(install);
                settings.installs.len() - 1
            }
        };
        settings.selected = Some(at);
        let mut known = lock(&self.known);
        if !known.iter().any(|d| d == dir) {
            known.push(dir.to_path_buf());
        }
        drop(known);
        /* выбранная снова игра больше не считается убранной */
        let mut gone = removed(&settings);
        let before = gone.len();
        gone.retain(|p| *p != text(dir));
        if gone.len() != before {
            settings.extra.insert(REMOVED.into(), json!(gone));
        }
        self.save_settings(&settings);
    }

    fn save_settings(&self, settings: &Settings) {
        if self.read_only || self.gone.load(Ordering::SeqCst) {
            return;
        }
        /* файл на мгновение держит чужое чтение (антивирус): выбор игрока не теряем */
        let mut tries = 0;
        while let Err(e) = settings::save(&FsOps::default(), &self.data, settings) {
            tries += 1;
            if tries == SAVE_TRIES {
                self.out.log(format!("settings: {e}"));
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn rename(&self, path: String, name: String) {
        let mut settings = lock(&self.settings);
        let mut all = names(&settings);
        if name.is_empty() {
            all.remove(&path);
        } else {
            all.insert(path, name.into());
        }
        settings.extra.insert(NAMES.into(), all.into());
        self.save_settings(&settings);
    }

    fn forget_game(&self, path: &str) {
        let mut settings = lock(&self.settings);
        let selected = settings
            .selected
            .and_then(|i| settings.installs.get(i).cloned());
        settings.installs.retain(|i| text(&i.dir) != path);
        settings.selected = selected.and_then(|s| settings.installs.iter().position(|i| *i == s));
        let mut all = names(&settings);
        all.remove(path);
        settings.extra.insert(NAMES.into(), all.into());
        let mut gone = removed(&settings);
        gone.push(path.to_string());
        settings.extra.insert(REMOVED.into(), json!(gone));
        self.save_settings(&settings);
    }

    /// Запускает EXE, который таблица клиентов признаёт игрой, и ждёт её закрытия.
    fn play(&self, at: &Installation, stop: &AtomicBool) {
        let Some(client) = client_of(at.client) else {
            return;
        };
        let game = PathBuf::from(&at.path);
        /* игра уже открыта: второй копии не запускаем и не ругаемся */
        if !kikita_game::running::run_state(&*self.platform, client, &game).blocks() {
            use kikita_game::detect::{Probe, probe};
            let failed = match probe(&*self.platform, client, &game) {
                Probe::Game(found) => (self.start)(&found.exe, &game).err().map(|e| {
                    self.out.log(format!("{}: {e}", found.exe.display()));
                    /* Windows: программе нужны права администратора */
                    if cfg!(windows) && e.raw_os_error() == Some(740) {
                        Arg::Key("play.elevated")
                    } else {
                        Arg::Text(e.to_string())
                    }
                }),
                _ => Some(Arg::Key("play.no-exe")),
            };
            if let Some(reason) = failed {
                self.out.send(Event::PlayFailed {
                    path: at.path.clone(),
                    reason,
                });
                return;
            }
        }
        self.follow(at, client, stop);
    }

    fn probe(&self, at: &Installation, stop: &AtomicBool) {
        let Some(client) = client_of(at.client) else {
            return;
        };
        if kikita_game::running::run_state(&*self.platform, client, Path::new(&at.path)).blocks() {
            self.follow(at, client, stop);
        } else {
            self.out.send(Event::Running {
                path: at.path.clone(),
                running: false,
            });
        }
    }

    /// Игра открыта: сообщить об этом и о закрытии.
    fn follow(&self, at: &Installation, client: &'static Client, stop: &AtomicBool) {
        let report = |running| {
            self.out.send(Event::Running {
                path: at.path.clone(),
                running,
            });
        };
        report(true);
        let game = Path::new(&at.path);
        loop {
            if !pause(GAME_POLL, stop) {
                return;
            }
            if !kikita_game::running::run_state(&*self.platform, client, game).blocks() {
                report(false);
                return;
            }
        }
    }

    /// Ищет среди процессов игру из любой папки, пока её не найдёт.
    fn watch_games(&self, stop: &AtomicBool) {
        while !stop.load(Ordering::SeqCst) {
            if let Some(found) = self.running_game() {
                self.out.send(Event::Detected(found));
                return;
            }
            if !pause(GAME_POLL, stop) {
                return;
            }
        }
    }

    fn running_game(&self) -> Option<Installation> {
        use kikita_game::detect::{Probe, probe};
        use kikita_game::running::{RunState, run_state};
        let mut seen = Vec::new();
        for process in self.platform.processes().unwrap_or_default() {
            let Some(dir) = process.exe.as_deref().and_then(Path::parent) else {
                continue;
            };
            let Ok(dir) = platform::canonical(dir) else {
                continue;
            };
            if seen.contains(&dir) {
                continue;
            }
            for client in CLIENTS {
                if matches!(probe(&*self.platform, client, &dir), Probe::Game(_))
                    && matches!(
                        run_state(&*self.platform, client, &dir),
                        RunState::Running(_)
                    )
                {
                    return Some(Installation {
                        path: text(&dir),
                        client: client.id,
                    });
                }
            }
            seen.push(dir);
        }
        None
    }

    /// Все известные игры: из настроек и заданная запуском.
    fn games(&self) -> Vec<(PathBuf, &'static Client)> {
        let mut games: Vec<(PathBuf, &'static Client)> = lock(&self.settings)
            .installs
            .iter()
            .filter_map(|i| Some((i.dir.clone(), client_of(&i.client)?)))
            .collect();
        if let Some(dir) = &self.game {
            for client in CLIENTS {
                let found = kikita_game::detect::resolve(&*self.platform, client, dir);
                games.extend(found.into_iter().flatten().map(|f| (f.dir, client)));
            }
        }
        games.dedup_by(|a, b| a.0 == b.0 && a.1.id == b.1.id);
        games
    }

    fn recover(&self) {
        for (dir, client) in self.games() {
            if !self.platform.volume_present(&dir) || !dir.is_dir() {
                continue;
            }
            match self.installer(client).recover(&dir) {
                Ok(Recovered::Nothing) => {}
                Ok(done) => {
                    self.out.log(format!("recover: {done:?}"));
                    self.out.send(Event::Recovered(Case::Z12));
                }
                Err(e) => {
                    self.out.log(format!("recover: {e}"));
                    self.out.send(Event::Recovered(from_game(&e)));
                }
            }
        }
    }

    fn search(&self) {
        if let Some(dir) = &self.game {
            self.select(text(dir));
            self.out.send(Event::SearchDone);
            return;
        }
        let previous: Vec<PathBuf> = lock(&self.settings)
            .installs
            .iter()
            .map(|i| i.dir.clone())
            .collect();
        let gone = removed(&lock(&self.settings));
        for client in CLIENTS {
            let options = kikita_game::search::Options {
                previous: previous.clone(),
                ..Default::default()
            };
            kikita_game::search::search(
                &*self.platform,
                client,
                &options,
                &self.closing,
                |_, found| {
                    if !gone.contains(&text(&found.dir)) {
                        self.out.send(Event::Found(Installation {
                            path: text(&found.dir),
                            client: found.client,
                        }));
                    }
                },
            );
        }
        self.out.send(Event::SearchDone);
    }

    fn select(&self, path: String) {
        let mut found = Vec::new();
        let mut error = None;
        for client in CLIENTS {
            match kikita_game::detect::resolve(&*self.platform, client, Path::new(&path)) {
                Ok(list) => found.extend(list),
                Err(e) => error = Some(e),
            }
        }
        match found.as_slice() {
            [] => self.out.send(Event::Rejected {
                path,
                case: error.as_ref().map_or(Case::Z4, from_game),
            }),
            [one] => {
                self.remember(&one.dir, one.client);
                self.out.send(Event::Selected(Installation {
                    path: text(&one.dir),
                    client: one.client,
                }));
            }
            many => self.out.send(Event::Several(
                many.iter()
                    .map(|f| Installation {
                        path: text(&f.dir),
                        client: f.client,
                    })
                    .collect(),
            )),
        }
    }

    /// Что установлено: только чтение с диска.
    fn local(&self, client: &Client, game: &Path) -> Vec<AddonRow> {
        let installer = self.installer(client);
        self.catalog
            .iter()
            .filter_map(|addon| {
                let id = id_of(&addon.folder)?;
                let spec = spec(addon, client)?;
                let (installed, broken) = match installer.state(game, &spec) {
                    Ok(AddonState::Missing) => (None, false),
                    Ok(AddonState::Installed { version }) => (
                        Some(version.unwrap_or_else(|| super::store::UNKNOWN.into())),
                        false,
                    ),
                    Ok(AddonState::Incomplete) => {
                        let version = fs::read(
                            installer
                                .client
                                .addons
                                .iter()
                                .fold(game.to_path_buf(), |p, s| p.join(s))
                                .join(&spec.folder)
                                .join(&spec.toc),
                        )
                        .ok()
                        .and_then(|t| kikita_game::toc_version(&String::from_utf8_lossy(&t)));
                        (
                            Some(version.unwrap_or_else(|| super::store::UNKNOWN.into())),
                            true,
                        )
                    }
                    Err(e) => {
                        self.out.log(format!("{}: {e}", addon.folder));
                        (None, false)
                    }
                };
                /* прежняя папка рядом с новой: игра загрузит обе */
                let broken =
                    broken || (installed.is_some() && !retire::old(client, game, id).is_empty());
                let revoked = installed
                    .as_deref()
                    .and_then(|v| self.program.revocation(&addon.folder, v));
                Some(AddonRow {
                    revoked,
                    id,
                    installed,
                    broken,
                    target: None,
                    blocked: None,
                    /* сборка, идущая только вместе с программой, но не вошедшая в эту */
                    excluded: addon.bundled_only && self.bundle(&addon.folder).is_none(),
                })
            })
            .collect()
    }

    fn check(&self, at: Installation, cancel: &Cancel) {
        let Some(client) = client_of(at.client) else {
            return;
        };
        let game = PathBuf::from(&at.path);
        use kikita_game::detect::{Previous, check_previous};
        let rejected = match check_previous(&*self.platform, client, &game) {
            Previous::Ok(_) => None,
            Previous::DriveUnavailable => Some(Case::Z7),
            Previous::Missing => Some(Case::Z6),
            Previous::NotGame => Some(Case::Z4),
            Previous::WrongVersion(_) => Some(Case::Z5),
        };
        if let Some(case) = rejected {
            self.out.send(Event::Rejected {
                path: at.path,
                case,
            });
            return;
        }
        self.remember(&game, client.id);
        /* каталог раньше списка: отозванные версии берутся из него */
        let signed = self.catalog_refresh(cancel);
        let mut rows = self.local(client, &game);
        self.out.send(Event::Local {
            path: at.path.clone(),
            rows: rows.clone(),
        });

        let wanted: Vec<Listed> = self
            .catalog
            .iter()
            .filter(|a| {
                (!a.bundled_only || self.bundle(&a.folder).is_some())
                    && a.build(client.id).is_some()
            })
            .cloned()
            .collect();
        let bundled: BTreeMap<String, Candidate> = wanted
            .iter()
            .filter_map(|a| Some((a.folder.clone(), self.candidate(&a.folder)?)))
            .collect();
        /* неполная установка заменяется заново, поэтому её версия не учитывается */
        let installed: BTreeMap<String, String> = rows
            .iter()
            .filter(|r| !r.broken)
            .filter_map(|r| {
                let folder = ADDONS.iter().find(|a| a.id == r.id)?.folder;
                Some((folder.to_string(), r.installed.clone()?))
            })
            .collect();
        let cache_path = self.data.join(CACHE);
        let mut cache = Cache::load(&cache_path);
        /* подписанный каталог решает за свои аддоны; остальные обновляются прямо с GitHub */
        let signed_catalog = signed.as_ref().and_then(|(c, _)| c.as_ref());
        let (listed, direct): (Vec<Listed>, Vec<Listed>) = wanted.into_iter().partition(|a| {
            signed_catalog.is_some_and(|c| {
                !self.program.api_fallback()
                    || c.product(Kind::Addon, &a.folder, client.id).is_some()
            })
        });
        let request = check::Request {
            addons: &direct,
            client: client.id,
            installed: &installed,
            bundled: &bundled,
            max_parallel: 4,
            now: SystemTime::now(),
        };
        let mut network = Network::Ok;
        let mut problem = None;
        let catalog_problem = signed.as_ref().and_then(|(_, p)| p.as_ref());
        match catalog_problem {
            Some(CatalogError::Net(NetError::Offline)) => network = Network::Offline,
            Some(CatalogError::Net(e)) => problem = Some(from_net(e, false)),
            _ => {}
        }
        let mut outcomes = signed_catalog.map_or_else(Vec::new, |catalog| {
            versions::check_addons(
                catalog,
                &listed,
                client.id,
                &self.program.version,
                &installed,
                &bundled,
            )
        });
        if direct.is_empty() {
            /* всё решил подписанный каталог */
        } else if self.program.api_fallback() {
            outcomes.extend(check::check(
                &self.net,
                &self.endpoints,
                &request,
                &mut cache,
                cancel,
            ));
            if !self.gone.load(Ordering::SeqCst)
                && cancel.check().is_ok()
                && let Err(e) = cache.save(&cache_path)
            {
                self.out.log(format!("cache: {e}"));
            }
            /* ответ API годится: о каталоге игроку знать незачем */
            problem = None;
        } else {
            /* без каталога остаётся только то, что идёт внутри программы */
            outcomes.extend(bundled.iter().map(|(folder, own)| check::Outcome {
                folder: folder.clone(),
                state: match installed.get(folder) {
                    None => State::Install(own.clone()),
                    Some(_) => State::Unknown,
                },
                problem: None,
                fetched_at: None,
                from_cache: false,
                needs_app: None,
            }));
        }
        if cancel.check().is_err() {
            return;
        }
        let mut candidates = HashMap::new();
        for outcome in outcomes {
            let Some(id) = id_of(&outcome.folder) else {
                continue;
            };
            let Some(row) = rows.iter_mut().find(|r| r.id == id) else {
                continue;
            };
            if let Some(e) = &outcome.problem {
                self.out.log(format!("{}: {e}", outcome.folder));
                match e {
                    NetError::Offline => network = Network::Offline,
                    NetError::RateLimited { .. } => network = Network::Limit,
                    other => problem = Some(from_net(other, false)),
                }
            }
            if outcome.needs_app.is_some() {
                row.blocked = Some(Case::O13.key());
            }
            let own = bundled.get(&outcome.folder);
            /* неполную установку чинит та же сборка из программы */
            if let Some(own) = own
                && matches!(&outcome.state, State::UpToDate { version } if *version == own.version)
            {
                candidates.insert(id, own.clone());
            }
            let candidate = match outcome.state {
                State::Install(c) | State::InstalledUnknown(c) | State::Update { to: c, .. } => {
                    Some(c)
                }
                State::UpToDate { version } => {
                    row.target = Some(Target {
                        version,
                        bundled: own.is_some(),
                    });
                    None
                }
                State::InstalledNewer { latest, .. } => {
                    row.target = Some(Target {
                        version: latest,
                        bundled: false,
                    });
                    None
                }
                State::NoRelease | State::Unknown | State::UnsupportedClient => None,
            };
            if let Some(candidate) = candidate {
                row.target = Some(Target {
                    version: candidate.version.clone(),
                    bundled: candidate.source == Source::Bundled,
                });
                candidates.insert(id, candidate);
            }
        }
        *lock(&self.candidates) = candidates;
        let running = kikita_game::running::run_state(&*self.platform, client, &game).blocks();
        self.out.send(Event::Checked {
            path: at.path,
            rows,
            network,
            problem,
            running,
        });
    }

    fn wait(&self, at: &Installation, stop: &AtomicBool) {
        let Some(client) = client_of(at.client) else {
            return;
        };
        let closed = kikita_game::running::wait_until_closed(
            &*self.platform,
            client,
            Path::new(&at.path),
            stop,
            Duration::from_millis(500),
        );
        if closed {
            self.out.send(Event::GameClosed);
        }
    }

    fn save_queue(&self, path: &str, ids: &[&'static str]) {
        if self.gone.load(Ordering::SeqCst) {
            return;
        }
        let file = self.data.join(QUEUE);
        if ids.is_empty() {
            let _ = fs::remove_file(file);
            return;
        }
        let data = json!({"path": path, "ids": ids}).to_string();
        if let Err(e) = FsOps::default().write_atomic(&file, data.as_bytes()) {
            self.out.log(format!("queue: {e}"));
        }
    }

    /// Не хватает ли места уже до начала; `Some(сколько МБ)`.
    fn missing_space(&self, game: &Path, items: &[Item]) -> Option<usize> {
        let candidates = lock(&self.candidates);
        let total: u64 = items
            .iter()
            .filter_map(|i| candidates.get(i.id)?.size)
            .sum();
        /* загрузка и распакованная копия */
        let need = total.saturating_mul(2);
        [game, &self.data]
            .iter()
            .filter_map(|dir| self.platform.free_space(dir).ok())
            .find(|free| *free < need)
            .map(|free| (need - free).div_ceil(1_000_000) as usize)
    }

    fn install(&self, plan: &Plan, cancel: &Cancel, flag: &AtomicBool) {
        let run = plan.run;
        let Some(client) = client_of(plan.installation.client) else {
            return;
        };
        let game = PathBuf::from(&plan.installation.path);
        if let Some(missing_mb) = self.missing_space(&game, &plan.items) {
            self.out.run(
                run,
                RunEvent::Refused {
                    case: Case::C10,
                    missing_mb,
                },
            );
            return;
        }
        let path = plan.installation.path.as_str();
        /* аддоны и наборы речи — один общий ход */
        let total = {
            let candidates = lock(&self.candidates);
            plan.items
                .iter()
                .filter_map(|i| candidates.get(i.id)?.size)
                .sum::<u64>()
                + plan.items.iter().filter_map(|i| i.model).sum::<u64>()
        };
        let mut received = 0;
        for (n, item) in plan.items.iter().enumerate() {
            let rest = &plan.items[n..];
            self.save_queue(path, &rest.iter().map(|i| i.id).collect::<Vec<_>>());
            self.out.run(run, RunEvent::Start(item.id));
            let result = self.one(
                run,
                client,
                &game,
                item,
                cancel,
                flag,
                &mut (received, total),
            );
            match result {
                Ok(size) => received += size,
                Err(Failure::Stopped) => {
                    /* при закрытии очередь остаётся для следующего запуска, после отмены — нет */
                    let cancelled = matches!(cancel.check(), Err(NetError::Cancelled));
                    if cancelled || !self.closing.load(Ordering::SeqCst) {
                        self.save_queue(path, &[]);
                    }
                    return;
                }
                Err(Failure::GameOpen) => {
                    let rest = rest.iter().map(|i| i.id).collect();
                    self.out.run(run, RunEvent::Waiting { rest });
                    return;
                }
                Err(Failure::Case(case, detail)) => {
                    self.out.run(
                        run,
                        RunEvent::Failed {
                            id: item.id,
                            case,
                            detail: Some(Msg::with("raw", [Arg::Text(detail)])),
                        },
                    );
                }
            }
        }
        self.save_queue(path, &[]);
        self.out.run(run, RunEvent::Finished);
    }

    /// Один аддон. `sums` — получено раньше и всего по очереди.
    #[allow(clippy::too_many_arguments)]
    fn one(
        &self,
        run: u32,
        client: &'static Client,
        game: &Path,
        item: &Item,
        cancel: &Cancel,
        flag: &AtomicBool,
        sums: &mut (u64, u64),
    ) -> Result<u64, Failure> {
        let id = item.id;
        let missing = || Failure::Case(Case::O8, format!("нет сборки для {id}"));
        let addon = self
            .catalog
            .iter()
            .find(|a| {
                id_of(&a.folder) == Some(id)
                    && (!a.bundled_only || self.bundle(&a.folder).is_some())
            })
            .ok_or_else(missing)?;
        let spec = spec(addon, client).ok_or_else(missing)?;
        let candidate = lock(&self.candidates)
            .get(id)
            .cloned()
            .ok_or_else(missing)?;
        let archive = self
            .data
            .join(DOWNLOADS)
            .join(format!("{}-{}.zip", addon.folder, candidate.version));

        let stage = |stage| self.out.run(run, RunEvent::Stage { id, stage });
        stage(Stage::Download);
        let started = Instant::now();
        let (received, total) = *sums;
        let mut attempt = 1;
        let mut done = 0;
        let mut report = |p: &progress::Progress| {
            if let progress::Phase::Retrying { attempt: now, .. } = p.phase
                && now != attempt
            {
                attempt = now;
                self.out.run(run, RunEvent::Retry(id));
            }
            done = p.done;
            let own = view(p, started.elapsed());
            let overall = overall(own, received + p.done, total);
            self.out.run(
                run,
                RunEvent::Progress {
                    own: Some(own),
                    overall,
                },
            );
        };
        match &candidate.source {
            Source::Remote(url) => {
                /* отмена доступна с первого мгновения загрузки */
                report(&progress::Progress {
                    total: candidate.size,
                    ..Default::default()
                });
                let request = Download {
                    sources: vec![url.clone()],
                    dest: archive.clone(),
                    sha256: candidate.sha256.clone(),
                    size: candidate.size,
                    max_size: MAX_BUILD,
                };
                download::download(&self.net, &request, cancel, &mut report).map_err(stopped)?;
            }
            Source::Bundled => {
                let bundle = self.bundle(&addon.folder).ok_or_else(missing)?;
                let fs_ops = FsOps::default();
                fs::create_dir_all(self.data.join(DOWNLOADS))
                    .and_then(|()| fs_ops.write_atomic(&archive, bundle.archive))
                    .map_err(|e| Failure::Case(Case::C11, e.to_string()))?;
                done = bundle.archive.len() as u64;
            }
        }
        if cancel.check().is_err() {
            return Err(Failure::Stopped);
        }
        stage(Stage::Verify);
        stage(Stage::Replace);
        let installed = self
            .installer(client)
            .install(
                kikita_game::Request {
                    game,
                    addon: &spec,
                    archive: &archive,
                    sha256: &candidate.sha256,
                    version: &candidate.version,
                },
                flag,
            )
            .map_err(|e| match e {
                GameError::Cancelled => Failure::Stopped,
                GameError::GameRunning { .. } => Failure::GameOpen,
                e => Failure::Case(from_game(&e), e.to_string()),
            })?;
        if let Err(e) = fs::remove_file(&archive)
            && e.kind() != io::ErrorKind::NotFound
        {
            self.out.log(format!("{}: {e}", archive.display()));
        }
        /* прежнюю папку игра загрузила бы вместе с новой */
        retire::retire(client, game, id).map_err(|e| {
            let busy = GameError::Busy {
                path: game.to_path_buf(),
            };
            Failure::Case(from_game(&busy), e.to_string())
        })?;
        if !installed.damaged.is_empty() {
            for file in &installed.damaged {
                self.out.log(file.display().to_string());
            }
            self.out.run(
                run,
                RunEvent::Warning {
                    id,
                    case: Case::U19,
                },
            );
        }
        let mut size = candidate.size.unwrap_or(done);
        /* модуль без набора речи не готов: скачиваем той же кнопкой */
        if let Some(engine) = self.engine(id) {
            stage(Stage::Module);
            let started = Instant::now();
            let before = sums.0 + size;
            let mut loaded = 0;
            engine
                .ensure_model(cancel, &mut |p| {
                    if loaded == 0 {
                        stage(Stage::Model);
                    }
                    loaded = p.done;
                    let own = view(p, started.elapsed());
                    let overall = overall(own, before + p.done, total);
                    self.out.run(
                        run,
                        RunEvent::Progress {
                            own: Some(own),
                            overall,
                        },
                    );
                })
                .map_err(stopped)?;
            size += loaded;
        }
        self.out.run(
            run,
            RunEvent::Done {
                id,
                replaced: installed.previous.is_some_and(|p| p != candidate.version),
                version: candidate.version,
            },
        );
        Ok(size)
    }
}

fn stopped(e: NetError) -> Failure {
    match e {
        NetError::Cancelled | NetError::Suspended => Failure::Stopped,
        e => Failure::Case(from_net(&e, true), e.to_string()),
    }
}

enum Failure {
    /// Отменено или программа закрывается.
    Stopped,
    GameOpen,
    Case(Case, String),
}

fn view(p: &progress::Progress, elapsed: Duration) -> View {
    let waiting = p.phase == progress::Phase::Waiting && elapsed >= Duration::from_secs(5);
    View {
        percent: p.percent(),
        done: p.done,
        total: p.total,
        speed: p.speed.map(|s| s as f64).filter(|_| !waiting),
        eta: p.eta.map(|d| Eta::from_seconds(d.as_secs_f64())),
        waiting,
        retry: match p.phase {
            progress::Phase::Retrying { attempt, .. } => u8::try_from(attempt).ok(),
            _ => None,
        },
        quiet: elapsed < Duration::from_secs(1),
    }
}

/// Ход всей очереди по ходу текущего файла.
fn overall(own: View, done: u64, total: u64) -> View {
    let total = (total > 0).then_some(total);
    View {
        percent: total.map(|t| (done.min(t) * 100 / t) as u8),
        done,
        total,
        eta: total
            .zip(own.speed)
            .filter(|(_, speed)| *speed > 0.0 && own.eta.is_some())
            .map(|(t, speed)| Eta::from_seconds(t.saturating_sub(done) as f64 / speed)),
        retry: None,
        ..own
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_program;
