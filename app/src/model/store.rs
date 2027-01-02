//! Состояние и действия. Пароль сюда не передаётся: только признак «поле заполнено».
//! Таймеры не запускаются здесь: хост забирает их через `take_timers` и возвращает в `fire`.

use std::collections::{BTreeSet, HashMap};

use super::autostart::Autostart;
use super::cases::{Case, CaseAction, Spec};
use super::data::{self, Catalog, Client, Installation, Panel, msg};
use super::env::Event as Outside;
use super::env::{
    AddonRow, Command, Environment, Item, ModuleState, Plan, Reasons, RunEvent, Target,
};
use super::i18n::{Arg, Msg};
use super::progress::View;
use super::speech::ModelUpdate;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Level {
    #[default]
    Info,
    Ok,
    Warn,
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Network {
    Ok,
    Offline,
    Limit,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Install,
    Update,
    Repair,
    Current,
    Unavailable,
}

impl Action {
    pub fn actionable(self) -> bool {
        matches!(self, Action::Install | Action::Update | Action::Repair)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    Queued,
    Download,
    Sha,
    Verify,
    Backup,
    Replace,
    Module,
    Model,
    ModelCheck,
    Rollback,
    Done,
    Error,
}

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Stage::Queued => "stage.queued",
            Stage::Download => "stage.download",
            Stage::Sha => "stage.verify",
            Stage::Verify => "stage.verify",
            Stage::Backup => "stage.backup",
            Stage::Replace => "stage.replace",
            Stage::Module => "stage.module",
            Stage::Model => "stage.model",
            Stage::ModelCheck => "stage.model-check",
            Stage::Rollback => "stage.rollback",
            Stage::Done => "stage.done",
            Stage::Error => "stage.error",
        }
    }

    /// Подпись без многоточия для строки списка.
    pub fn short(self) -> &'static str {
        match self {
            Stage::Download => "stage.download.short",
            other => other.label(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum JobStatus {
    Queued,
    Running,
    Done,
    Error,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub repair: bool,
    pub stage: Stage,
    /// Известен только во время загрузки с известным размером.
    pub percent: Option<u8>,
    pub status: JobStatus,
    pub error: Option<Case>,
    /// Технический текст для «Подробностей» и журнала.
    pub detail: Option<Msg>,
    pub failed_stage: Option<Stage>,
}

pub struct Addon {
    pub id: &'static str,
    pub installed: Option<String>,
    pub action: Action,
    pub bundled: bool,
    pub note: &'static str,
    pub selected: bool,
    /// Обновляется только модель речи.
    pub model_only: bool,
    pub job: Option<Job>,
    pub info: &'static data::AddonInfo,
    /// Сборка, которую можно поставить.
    pub target: Option<Target>,
    pub broken: bool,
    pub blocked: Option<&'static str>,
    /// Эта сборка программы такой продукт не ставит.
    pub excluded: bool,
    /// Почему отозвана установленная версия.
    pub revoked: Option<Reasons>,
}

impl Addon {
    /// Версия доступной сборки; без неё — известная программе.
    pub fn version(&self) -> &str {
        self.target
            .as_ref()
            .map_or(self.info.version, |t| t.version.as_str())
    }

    pub fn running(&self) -> bool {
        self.job
            .as_ref()
            .is_some_and(|j| matches!(j.status, JobStatus::Queued | JobStatus::Running))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Busy {
    Checking,
    Installing,
}

#[derive(Clone, Debug)]
pub struct Entry {
    /// Секунды от начала суток по местному времени.
    pub time: u32,
    pub level: Level,
    pub text: Msg,
}

pub struct Game {
    /// ID клиента выбранной установки.
    pub client: &'static Client,
    pub path: String,
    pub valid: bool,
    pub error: &'static str,
    pub running: bool,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Queue {
    pub total: usize,
    pub done: usize,
    pub failed: usize,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Counts {
    pub install: usize,
    pub update: usize,
    pub repair: usize,
    pub current: usize,
    pub unavailable: usize,
    pub selected: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Can {
    Check,
    SetGame,
    Install,
    StartModule(&'static str),
    StopModule(&'static str),
    DeleteProfile,
    LaunchGame,
    SaveProfile,
    Speech(&'static str),
    Play,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    /// Забрать события внешнего мира.
    Poll(u32),
}

#[derive(Clone, Copy, Debug)]
pub struct Timer {
    pub ms: u64,
    pub epoch: u32,
    pub event: Event,
}

#[derive(Debug, PartialEq)]
pub struct FieldError {
    /// `folder`, `server`, `account`, `password` или пусто — общая ошибка.
    pub field: &'static str,
    pub text: &'static str,
}

struct Install {
    id: u32,
    /// Аддон, который устанавливается сейчас.
    current: usize,
    results: Vec<Msg>,
    /// Идущая загрузка: пока она есть, установку можно отменить.
    own: Option<View>,
    overall: View,
}

/// Случай, о котором программа сейчас сообщает.
#[derive(Clone, Debug, PartialEq)]
pub struct Incident {
    pub case: Case,
    pub args: Vec<Arg>,
}

/// Общий ход «Обновить всё».
#[allow(dead_code)] // модель готова, на экране общий ход ещё не показан
pub struct Overall {
    pub index: usize,
    pub total: usize,
    pub view: View,
}

/// Версия, которую не удалось прочитать.
pub const UNKNOWN: &str = "?";
fn version(v: &str) -> Option<[u32; 3]> {
    let mut it = v.split('.').map(|p| p.parse().ok());
    let out = [it.next()??, it.next()??, it.next()??];
    it.next().is_none().then_some(out)
}

pub mod login;
pub mod module;
mod program;
pub use program::{Program, ProgramPhase};
mod removal;
pub use removal::{Phase, Removal};

pub struct Store {
    pub catalog: &'static Catalog,
    pub epoch: u32,
    pub game: Game,
    pub installations: Vec<Installation>,
    pub checked_at: Option<u32>,
    pub checked: bool,
    pub network: Network,
    /// Аддоны каталога, подходящие выбранной игре.
    pub addons: Vec<Addon>,
    pub busy: Option<Busy>,
    pub queue: Queue,
    pub modules: Vec<module::Module>,
    /// Что остановлено ради обновления и будет включено снова.
    restart: BTreeSet<&'static str>,
    /// Запуск вместе с системой; `None` — здесь не поддерживается.
    pub autostart: Option<Autostart>,
    /// Новая помеха модуля: показать у часов, если окна не видно.
    pub alert: Option<Msg>,
    pub login: login::Login,
    pub journal: Vec<Entry>,
    /// Номер последней записи за всё время: растёт и после обрезки журнала.
    pub journal_seq: u64,
    pub status: (Level, Vec<Msg>),
    /// Что показать уведомлением после таймера.
    pub notice: Option<(Msg, Level)>,
    pub incident: Option<Incident>,
    /// Установка ждёт закрытия игры или остановки Voice.
    pub pending: Option<Vec<&'static str>>,
    /// Идёт поиск игры.
    pub searching: bool,
    pub found: Vec<Installation>,
    /// Что не получилось в прошлый раз: для «Повторить».
    failed: Vec<&'static str>,
    pub(super) env: Box<dyn Environment>,
    install: Option<Install>,
    run_generation: u32,
    timers: Vec<Timer>,
    clock: fn() -> u32,
    /// Назначенный опрос: номер и срок.
    poll: (u32, Option<u64>),
    draining: bool,
    /// Продолжить после проверки.
    resume_ids: Vec<&'static str>,
    resume_at: String,
    /// Сколько начатых поисков ещё не закончилось.
    searches: u32,
    /// Свои имена игр по пути.
    names: HashMap<String, String>,
    /// Обновления по играм, известные без сети: с последней проверки.
    updates: HashMap<String, usize>,
    /// Убранные из списка: поиск их не возвращает.
    removed: Vec<String>,
    /// Окружению поручено ждать запуска игры.
    watching: bool,
    /// Открыто окно удаления.
    pub removal: Option<Removal>,
    removal_seq: u32,
    /// Обновление самой программы; `None` — предлагать нечего.
    pub program: Option<Program>,
    /// Что поставить, если программа обновиться не смогла.
    after_program: Vec<&'static str>,
}

impl Store {
    pub fn new(
        mut env: Box<dyn Environment>,
        catalog: &'static Catalog,
        clock: fn() -> u32,
    ) -> Self {
        let launch = env.launch();
        let client = launch
            .selected
            .as_ref()
            .and_then(|i| catalog.client(i.client))
            .unwrap_or(&catalog.clients[0]);
        let mut s = Store {
            catalog,
            epoch: 0,
            game: Game {
                client,
                path: String::new(),
                valid: false,
                error: "",
                running: launch.running,
            },
            installations: launch.games,
            checked_at: None,
            checked: false,
            network: launch.network.unwrap_or(Network::Ok),
            addons: Vec::new(),
            busy: None,
            queue: Queue::default(),
            modules: Store::modules_of(catalog, &launch.with_app),
            restart: BTreeSet::new(),
            autostart: launch.autostart,
            alert: None,
            login: login::Login::default(),
            journal: Vec::new(),
            journal_seq: 0,
            status: (Level::Info, Vec::new()),
            notice: None,
            incident: launch.incident.map(|case| Incident {
                case,
                args: Vec::new(),
            }),
            pending: None,
            searching: false,
            found: Vec::new(),
            failed: Vec::new(),
            env,
            install: None,
            run_generation: 0,
            timers: Vec::new(),
            clock,
            poll: (0, None),
            draining: false,
            resume_ids: launch.resume,
            resume_at: launch.resume_at,
            searches: 0,
            names: launch.names.into_iter().collect(),
            updates: HashMap::new(),
            removed: Vec::new(),
            watching: false,
            removal: None,
            removal_seq: 0,
            program: None,
            after_program: Vec::new(),
        };
        if let Some(dir) = launch.migrate {
            s.login_migrate(dir);
        }
        for m in &mut s.modules {
            m.speech.update = match launch.model_update {
                Some(false) => ModelUpdate::Available,
                Some(true) => ModelUpdate::NeedsProgram,
                None => ModelUpdate::None,
            };
        }
        match launch.selected {
            Some(install) => {
                s.use_installation(&install);
                s.drain(0);
                if let Some(case) = launch.selected_error {
                    s.game.valid = false;
                    s.game.error = case.key();
                }
                s.checked = s.game.valid && launch.checked;
                s.checked_at = s.checked.then(|| (s.clock)());
                s.refresh_rows();
                if s.checked {
                    let level = if s.network == Network::Ok {
                        Level::Info
                    } else {
                        Level::Warn
                    };
                    let text = s.check_message();
                    s.say_lines(level, text);
                }
            }
            None => {
                s.list_addons();
                s.refresh_rows();
                s.say(Level::Info, msg::PICK_FOLDER);
            }
        }
        s.drain(0);
        s
    }

    /// Сообщение с названием клиента: тексты подставляют его вместо `{0}`.
    pub fn msg(&self, key: &'static str) -> Msg {
        Msg::with(key, [Arg::from(self.game.client.short)])
    }

    pub fn case_msg(&self, case: Case, args: &[Arg]) -> Msg {
        let mut all = vec![Arg::from(self.game.client.short)];
        all.extend_from_slice(args);
        Msg::with(case.key(), all)
    }

    fn list_addons(&mut self) {
        let client = self.game.client.id;
        self.addons = self
            .catalog
            .addons
            .iter()
            .filter(|info| info.clients.contains(&client))
            .map(|info| Addon {
                id: info.id,
                installed: None,
                action: Action::Install,
                bundled: false,
                note: "",
                selected: false,
                model_only: false,
                job: None,
                info,
                target: None,
                broken: false,
                blocked: None,
                excluded: false,
                revoked: None,
            })
            .collect();
    }

    /// Всё, что принадлежит выбранной установке.
    fn use_installation(&mut self, install: &Installation) {
        if let Some(client) = self.catalog.client(install.client) {
            self.game.client = client;
        }
        if !self.game.path.is_empty() && self.game.path != install.path {
            self.login.notes.push(login::Note::GameChanged);
        }
        self.game.path.clone_from(&install.path);
        self.game.valid = true;
        self.game.error = "";
        if !self.installations.contains(install) {
            self.installations.push(install.clone());
        }
        self.list_addons();
        /* профиль входа привязан к установке */
        self.login_reset();
        self.env.send(Command::Local(install.clone()));
        self.refresh_login();
    }

    fn installation(&self) -> Installation {
        Installation {
            path: self.game.path.clone(),
            client: self.game.client.id,
        }
    }

    fn apply(&mut self, rows: Vec<AddonRow>) {
        for row in rows {
            if let Some(i) = self.index(row.id) {
                let a = &mut self.addons[i];
                a.installed = row.installed;
                a.broken = row.broken;
                a.excluded = row.excluded;
                a.revoked = row.revoked;
                /* ответ без сети не стирает уже известную сборку */
                if row.target.is_some() || row.blocked.is_some() {
                    a.target = row.target;
                    a.blocked = row.blocked;
                }
            }
        }
        self.refresh_rows();
    }

    fn outdated(&self, panel: Panel) -> bool {
        self.addons
            .iter()
            .find(|a| a.info.panel == panel)
            .is_none_or(|a| a.installed.as_deref() != Some(a.version()))
    }

    pub fn folder_choices(&self) -> Vec<(String, &'static str, bool)> {
        self.env.folder_choices()
    }

    pub fn take_timers(&mut self) -> Vec<Timer> {
        std::mem::take(&mut self.timers)
    }

    pub(super) fn later(&mut self, ms: u64, event: Event) {
        self.timers.push(Timer {
            ms,
            epoch: self.epoch,
            event,
        });
    }

    pub fn fire(&mut self, epoch: u32, event: Event) {
        if epoch != self.epoch {
            return;
        }
        let Event::Poll(number) = event;
        if number != self.poll.0 {
            return;
        }
        let passed = self.poll.1.take().unwrap_or(0);
        self.drain(passed);
    }

    /// Разобрать пришедшие события и назначить следующий опрос.
    fn drain(&mut self, mut passed: u64) {
        if self.draining {
            return;
        }
        self.draining = true;
        loop {
            let events = self.env.poll(passed);
            passed = 0;
            if events.is_empty() {
                break;
            }
            for event in events {
                self.receive_event(event);
            }
        }
        self.draining = false;
        self.sync_watch();
        if let Some(ms) = self.env.next_due()
            && self.poll.1.is_none_or(|planned| ms < planned)
        {
            self.poll = (self.poll.0 + 1, Some(ms));
            self.later(ms, Event::Poll(self.poll.0));
        }
    }

    /// Пока на экране «Не нашёл игру», окружение ждёт её запуска.
    fn sync_watch(&mut self) {
        let want = !self.game.valid && self.busy.is_none() && self.removal.is_none();
        if want != self.watching {
            self.watching = want;
            self.env.send(Command::WatchGames(want));
        }
    }

    /// Событие пришло само: модуль сообщил из своего потока.
    pub fn wake(&mut self) {
        self.drain(0);
    }

    #[cfg(test)]
    pub fn drain_for_test(&mut self) {
        self.drain(0);
    }

    /// Программа закрывается.
    pub fn shutdown(&mut self) {
        self.env.shutdown();
    }

    fn receive_event(&mut self, event: Outside) {
        match event {
            Outside::Found(found) => {
                if self.removed.contains(&found.path) {
                    return;
                }
                if !self.installations.contains(&found) {
                    self.installations.push(found.clone());
                }
                if self.searching && !self.found.contains(&found) {
                    self.found.push(found);
                }
            }
            Outside::SearchDone => {
                /* конец прежнего поиска не завершает новый */
                self.searches = self.searches.saturating_sub(1);
                if self.searches > 0 {
                    return;
                }
                if !std::mem::take(&mut self.searching) {
                    return;
                }
                match self.found.len() {
                    0 => self.say(Level::Info, msg::PICK_FOLDER),
                    1 => {
                        let path = self.found[0].path.clone();
                        let _ = self.set_game(&path);
                    }
                    _ => self.say(Level::Info, "log.several"),
                }
            }
            Outside::Selected(install) => self.selected(&install),
            Outside::Several(found) => {
                self.busy = None;
                self.game.valid = false;
                self.game.error = "";
                self.list_addons();
                self.refresh_rows();
                self.found = found;
                self.say(Level::Info, "log.several");
            }
            Outside::Rejected { path, case } => self.rejected(path, case),
            Outside::Local { path, rows } => {
                if path == self.game.path {
                    self.apply(rows);
                    self.start_with_app(false);
                }
            }
            Outside::Checked {
                path,
                rows,
                network,
                problem,
                running,
            } => {
                if path != self.game.path {
                    return;
                }
                if self.busy == Some(Busy::Checking) {
                    self.busy = None;
                }
                self.network = network;
                /* ответ проверки мог устареть: закрытие подтвердит опрос */
                self.game.running |= running;
                if self.game.running {
                    let at = self.installation();
                    self.env.send(Command::Probe(at));
                }
                self.checked = true;
                self.checked_at = Some((self.clock)());
                self.apply(rows);
                self.remember_updates();
                self.start_with_app(true);
                self.refresh_login();
                self.warn_revoked();
                let text = self.check_message();
                let level = if self.network == Network::Ok {
                    Level::Ok
                } else {
                    Level::Warn
                };
                self.say_lines(level, text);
                if let Some(case) = problem {
                    self.report(case);
                }
                /* прерванная установка продолжается только в той же игре */
                let ids = std::mem::take(&mut self.resume_ids);
                if !ids.is_empty() && path == self.resume_at {
                    let _ = self.install(&ids);
                }
                /* после перезапуска очередь пуста: только вернуть модули */
                if self.busy.is_none() && self.pending.is_none() {
                    self.restart_modules();
                }
                /* игра могла закрыться, пока шла проверка: событие уже прошло */
                if self.pending.is_some() && self.game.running {
                    let at = self.installation();
                    self.env.send(Command::WaitGame(at));
                } else {
                    self.resume();
                }
            }
            Outside::Recovered(case) => self.report(case),
            Outside::GameClosed => {
                self.game.running = false;
                self.say(Level::Info, "log.game-closed");
                self.resume();
            }
            Outside::Running { path, running } => {
                if path != self.game.path {
                    return;
                }
                let was = std::mem::replace(&mut self.game.running, running);
                if was && !running && self.pending.is_some() {
                    self.say(Level::Info, "log.game-closed");
                    self.resume();
                }
            }
            Outside::PlayFailed { path, reason } => {
                if path == self.game.path {
                    self.game.running = false;
                    self.report_with(Case::G1, vec![reason]);
                }
            }
            Outside::Detected(found) => {
                if !self.game.valid && self.busy.is_none() {
                    self.watching = false;
                    let _ = self.set_game(&found.path);
                }
            }
            Outside::Browsed(path) => {
                let _ = self.set_game(&path);
            }
            Outside::Log(line) => self.log(Level::Info, Msg::with("raw", [Arg::Text(line)])),
            Outside::Run { run, event } => {
                if self.install.as_ref().is_some_and(|r| r.id == run) {
                    self.run_event(event);
                }
            }
            Outside::Crashed => self.crashed(),
            Outside::SideCrashed => self.side_crashed(),
            Outside::Program(event) => self.program_event(event),
            Outside::Module { id, event } => self.module_event(id, event),
            Outside::Autostart(value) => self.autostart = value,
            Outside::Login(reply) => self.login_reply(reply),
            Outside::Removal { seq, event } => {
                if seq == self.removal_seq {
                    self.removal_event(event);
                }
            }
        }
    }

    fn selected(&mut self, install: &Installation) {
        self.busy = None;
        self.searching = false;
        let p = install.path.as_str();
        if p != self.game.path || !self.game.valid {
            self.use_installation(install);
        }
        self.refresh_rows();
        self.log(Level::Info, Msg::with("log.folder", [Arg::from(p)]));
        /* сообщение о самом запуске (настройки, восстановление) первая проверка не стирает */
        let startup = self.incident.take().filter(|i| {
            self.checked_at.is_none() && i.case.spec() == Spec::Shown(CaseAction::Journal)
        });
        self.run_check();
        if self.incident.is_none() {
            self.incident = startup;
        }
    }

    fn rejected(&mut self, path: String, case: Case) {
        /* прошлая папка пропала: ищем игру сами */
        let lost = self.game.valid
            && path == self.game.path
            && matches!(case, Case::Z4 | Case::Z5 | Case::Z6);
        self.busy = None;
        self.cancel_wait();
        self.game.path = path;
        self.game.valid = false;
        /* «не та папка» объясняется общим текстом, остальное — своим случаем */
        self.game.error = if case == Case::Z4 {
            msg::INVALID_GAME
        } else {
            case.key()
        };
        self.checked = false;
        self.login_reset();
        self.list_addons();
        self.refresh_rows();
        let error = self.game.error;
        self.say(Level::Error, error);
        if lost {
            self.searching = true;
            self.found.clear();
            self.say(Level::Info, "log.searching");
            self.search();
        }
    }

    fn search(&mut self) {
        self.searches += 1;
        self.env.send(Command::Search);
    }

    /// Поиск или ожидание игры упали: идущая установка тут ни при чём.
    fn side_crashed(&mut self) {
        let searching = std::mem::take(&mut self.searching);
        self.searches = 0;
        if self
            .removal
            .as_ref()
            .is_some_and(|r| r.phase == Phase::Running)
        {
            self.removal = None;
        }
        if searching && !self.game.valid {
            self.say(Level::Info, msg::PICK_FOLDER);
        }
        if self.busy == Some(Busy::Installing) {
            self.log(Level::Warn, self.case_msg(Case::U20, &[]));
        } else {
            self.report(Case::U20);
        }
    }

    fn crashed(&mut self) {
        self.busy = None;
        self.searching = false;
        self.searches = 0;
        if let Some(run) = self.install.take() {
            let failed: Vec<_> = (0..self.addons.len())
                .filter(|&i| self.addons[i].running() || i == run.current)
                .collect();
            for i in failed {
                let id = self.addons[i].id;
                if let Some(job) = self.addons[i].job.as_mut()
                    && job.status != JobStatus::Done
                {
                    job.status = JobStatus::Error;
                    job.stage = Stage::Error;
                    job.error = Some(Case::U20);
                    self.failed.push(id);
                    self.queue.failed += 1;
                }
            }
        }
        self.report(Case::U20);
        self.restart_modules();
    }

    fn log(&mut self, level: Level, text: impl Into<Msg>) {
        self.journal.push(Entry {
            time: (self.clock)(),
            level,
            text: text.into(),
        });
        self.journal_seq += 1;
        if self.journal.len() > 200 {
            self.journal.remove(0);
        }
    }

    pub(super) fn say(&mut self, level: Level, text: impl Into<Msg>) {
        let mut text = text.into();
        if text.args.is_empty() {
            text.args.push(Arg::from(self.game.client.short));
        }
        self.say_lines(level, vec![text]);
    }

    /// Сообщение из нескольких строк: в журнале — по записи на строку.
    fn say_lines(&mut self, level: Level, lines: Vec<Msg>) {
        for line in &lines {
            self.log(level, line.clone());
        }
        self.status = (level, lines);
    }

    pub(super) fn deny(&mut self, reason: &'static str) -> Result<(), &'static str> {
        self.say(Level::Warn, reason);
        Err(reason)
    }

    /// Предупреждение от оболочки окна — только в журнал.
    pub fn warn(&mut self, key: &'static str) {
        self.log(Level::Warn, key);
    }

    pub(super) fn offline(&self) -> bool {
        self.network == Network::Offline
    }

    pub fn index(&self, id: &str) -> Option<usize> {
        self.addons.iter().position(|a| a.id == id)
    }

    pub(super) fn refresh_rows(&mut self) {
        let note = match self.network {
            Network::Offline => msg::OFFLINE,
            Network::Limit => msg::LIMIT,
            Network::Ok => "",
        };
        let speech: Vec<_> = self
            .modules
            .iter()
            .map(|m| (m.id, m.speech.ready(), m.speech.update))
            .collect();
        for a in &mut self.addons {
            let panel = a.info.panel;
            let module = panel != Panel::None;
            let target = a.target.as_ref().map(|t| (t.version.clone(), t.bundled));
            a.bundled = target.as_ref().is_some_and(|t| t.1);
            a.note = if module { "" } else { note };
            let (speech_ready, update) = speech
                .iter()
                .find(|s| s.0 == a.id)
                .map_or((true, false), |s| (s.1, s.2 == ModelUpdate::Available));
            let ready = match panel {
                Panel::Background => speech_ready,
                Panel::Login | Panel::None => true,
            };
            let target = target.map(|t| t.0);
            a.action = match (&a.installed, &target) {
                (None, Some(_)) => Action::Install,
                (None, None) => Action::Unavailable,
                (Some(v), _) => match (version(v), &target) {
                    /* неполную установку чинит та же или более новая сборка */
                    (have, Some(t)) if a.broken && have <= version(t) => Action::Repair,
                    (None, _) => {
                        a.note = msg::UNKNOWN_VERSION;
                        Action::Unavailable
                    }
                    (have, Some(t)) if have < version(t) => Action::Update,
                    (_, Some(t)) if v == t && module && !ready => Action::Repair,
                    /* та же или более новая: не понижаем */
                    _ => Action::Current,
                },
            };
            if a.action.actionable()
                && let Some(reason) = a.blocked
            {
                a.action = Action::Unavailable;
                a.note = reason;
            }
            if a.excluded {
                a.action = Action::Unavailable;
                a.note = "note.not-in-build";
            }
            /* новая модель — это обновление Voice: кнопки и счётчики общие */
            a.model_only = update && a.action == Action::Current;
            if a.model_only {
                a.action = Action::Update;
            }
            if !a.action.actionable() {
                a.selected = false;
            }
        }
    }

    fn check_message(&self) -> Vec<Msg> {
        let mut lines = vec![self.msg(msg::CHECKED)];
        for a in &self.addons {
            if !a.note.is_empty() {
                lines.push(Msg::with(
                    "log.note",
                    [Arg::from(a.info.name), Arg::Key(a.note)],
                ));
            }
        }
        lines
    }

    /* ---------- Причины блокировки ---------- */
    pub fn can(&self, what: Can) -> Result<(), &'static str> {
        let login_active = self.login.launching();
        let yes = Ok(());
        let installing = self.busy == Some(Busy::Installing);
        /* перезапуск не должен застать другое дело на середине */
        if self.program_busy()
            && matches!(
                what,
                Can::Install | Can::SetGame | Can::Check | Can::DeleteProfile
            )
        {
            return Err("program.wait");
        }
        match what {
            /* проверка запуску не мешает: ждать нужно только замену файлов */
            Can::Play => {
                return if !self.game.valid {
                    Err(msg::INVALID_GAME)
                } else if login_active {
                    Err("err.login-running")
                } else if installing {
                    Err("err.play-installing")
                } else {
                    yes
                };
            }
            Can::SetGame if installing => return Err("err.switch-installing"),
            /* список удаляемого составлен для выбранной игры */
            Can::SetGame if self.removal.is_some() => return Err(msg::BUSY),
            _ => {}
        }
        if matches!(
            what,
            Can::StartModule(_) | Can::StopModule(_) | Can::Speech(_)
        ) {
            return self.module_can(what);
        }
        /* проверку можно бросить: её поздний ответ относится к другой папке */
        if self.busy.is_some() && what != Can::SetGame {
            return Err(msg::BUSY);
        }
        let game_error = if self.game.error.is_empty() {
            msg::INVALID_GAME
        } else {
            self.game.error
        };
        match what {
            Can::SetGame => {
                return if login_active {
                    Err("err.login-running")
                } else {
                    yes
                };
            }
            Can::Check => {
                return if !self.game.valid {
                    Err(game_error)
                } else if login_active {
                    Err("err.login-running")
                } else {
                    yes
                };
            }
            Can::Install => {
                return if !self.game.valid {
                    Err(game_error)
                } else if self.speech_downloading() {
                    Err("speech.busy")
                } else if login_active {
                    Err("err.login-running")
                } else if self.switching() {
                    Err(msg::STOP_VOICE)
                } else {
                    yes
                };
            }
            _ => {}
        }
        /* Advanced Login */
        if self.login.busy() {
            return Err(msg::BUSY);
        }
        if !self.game.valid {
            return Err(msg::INVALID_GAME);
        }
        if what == Can::DeleteProfile {
            let damaged = self.login.error == Some(kikita_login::ErrorCode::ProfileDamaged);
            return if self.login.profile.is_some() || damaged {
                yes
            } else {
                Err(msg::PROFILE_NOT_FOUND)
            };
        }
        if !self.login_installed() {
            return Err("login.install-first");
        }
        if self.outdated(Panel::Login) {
            return Err("err.login-outdated");
        }
        match what {
            Can::LaunchGame if self.game.running => Err(msg::CLOSE_BEFORE_LAUNCH),
            Can::LaunchGame if self.login.profile.is_none() => Err(msg::NEED_PROFILE),
            Can::LaunchGame if !self.login_configured() => Err(msg::NEED_PASSWORD),
            _ => yes,
        }
    }

    pub(super) fn check_can(&mut self, what: Can) -> Result<(), &'static str> {
        match self.can(what) {
            Ok(()) => Ok(()),
            Err(reason) => self.deny(reason),
        }
    }

    /* ---------- Папка и проверка ---------- */
    fn run_check(&mut self) {
        self.busy = Some(Busy::Checking);
        self.incident = None;
        /* «Повторить» после проверки не ставит неудавшееся в прежней папке */
        self.failed.clear();
        for a in &mut self.addons {
            a.job = None;
        }
        self.say(Level::Info, msg::CHECKING);
        let at = self.installation();
        self.env.send(Command::Check(at));
        self.drain(0);
    }

    pub fn check(&mut self) -> Result<(), &'static str> {
        self.check_can(Can::Check)?;
        self.run_check();
        Ok(())
    }

    /// Пустой путь — выбрать папку в системном окне.
    pub fn set_game(&mut self, path: &str) -> Result<(), &'static str> {
        self.check_can(Can::SetGame)?;
        let p = path.trim();
        self.removed.retain(|r| r != p);
        if p.is_empty() {
            self.env.send(Command::Browse);
            self.drain(0);
            return Ok(());
        }
        self.cancel_wait();
        self.searching = false;
        self.busy = Some(Busy::Checking);
        self.env.send(Command::Select(p.into()));
        self.drain(0);
        if !self.game.valid && self.game.path == p && !self.game.error.is_empty() {
            return Err(self.game.error);
        }
        Ok(())
    }

    /* ---------- Запуск и список игр ---------- */
    pub fn play(&mut self) -> Result<(), &'static str> {
        self.check_can(Can::Play)?;
        /* второй щелчок до перерисовки: вторую копию не запускаем */
        if self.game.running {
            return Ok(());
        }
        if self.incident.as_ref().is_some_and(|i| i.case == Case::G1) {
            self.incident = None;
        }
        let at = self.installation();
        if self.login_configured() {
            self.launch_login(at);
            return Ok(());
        }
        /* кнопка скрывается сразу, второй щелчок игру не удвоит */
        self.game.running = true;
        self.env.send(Command::Play(at));
        self.drain(0);
        Ok(())
    }

    pub fn login_hints(&self) -> (String, String) {
        self.env.login_hints(&self.installation())
    }

    /// Один вопрос системе, когда игрок вернулся в окно: не открыл ли он игру сам.
    pub fn probe(&mut self) {
        /* игрок вернулся из игры: разрешения могли измениться */
        self.refresh_login();
        if self.game.valid && !self.game.running && self.busy != Some(Busy::Installing) {
            let at = self.installation();
            self.env.send(Command::Probe(at));
            self.drain(0);
        }
    }

    /// Своё имя игры, без него — название папки.
    pub fn game_name(&self, path: &str) -> String {
        if let Some(name) = self.names.get(path) {
            return name.clone();
        }
        path.rsplit(['\\', '/'])
            .find(|part| !part.is_empty())
            .unwrap_or(path)
            .to_string()
    }

    pub fn rename_game(&mut self, path: &str, name: &str) {
        let name = name.trim();
        self.names.remove(path);
        /* название папки своим именем не записывается */
        let own = if name == self.game_name(path) {
            ""
        } else {
            name
        };
        if !own.is_empty() {
            self.names.insert(path.into(), own.into());
        }
        self.env.send(Command::Rename {
            path: path.into(),
            name: own.into(),
        });
        self.drain(0);
    }

    /// Убрать из списка; выбранную заменяет первая из оставшихся.
    pub fn remove_game(&mut self, path: &str) -> Result<(), &'static str> {
        self.check_can(Can::SetGame)?;
        let next = self
            .installations
            .iter()
            .find(|i| i.path != path)
            .map(|i| i.path.clone());
        let selected = path == self.game.path;
        /* последнюю игру убирать некуда */
        let Some(next) = next else { return Ok(()) };
        self.installations.retain(|i| i.path != path);
        self.found.retain(|i| i.path != path);
        self.names.remove(path);
        self.updates.remove(path);
        self.removed.push(path.into());
        self.env.send(Command::Forget(path.into()));
        if selected {
            self.set_game(&next)
        } else {
            self.drain(0);
            Ok(())
        }
    }

    /// Обновления игры, если они известны без сети.
    pub fn update_count(&self, path: &str) -> Option<usize> {
        self.updates.get(path).copied()
    }

    fn remember_updates(&mut self) {
        if self.game.valid && self.checked {
            let c = self.counts();
            self.updates
                .insert(self.game.path.clone(), c.update + c.repair);
        }
    }

    /// Запуск программы: восстановить после сбоя, найти игру или сразу искать обновления.
    /// Окно уже показано.
    pub fn open(&mut self) {
        if let Some(i) = self.incident.clone() {
            let line = self.case_msg(i.case, &i.args);
            self.log(Level::Warn, line);
        }
        self.env.send(Command::Recover);
        if self.game.valid {
            let incident = self.incident.clone();
            self.run_check();
            self.incident = incident;
            /* прежние установки и те, что нашлись в фоне */
            self.search();
        } else if self.game.error.is_empty() {
            self.searching = true;
            self.say(Level::Info, "log.searching");
            self.search();
        }
        /* с игрой о программе спросит сама проверка */
        if !self.game.valid {
            self.env.send(Command::CheckProgram);
        }
        self.drain(0);
    }

    /// Очередь ждала игру или Voice: запустить, когда помех не осталось.
    fn resume(&mut self) {
        if self.game.running || self.switching() || self.busy.is_some() || self.login.launching() {
            return;
        }
        if let Some(ids) = self.pending.take() {
            let _ = self.install(&ids);
        }
    }

    fn cancel_wait(&mut self) {
        if self.pending.take().is_some() {
            self.env.send(Command::CancelWait);
        }
    }

    pub fn cancel_pending(&mut self) {
        if self.pending.is_some() {
            self.cancel_wait();
            self.say(Level::Info, "log.pending-cancelled");
            self.restart_modules();
            self.drain(0);
        }
    }

    /// Для тестов: игра открылась или закрылась.
    #[cfg(test)]
    pub fn set_game_running(&mut self, running: bool) {
        self.game.running = running;
        self.env.set_running(running);
    }

    /* ---------- Выбор ---------- */
    pub fn toggle(&mut self, id: &str) -> bool {
        let Some(i) = self.index(id) else {
            return false;
        };
        let a = &self.addons[i];
        if self.busy.is_some() || (!a.action.actionable() && !a.selected) {
            return false;
        }
        self.addons[i].selected ^= true;
        true
    }

    pub fn select_none(&mut self) {
        if self.busy.is_none() {
            self.addons.iter_mut().for_each(|a| a.selected = false);
        }
    }

    pub fn counts(&self) -> Counts {
        let mut n = Counts::default();
        for a in &self.addons {
            *match a.action {
                Action::Install => &mut n.install,
                Action::Update => &mut n.update,
                Action::Repair => &mut n.repair,
                Action::Current => &mut n.current,
                Action::Unavailable => &mut n.unavailable,
            } += 1;
            n.selected += usize::from(a.selected);
        }
        n
    }

    /// Что делает верхняя кнопка: обновить всё, а когда не установлено ничего — установить всё.
    pub fn bulk_ids(&self) -> Vec<&'static str> {
        let c = self.counts();
        let want: &[Action] = if c.update + c.repair > 0 {
            &[Action::Update, Action::Repair]
        } else if c.install > 0
            && c.current == 0
            && self
                .addons
                .iter()
                .all(|a| a.excluded || a.installed.is_none() || a.action != Action::Unavailable)
        {
            &[Action::Install]
        } else {
            &[]
        };
        self.addons
            .iter()
            .filter(|a| want.contains(&a.action))
            /* пробное ставит только сам игрок */
            .filter(|a| !(a.info.trial && a.action == Action::Install))
            .map(|a| a.id)
            .collect()
    }

    pub fn selected_ids(&self) -> Vec<&'static str> {
        self.addons
            .iter()
            .filter(|a| a.selected)
            .map(|a| a.id)
            .collect()
    }

    /* ---------- Установка ---------- */
    fn item(&self, a: &Addon) -> Item {
        let panel = a.info.panel;
        Item {
            id: a.id,
            repair: a.action == Action::Repair,
            model_only: a.model_only,
            panel,
            offline: a.bundled && self.network != Network::Ok,
            model: self.module(a.id).and_then(|m| {
                let wanted = !m.speech.ready() || m.speech.update == ModelUpdate::Available;
                m.speech.current().filter(|_| wanted).map(|l| l.bytes)
            }),
        }
    }

    pub fn install(&mut self, ids: &[&str]) -> Result<(), &'static str> {
        let mut order = Vec::new();
        for id in ids {
            if let Some(i) = self.index(id)
                && self.addons[i].action.actionable()
                && !order.contains(&i)
            {
                order.push(i);
            }
        }
        self.check_can(Can::Install)?;
        let Some(&first) = order.first() else {
            return Err("err.nothing");
        };
        /* не отказываем: встаём в очередь и начинаем сами. Пока открыта игра, модуль
        не трогаем: он нужен игроку до самой замены */
        if self.game.running || self.background_active() {
            let ids: Vec<_> = order.iter().map(|&i| self.addons[i].id).collect();
            self.pending = Some(ids.clone());
            self.env.send(Command::SaveQueue {
                path: self.game.path.clone(),
                ids,
            });
            if self.game.running {
                self.say(Level::Warn, "pending.game");
                let at = self.installation();
                self.env.send(Command::WaitGame(at));
                /* остановленное ради обновления вернётся, пока ждём */
                self.restart_modules();
            } else {
                self.stop_for_update();
            }
            self.drain(0);
            return Ok(());
        }
        self.pending = None;
        self.incident = None;
        self.failed.clear();
        self.busy = Some(Busy::Installing);
        for a in &mut self.addons {
            a.job = None;
        }
        for &i in &order {
            self.addons[i].job = Some(Job {
                repair: self.addons[i].action == Action::Repair,
                stage: Stage::Queued,
                percent: None,
                status: JobStatus::Queued,
                error: None,
                detail: None,
                failed_stage: None,
            });
        }
        self.queue = Queue {
            total: order.len(),
            done: 0,
            failed: 0,
        };
        self.say(Level::Info, msg::INSTALL_START);
        self.run_generation += 1;
        self.install = Some(Install {
            id: self.run_generation,
            current: first,
            results: Vec::new(),
            own: None,
            overall: View::default(),
        });
        let items = order.iter().map(|&i| self.item(&self.addons[i])).collect();
        let plan = Plan {
            run: self.run_generation,
            installation: self.installation(),
            items,
        };
        self.env.send(Command::Install(plan));
        self.drain(0);
        Ok(())
    }

    /// Отменить можно, пока идёт загрузка: прежние версии не тронуты.
    pub fn can_cancel_install(&self) -> bool {
        self.install.as_ref().is_some_and(|r| r.own.is_some())
    }

    /// Убирает незаконченное; то, что успело установиться, остаётся.
    fn stop_run(&mut self) {
        self.install = None;
        self.busy = None;
        self.queue = Queue::default();
        for a in &mut self.addons {
            if a.job.as_ref().is_some_and(|j| j.status != JobStatus::Done) {
                a.job = None;
            }
        }
        self.refresh_rows();
    }

    pub fn cancel_install(&mut self) {
        if !self.can_cancel_install() {
            return;
        }
        self.env.send(Command::CancelInstall);
        /* отмена могла опоздать к начатой замене: спросить, что теперь на диске */
        let at = self.installation();
        self.env.send(Command::Local(at));
        self.stop_run();
        self.report(Case::C8);
        self.restart_modules();
        self.drain(0);
    }

    /// Аддон, который устанавливается сейчас.
    pub fn installing(&self) -> Option<&Addon> {
        self.addons.get(self.install.as_ref()?.current)
    }

    pub fn overall(&self) -> Option<Overall> {
        let run = self.install.as_ref()?;
        let mut view = run.overall;
        if let Some(own) = &run.own {
            view.retry = own.retry;
        }
        Some(Overall {
            index: (self.queue.done + self.queue.failed + 1).min(self.queue.total),
            total: self.queue.total,
            view,
        })
    }

    /// Ход загрузки текущего аддона.
    pub fn job_view(&self, id: &str) -> Option<View> {
        let run = self.install.as_ref()?;
        if self.addons.get(run.current)?.id != id {
            return None;
        }
        run.own
    }

    fn run_event(&mut self, event: RunEvent) {
        match event {
            RunEvent::Refused { case, missing_mb } => {
                self.stop_run();
                self.report_with(case, vec![Arg::Num(missing_mb)]);
                self.restart_modules();
            }
            RunEvent::Start(id) => {
                let (Some(i), Some(run)) = (self.index(id), self.install.as_mut()) else {
                    return;
                };
                run.current = i;
                run.own = None;
                let a = &mut self.addons[i];
                if let Some(job) = a.job.as_mut() {
                    job.status = JobStatus::Running;
                }
                let key = if a.action == Action::Repair {
                    "log.repair"
                } else {
                    "log.install"
                };
                let line = Msg::with(key, [Arg::from(a.info.name)]);
                self.log(Level::Info, line);
            }
            RunEvent::Stage { id, stage } => {
                let Some(i) = self.index(id) else { return };
                if let Some(run) = self.install.as_mut() {
                    run.own = None;
                }
                if let Some(job) = self.addons[i].job.as_mut() {
                    job.stage = stage;
                    job.percent = None;
                }
                self.status = (
                    Level::Info,
                    vec![Msg::with(
                        "log.step",
                        [Arg::from(self.addons[i].info.name), Arg::Key(stage.label())],
                    )],
                );
            }
            RunEvent::Progress { own, overall } => {
                let Some(run) = self.install.as_mut() else {
                    return;
                };
                run.own = own;
                run.overall = overall;
                let percent = own.and_then(|v| v.percent);
                if let Some(job) = self.addons[run.current].job.as_mut() {
                    job.percent = percent;
                }
            }
            RunEvent::Retry(id) => {
                let Some(i) = self.index(id) else { return };
                let line = Msg::with("log.retry", [Arg::from(self.addons[i].info.name)]);
                self.log(Level::Warn, line);
            }
            RunEvent::Rollback { id, stage } => {
                let Some(i) = self.index(id) else { return };
                if let Some(job) = self.addons[i].job.as_mut() {
                    job.failed_stage = Some(stage);
                    job.stage = Stage::Rollback;
                }
                let line = Msg::with("log.rollback", [Arg::from(self.addons[i].info.name)]);
                self.log(Level::Warn, line);
            }
            RunEvent::Warning { id, case } => {
                let Some(i) = self.index(id) else { return };
                let name = Arg::from(self.addons[i].info.name);
                self.report_with(case, vec![name]);
            }
            RunEvent::Done {
                id,
                version,
                replaced,
            } => self.succeed(id, version, replaced),
            RunEvent::Failed { id, case, detail } => self.fail(id, case, detail),
            RunEvent::Waiting { rest } => {
                /* всё незаконченное ставится в очередь до закрытия игры */
                self.stop_run();
                self.game.running = true;
                self.pending = Some(rest);
                self.say(Level::Warn, "pending.game");
                let at = self.installation();
                self.env.send(Command::WaitGame(at));
                self.restart_modules();
            }
            RunEvent::Finished => self.finish(),
        }
    }

    fn fail(&mut self, id: &str, case: Case, detail: Option<Msg>) {
        let Some(i) = self.index(id) else { return };
        let name = self.addons[i].info.name;
        if let Some(job) = self.addons[i].job.as_mut() {
            job.status = JobStatus::Error;
            job.failed_stage.get_or_insert(job.stage);
            job.stage = Stage::Error;
            job.error = Some(case);
            job.detail.clone_from(&detail);
        }
        let line = Msg::with("log.failed", [Arg::from(name), Arg::Key(case.key())]);
        if let Some(run) = self.install.as_mut() {
            run.results.push(line.clone());
            run.own = None;
        }
        self.failed.push(self.addons[i].id);
        if let Some(detail) = detail {
            let technical = match detail.args.is_empty() {
                true => Msg::with("log.note", [Arg::from(name), Arg::Key(detail.key)]),
                false => detail,
            };
            self.log(Level::Info, technical);
        }
        self.queue.failed += 1;
        self.log(Level::Error, line);
    }

    fn succeed(&mut self, id: &str, version: String, replaced: bool) {
        let Some(i) = self.index(id) else { return };
        let a = &mut self.addons[i];
        let info = a.info;
        a.installed = Some(version);
        a.broken = false;
        a.selected = false;
        let repair = a.job.as_ref().is_some_and(|j| j.repair);
        a.job = Some(Job {
            repair,
            stage: Stage::Done,
            percent: None,
            status: JobStatus::Done,
            error: None,
            detail: None,
            failed_stage: None,
        });
        if let Some(m) = self.module_mut(id)
            && m.speech.update == ModelUpdate::Available
        {
            m.speech.update = ModelUpdate::None;
        }
        self.queue.done += 1;
        self.refresh_rows();
        if replaced {
            self.log(
                Level::Info,
                Msg::with("log.backup", [Arg::from(info.folder)]),
            );
        }
        let line = Msg::with("log.done", [Arg::from(info.name)]);
        if let Some(run) = self.install.as_mut() {
            run.results.push(line.clone());
        }
        self.log(Level::Ok, line);
    }

    fn finish(&mut self) {
        let results = self.install.take().map(|r| r.results).unwrap_or_default();
        self.busy = None;
        self.refresh_rows();
        self.remember_updates();
        let Queue {
            total,
            done,
            failed,
        } = self.queue;
        let level = if failed > 0 { Level::Error } else { Level::Ok };
        let summary = self.summary();
        self.log(level, summary);
        if failed > 0 && done > 0 {
            self.report_with(Case::U2, vec![Arg::Num(done), Arg::Num(total)]);
        }
        self.status = (level, results);
        /* что на диске: например, аддон встал, а модель не скачалась */
        let at = self.installation();
        self.env.send(Command::Local(at));
        self.restart_modules();
    }

    pub fn summary(&self) -> Msg {
        let Queue { total, failed, .. } = self.queue;
        if failed > 0 {
            Msg::with("sum.failed", [Arg::Num(failed), Arg::Num(total)])
        } else {
            Msg::with("sum.done", [Arg::Count("count.addons", total)])
        }
    }

    /* ---------- Случаи ---------- */
    /// Сообщить о случае, который программа заметила сама.
    pub fn report(&mut self, case: Case) {
        self.report_with(case, Vec::new());
    }

    pub(super) fn report_with(&mut self, case: Case, args: Vec<Arg>) {
        match case {
            /* модуль остановился сам: клавиши и микрофон освобождены */
            Case::V4 => {
                for m in &mut self.modules {
                    m.state = ModuleState::Stopped;
                }
            }
            /* разрешение отозвано: пароль удаляет ядро */
            Case::V10 => self.refresh_login(),
            _ => {}
        }
        if case.spec() == Spec::Silent {
            return;
        }
        let line = self.case_msg(case, &args);
        self.log(Level::Warn, line);
        self.incident = Some(Incident { case, args });
    }

    /// Случай для полосы под заголовком: ожидание, событие или сеть.
    pub fn banner(&self) -> Option<Incident> {
        let plain = |case| {
            Some(Incident {
                case,
                args: Vec::new(),
            })
        };
        if self.pending.is_some() {
            return plain(if self.game.running {
                Case::U4
            } else {
                Case::U5
            });
        }
        if self.incident.is_some() {
            return self.incident.clone();
        }
        if !self.game.valid {
            return None;
        }
        match self.network {
            Network::Offline => plain(Case::O3),
            Network::Limit => plain(Case::O6),
            Network::Ok => None,
        }
    }

    /// Кнопка на полосе. Действия, которым нужно окно, возвращаются хосту.
    pub fn case_action(&mut self) -> Option<CaseAction> {
        let banner = self.banner()?;
        let Spec::Shown(action) = banner.case.spec() else {
            return None;
        };
        /* пока программа ждёт игру или Voice, кнопка только отменяет ожидание */
        if self.pending.is_some() {
            self.cancel_pending();
            return None;
        }
        self.incident = None;
        match action {
            CaseAction::Retry => self.retry(),
            CaseAction::Play => {
                let _ = self.play();
            }
            CaseAction::Update | CaseAction::Restore | CaseAction::StopVoiceAndUpdate => {
                let ids = self.bulk_ids();
                let _ = self.install(&ids);
            }
            CaseAction::Cancel => {
                for id in self.module_ids() {
                    self.cancel_speech(id);
                }
                self.cancel_install();
            }
            CaseAction::DownloadModel => {
                if let Some(code) = self.env.requested_speech() {
                    for id in self.module_ids() {
                        let _ = self.choose_speech(id, code);
                    }
                }
            }
            CaseAction::StartVoice => {
                for id in self.module_ids() {
                    let _ = self.start_module(id);
                }
            }
            CaseAction::UpdateApp | CaseAction::OpenSettings => {
                self.log(Level::Info, "log.simulated");
            }
            CaseAction::PickFolder | CaseAction::Journal => {
                return Some(action);
            }
            CaseAction::Wait => {}
        }
        None
    }

    /// Повторить то, что не получилось; если нечего — заново поискать обновления.
    pub fn retry(&mut self) {
        let failed = self
            .modules
            .iter_mut()
            .find_map(|m| Some((m.id, m.speech.failed.take()?)));
        if let Some((id, code)) = failed {
            let _ = self.choose_speech(id, &code);
        } else if self.failed.is_empty() {
            let _ = self.check();
        } else {
            let ids = std::mem::take(&mut self.failed);
            let _ = self.install(&ids);
        }
    }

    fn module_ids(&self) -> Vec<&'static str> {
        self.modules.iter().map(|m| m.id).collect()
    }

    /// Язык системы — первый язык речи, пока игрок не выбрал свой.
    pub fn default_speech(&mut self, system: &str) {
        self.env.default_speech(system);
        self.drain(0);
    }

    pub fn clear_error(&mut self) {
        if self.busy.is_none() {
            self.addons.iter_mut().for_each(|a| a.job = None);
        }
        if matches!(self.status.0, Level::Error | Level::Warn) {
            self.status = (Level::Info, Vec::new());
        }
    }
}
