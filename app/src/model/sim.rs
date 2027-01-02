//! Имитация окружения: все выдуманные пути, версии и сбои живут только здесь.

use super::autostart::Autostart;
use super::cases::Case;
use super::data::{ADDONS, AddonInfo, CATALOG, Catalog, Installation, Panel, WOTLK};
use super::env::{
    AddonRow, Command, Environment, Event, Item, Launch, ModuleState, Offer, Plan, Problem,
    ProgramEvent, Reasons, RemovalEvent, RemovalPlan, RemovalRow, RunEvent, Scope, Target,
};
use super::i18n::Msg;
use super::progress::{Chunk, Meter, Tick, Transfer, View};
use super::store::{Network, Stage, Store};
use kikita_game::uninstall::{self, Reason, Step};
use kikita_login::ProfileInfo;

mod module;

const TICK_MS: u64 = 500;

pub struct Folder {
    pub path: &'static str,
    pub client: Option<&'static str>,
    /// Пояснение в окне выбора папки.
    pub note: &'static str,
}

const FOLDERS: [Folder; 3] = [
    Folder {
        path: "C:\\Games\\World of Warcraft 3.3.5a",
        client: Some(WOTLK),
        note: "path.main",
    },
    Folder {
        path: "D:\\WoW\\Wrath of the Lich King",
        client: Some(WOTLK),
        note: "path.empty",
    },
    Folder {
        path: "C:\\Program Files (x86)\\World of Warcraft",
        client: None,
        note: "path.broken",
    },
];

#[derive(Clone, Copy)]
#[allow(dead_code)] // Unknown пока без своего сценария
pub enum Net {
    Normal,
    Slow,
    /// Замолкает посреди загрузки и потом возвращается.
    Stall,
    /// Сервер не сообщает размер.
    Unknown,
}

#[derive(Clone, Copy)]
pub struct Content {
    pub installed: &'static [(&'static str, &'static str)],
    pub voice: bool,
    pub model: bool,
    /// Профиль сохранён вместе с паролем.
    pub profile: bool,
}

const EMPTY: Content = Content {
    installed: &[],
    voice: false,
    model: false,
    profile: false,
};
const OLD: Content = Content {
    installed: &[
        ("voice", "0.4.0"),
        ("who", "0.3.0"),
        ("center", "0.3.1"),
        ("ui", "0.2.0"),
    ],
    voice: true,
    model: true,
    ..EMPTY
};
const LATEST: Content = Content {
    installed: &[
        ("voice", "0.4.1"),
        ("who", "0.3.1"),
        ("inventory", "0.3.1"),
        ("center", "0.3.1"),
        ("ui", "0.2.1"),
        ("login", "0.1.1"),
    ],
    voice: true,
    model: true,
    profile: true,
};

#[derive(Clone, Copy)]
pub struct Scenario {
    pub name: &'static str,
    pub folders: &'static [Folder],
    /// Игра выбрана прошлым запуском (первая папка).
    pub selected: bool,
    /// Что находит поиск (номера папок).
    pub found: &'static [usize],
    /// Сколько шагов поиска проходит до первой находки.
    pub search_steps: u32,
    pub content: Content,
    pub network: Network,
    pub running: bool,
    pub net: Net,
    /// `(аддон или язык, число обрывов)`.
    pub drops: (&'static str, u8),
    pub replace_fails: &'static str,
    pub blocked: &'static str,
    pub model_check_fails: bool,
    pub model_update: Option<bool>,
    pub free_mb: u64,
    pub requested_speech: Option<&'static str>,
    pub needs_newer_app: &'static str,
    pub drive_off: bool,
    pub password_store_broken: bool,
    /// Помехи модуля, о которых он сообщает после запуска.
    pub trouble: &'static [Problem],
    /// Модуль уже включён и «включать вместе с программой» отмечено.
    pub with_app: bool,
    pub incident: Option<Case>,
}

const BASE: Scenario = Scenario {
    name: "updates",
    folders: &FOLDERS,
    selected: true,
    found: &[],
    search_steps: 1,
    content: OLD,
    network: Network::Ok,
    running: false,
    net: Net::Normal,
    drops: ("", 0),
    replace_fails: "",
    blocked: "",
    model_check_fails: false,
    model_update: None,
    free_mb: 20_000,
    requested_speech: None,
    needs_newer_app: "",
    drive_off: false,
    password_store_broken: false,
    trouble: &[],
    with_app: false,
    incident: None,
};

const fn named(name: &'static str) -> Scenario {
    Scenario { name, ..BASE }
}

const fn no_game(name: &'static str, found: &'static [usize]) -> Scenario {
    Scenario {
        selected: false,
        found,
        content: EMPTY,
        ..named(name)
    }
}

const fn current(name: &'static str) -> Scenario {
    Scenario {
        content: LATEST,
        ..named(name)
    }
}

pub const SCENARIOS: [Scenario; 26] = [
    named("app-update"),
    named("app-update-fail"),
    current("revoked"),
    Scenario {
        with_app: true,
        ..current("voice-on")
    },
    Scenario {
        with_app: true,
        running: true,
        trouble: &[Problem::Elevated, Problem::Hotkeys, Problem::Microphone],
        ..current("voice-trouble")
    },
    current("wipe-partial"),
    BASE,
    no_game("first", &[]),
    no_game("found", &[0]),
    no_game("several", &[0, 1]),
    Scenario {
        search_steps: 12,
        ..no_game("searching", &[0])
    },
    Scenario {
        found: &[0, 1],
        ..named("multi")
    },
    Scenario {
        content: Content {
            model: false,
            ..EMPTY
        },
        ..named("fresh")
    },
    current("current"),
    Scenario {
        network: Network::Offline,
        ..named("offline")
    },
    Scenario {
        network: Network::Limit,
        content: Content {
            installed: &[
                ("voice", "0.4.0"),
                ("who", "0.3.0"),
                ("inventory", "?"),
                ("center", "0.3.1"),
                ("ui", "0.2.0"),
            ],
            ..OLD
        },
        ..named("limit")
    },
    Scenario {
        running: true,
        ..named("running")
    },
    Scenario {
        replace_fails: "who",
        ..named("failure")
    },
    Scenario {
        content: Content {
            model: false,
            ..LATEST
        },
        ..named("repair")
    },
    Scenario {
        drops: ("who", 3),
        ..named("download")
    },
    Scenario {
        model_update: Some(false),
        ..current("model")
    },
    Scenario {
        model_update: Some(false),
        model_check_fails: true,
        ..current("model-fail")
    },
    Scenario {
        model_update: Some(true),
        ..current("model-program")
    },
    Scenario {
        net: Net::Slow,
        content: Content {
            model: false,
            ..OLD
        },
        ..named("slow")
    },
    Scenario {
        net: Net::Stall,
        content: Content {
            model: false,
            ..OLD
        },
        ..named("stall")
    },
    Scenario {
        drops: ("who", 2),
        net: Net::Slow,
        ..named("retry")
    },
];

pub fn scenario(name: &str) -> Scenario {
    SCENARIOS
        .iter()
        .find(|s| s.name == name)
        .copied()
        .unwrap_or(BASE)
}

struct State {
    path: &'static str,
    installed: Vec<(&'static str, String)>,
    /// Часть модуля в программе на месте.
    voice: bool,
    profile: Option<ProfileInfo>,
    /// Разрешение на запоминание в «игре».
    consent: bool,
}

#[derive(Clone, Copy)]
struct PlanStep {
    stage: Stage,
    ms: u64,
    /// Размер загрузки на этом шаге.
    download: Option<u64>,
}

struct Run {
    plan: Plan,
    current: usize,
    steps: Vec<PlanStep>,
    step: usize,
    transfer: Option<Transfer>,
    /// Общий ход: всего байт, получено в прошлых загрузках, время.
    total: u64,
    received: u64,
    elapsed: u64,
    meter: Meter,
    blocked: u8,
}

enum Task {
    Emit(Event),
    ProgramDone(Option<String>, Vec<&'static str>, Vec<&'static str>),
    Module(module::Step),
    Tick(u32),
    RolledBack(u32),
    GameClosed,
    /// Закончилась «игра», запущенная кнопкой.
    PlayedClosed,
    /// Ответ имитации входа: номер запуска (отмена меняет его).
    Login(u32, Box<login::Reply>),
    /// Этап удаления: номер запуска, этап; `None` — конец.
    Wipe(u32, Option<Step>),
}

pub struct Sim {
    script: Scenario,
    folders: Vec<State>,
    drops: u8,
    ticks: u32,
    model_check_fails: bool,
    replace_failed: bool,
    module: module::Module,
    autostart: Autostart,
    running: bool,
    /// Папка «запущенной» игры.
    playing: Option<String>,
    clock: u64,
    /// `(срок, задача)` в порядке добавления.
    tasks: Vec<(u64, Task)>,
    run: Option<Run>,
    out: Vec<Event>,
    /// Номер удаления (отмена меняет его) и что удаляем.
    wipe: (u32, Option<(Scope, String, bool)>),
    wipe_failed: bool,
    wipe_seq: u32,
    login: login::State,
}

mod login;

fn info(id: &str) -> Option<&'static AddonInfo> {
    ADDONS.iter().find(|a| a.id == id)
}

fn plan(item: &Item, size: u64) -> Vec<PlanStep> {
    let mut list = Vec::new();
    let mut add = |stage, ms, download| {
        list.push(PlanStep {
            stage,
            ms,
            download,
        });
    };
    if !item.repair && !item.model_only {
        if !item.offline {
            add(Stage::Download, TICK_MS, Some(size));
        }
        add(Stage::Sha, 220, None);
        add(Stage::Verify, 220, None);
        add(Stage::Backup, 200, None);
        add(Stage::Replace, 240, None);
    }
    if item.panel != Panel::None && !item.model_only {
        add(Stage::Module, 220, None);
    }
    if item.panel == Panel::Background {
        match item.model {
            Some(size) => {
                add(Stage::Model, TICK_MS, Some(size));
                add(Stage::ModelCheck, 500, None);
            }
            None => add(Stage::Model, 220, None),
        }
    }
    list
}

fn size_of(item: &Item) -> u64 {
    info(item.id).map_or(0, |i| i.size)
}

impl Sim {
    pub fn new(script: Scenario) -> Sim {
        let folders = script
            .folders
            .iter()
            .enumerate()
            .map(|(i, f)| {
                /* состояние сценария — в первой папке; без выбранной игры она
                достаётся тому, кого выберут */
                let c = if i == 0 { script.content } else { EMPTY };
                let c = if i == 0 && !script.selected && script.name == "first" {
                    Content {
                        voice: true,
                        model: true,
                        ..OLD
                    }
                } else {
                    c
                };
                State {
                    path: f.path,
                    installed: c
                        .installed
                        .iter()
                        .map(|(id, v)| (*id, (*v).to_string()))
                        .collect(),
                    voice: c.voice,
                    profile: c.profile.then(|| ProfileInfo {
                        account: "Kikita".into(),
                        server: "logon.example-server.ru".into(),
                        wtf_account: "KIKITA".into(),
                        password_saved: true,
                    }),
                    consent: true,
                }
            })
            .collect();
        let model = if script.selected {
            script.content.model
        } else {
            script.name == "first"
        };
        let mut sim = Sim {
            module: module::Module::new("voice", model),
            autostart: Autostart::default(),
            folders,
            drops: script.drops.1,
            ticks: 0,
            model_check_fails: script.model_check_fails,
            replace_failed: false,
            running: script.running,
            playing: None,
            clock: 0,
            tasks: Vec::new(),
            run: None,
            out: Vec::new(),
            wipe: (0, None),
            wipe_failed: false,
            wipe_seq: 0,
            login: login::State::default(),
            script,
        };
        sim.publish_speech();
        sim
    }

    fn state(&self, path: &str) -> Option<&State> {
        self.folders.iter().find(|f| f.path == path)
    }

    fn installation(&self, i: usize) -> Option<Installation> {
        let folder = self.script.folders.get(i)?;
        Some(Installation {
            path: folder.path.into(),
            client: folder.client?,
        })
    }

    fn after(&mut self, ms: u64, task: Task) {
        self.tasks.push((self.clock + ms, task));
    }

    fn emit(&mut self, event: Event) {
        self.after(0, Task::Emit(event));
    }

    /// Новая версия самой программы есть только в своих сценариях.
    fn program_offer(&mut self) {
        if self.script.name.starts_with("app-update") {
            self.emit(Event::Program(ProgramEvent::Offer {
                offer: Some(Offer {
                    from: "0.4.2".into(),
                    to: "0.5.0".into(),
                    failed: false,
                    too_old: false,
                }),
                revoked: None,
            }));
        }
    }

    fn program_update(&mut self, ids: Vec<&'static str>, modules: Vec<&'static str>) {
        const SIZE: u64 = 9_000_000;
        for step in 1..=10u64 {
            let view = View {
                percent: Some((step * 10) as u8),
                done: SIZE * step / 10,
                total: Some(SIZE),
                speed: Some(3_200_000.0),
                ..View::default()
            };
            let event = Event::Program(ProgramEvent::Progress(view));
            self.after(step * 300, Task::Emit(event));
        }
        if self.script.name == "app-update-fail" {
            let event = Event::Program(ProgramEvent::Failed {
                key: "program.err.generic",
                detail: String::new(),
            });
            self.after(3600, Task::Emit(event));
            return;
        }
        let game = self.folders.first().map(|f| f.path.to_string());
        for (ms, event) in [
            (3600, ProgramEvent::Restarting),
            (
                5200,
                ProgramEvent::Offer {
                    offer: None,
                    revoked: None,
                },
            ),
        ] {
            self.after(ms, Task::Emit(Event::Program(event)));
        }
        /* «перезапуск»: предложения больше нет, очередь продолжается */
        self.after(5300, Task::ProgramDone(game, ids, modules));
    }

    fn rows(&self, path: &str) -> Vec<AddonRow> {
        let offline = self.script.network != Network::Ok;
        ADDONS
            .iter()
            .map(|a| AddonRow {
                id: a.id,
                installed: self.state(path).and_then(|s| {
                    s.installed
                        .iter()
                        .find(|x| x.0 == a.id)
                        .map(|x| x.1.clone())
                }),
                broken: a.panel == Panel::Background && self.state(path).is_some_and(|s| !s.voice),
                target: Some(Target {
                    version: a.version.into(),
                    bundled: offline || a.panel != Panel::None,
                }),
                blocked: (a.id == self.script.needs_newer_app).then(|| Case::O13.key()),
                excluded: false,
                revoked: (self.script.name == "revoked" && a.id == "who").then(|| Reasons {
                    ru: "она ломает поиск по гильдии".into(),
                    en: "it breaks the guild search".into(),
                }),
            })
            .collect()
    }

    fn run_event(&mut self, event: RunEvent) {
        if let Some(run) = self.run.as_ref().map(|r| r.plan.run) {
            self.out.push(Event::Run { run, event });
        }
    }

    fn progress(&mut self) {
        let known = self.size_known();
        let Some(run) = self.run.as_ref() else {
            return;
        };
        let done = run.received + run.transfer.as_ref().map_or(0, |t| t.done);
        let overall: View = run
            .meter
            .view(run.elapsed, done, known.then_some(run.total));
        let own = run.transfer.as_ref().map(Transfer::view);
        self.run_event(RunEvent::Progress { own, overall });
    }

    fn start(&mut self, plan_of_run: Plan) {
        let total = plan_of_run
            .items
            .iter()
            .flat_map(|i| plan(i, size_of(i)))
            .filter_map(|s| s.download)
            .sum::<u64>();
        /* с запасом на распаковку и копию прежней версии */
        let (need, free) = (total * 2, self.script.free_mb * 1_000_000);
        self.run = Some(Run {
            plan: plan_of_run,
            current: 0,
            steps: Vec::new(),
            step: 0,
            transfer: None,
            total,
            received: 0,
            elapsed: 0,
            meter: Meter::default(),
            blocked: 0,
        });
        if need > free {
            let missing_mb = (need - free).div_ceil(1_000_000) as usize;
            self.run_event(RunEvent::Refused {
                case: Case::C10,
                missing_mb,
            });
            self.run = None;
            return;
        }
        self.next_item(0);
    }

    fn next_item(&mut self, index: usize) {
        let Some(run) = self.run.as_mut() else {
            return;
        };
        let Some(item) = run.plan.items.get(index) else {
            self.run_event(RunEvent::Finished);
            self.run = None;
            return;
        };
        let id = item.id;
        run.steps = plan(item, size_of(item));
        run.current = index;
        run.step = 0;
        run.blocked = 0;
        run.transfer = None;
        self.run_event(RunEvent::Start(id));
        self.show_step();
    }

    fn current(&self) -> Option<(Item, Option<PlanStep>, u32)> {
        let run = self.run.as_ref()?;
        Some((
            run.plan.items.get(run.current)?.clone(),
            run.steps.get(run.step).copied(),
            run.plan.run,
        ))
    }

    fn show_step(&mut self) {
        let known = self.size_known();
        let Some((item, step, number)) = self.current() else {
            return;
        };
        let Some(step) = step else {
            self.succeed(item.id);
            return;
        };
        if let Some(run) = self.run.as_mut() {
            run.transfer = step.download.map(|size| Transfer::new(size, known));
        }
        self.run_event(RunEvent::Stage {
            id: item.id,
            stage: step.stage,
        });
        self.progress();
        self.after(step.ms, Task::Tick(number));
    }

    /// Один шаг загрузки: `true` — загрузка закончена.
    fn download(&mut self, id: &'static str, number: u32) -> bool {
        let Some(left) = self
            .run
            .as_ref()
            .and_then(|r| r.transfer.as_ref())
            .map(Transfer::left)
        else {
            return true;
        };
        let chunk = self.receive(id, left);
        let Some(run) = self.run.as_mut() else {
            return false;
        };
        let Some(t) = run.transfer.as_mut() else {
            return true;
        };
        let tick = t.tick(TICK_MS, chunk);
        run.elapsed += TICK_MS;
        let done = run.received + t.done;
        run.meter.observe(run.elapsed, done, Some(run.total));
        self.progress();
        match tick {
            Tick::Done => {
                if let Some(run) = self.run.as_mut() {
                    run.received = done;
                    run.transfer = None;
                }
                return true;
            }
            Tick::More => self.after(TICK_MS, Task::Tick(number)),
            Tick::Retry => {
                self.run_event(RunEvent::Retry(id));
                self.after(TICK_MS, Task::Tick(number));
            }
            Tick::Failed { stalled: false } => self.fail(Case::C2, "tech.timeout"),
            Tick::Failed { stalled: true } => self.fail(Case::C3, "tech.timeout"),
            Tick::DiskFull => self.fail(Case::C11, "tech.disk"),
        }
        false
    }

    fn fail(&mut self, case: Case, detail: &'static str) {
        let Some((item, ..)) = self.current() else {
            return;
        };
        self.run_event(RunEvent::Failed {
            id: item.id,
            case,
            detail: Some(Msg::from(detail)),
        });
        let next = self.run.as_ref().map_or(0, |r| r.current + 1);
        self.next_item(next);
    }

    fn succeed(&mut self, id: &'static str) {
        let Some(info) = info(id) else {
            return;
        };
        let Some(path) = self.run.as_ref().map(|r| r.plan.installation.path.clone()) else {
            return;
        };
        let mut replaced = false;
        if let Some(folder) = self.folders.iter_mut().find(|f| f.path == path) {
            let version = info.version.to_string();
            match folder.installed.iter_mut().find(|x| x.0 == id) {
                Some(x) => {
                    replaced = x.1 != version;
                    x.1 = version;
                }
                None => folder.installed.push((info.id, version)),
            }
            match info.panel {
                Panel::Background => folder.voice = true,
                Panel::Login | Panel::None => {}
            }
        }
        if info.panel == Panel::Background {
            let event = self.module.model_installed();
            self.out.push(Event::Module { id, event });
        }
        self.run_event(RunEvent::Done {
            id,
            version: info.version.into(),
            replaced,
        });
        let next = self.run.as_ref().map_or(0, |r| r.current + 1);
        self.next_item(next);
    }

    fn step_done(&mut self) {
        let Some((item, Some(step), number)) = self.current() else {
            return;
        };
        if step.download.is_some() && !self.download(item.id, number) {
            return;
        }
        if step.stage == Stage::ModelCheck && self.model_check_fails() {
            self.fail(Case::M3, "tech.model");
            return;
        }
        if step.stage == Stage::Replace {
            /* игру открыли во время загрузки: ждём, а не отказываем */
            if self.running {
                let rest = self.run.as_ref().map_or_else(Vec::new, |r| {
                    r.plan.items[r.current..].iter().map(|i| i.id).collect()
                });
                self.run_event(RunEvent::Waiting { rest });
                self.run = None;
                return;
            }
            if item.id == self.script.blocked {
                let tries = self.run.as_mut().map(|r| {
                    r.blocked += 1;
                    r.blocked
                });
                if tries < Some(3) {
                    self.after(600, Task::Tick(number));
                } else {
                    self.fail(Case::C12, "tech.access");
                }
                return;
            }
            if item.id == self.script.replace_fails && !self.replace_failed {
                self.replace_failed = true;
                self.run_event(RunEvent::Rollback {
                    id: item.id,
                    stage: step.stage,
                });
                self.after(600, Task::RolledBack(number));
                return;
            }
        }
        if let Some(run) = self.run.as_mut() {
            run.step += 1;
        }
        self.show_step();
    }

    fn execute(&mut self, task: Task) {
        let current = self.run.as_ref().map(|r| r.plan.run);
        match task {
            Task::Emit(event) => self.out.push(event),
            Task::ProgramDone(game, ids, modules) => {
                for event in [
                    ProgramEvent::Updated("0.5.0".into()),
                    ProgramEvent::Resume { game, ids, modules },
                ] {
                    self.out.push(Event::Program(event));
                }
            }
            Task::Module(step) => {
                let running = matches!(step, module::Step::Running(_));
                self.module_step(step);
                if running && self.module.state == ModuleState::Running {
                    for &problem in self.script.trouble {
                        self.module_trouble(problem);
                    }
                }
            }
            Task::Tick(run) if current == Some(run) => self.step_done(),
            Task::RolledBack(run) if current == Some(run) => self.fail(Case::U9, "tech.access"),
            Task::Tick(_) | Task::RolledBack(_) => {}
            Task::PlayedClosed => {
                self.running = false;
                if let Some(path) = self.playing.take() {
                    self.out.push(Event::Running {
                        path,
                        running: false,
                    });
                }
            }
            Task::GameClosed => {
                self.running = false;
                self.out.push(Event::GameClosed);
            }
            Task::Login(number, reply) => self.login_reply(number, *reply),
            Task::Wipe(number, step) if number == self.wipe.0 => self.wipe_step(step),
            Task::Wipe(..) => {}
        }
    }
}

/* ---------- Удаление: файлов нет, изображаются все исходы ---------- */
const DATA: &str = "C:\\Users\\Player\\AppData\\Local\\KikitaWoWAddonManager";
const EXE: &str = "D:\\Downloads\\KikitaWoWAddonManager.exe";

impl Sim {
    /// Аддоны, уходящие из этой папки.
    fn leaving(&self, scope: Scope, path: &str) -> Vec<&'static str> {
        let Some(state) = self.state(path) else {
            return Vec::new();
        };
        let installed: Vec<&str> = state.installed.iter().map(|x| x.0).collect();
        match scope {
            Scope::All => state.installed.iter().map(|x| x.0).collect(),
            Scope::Addon(id) => uninstall::removal_set(&super::data::products(), &installed, id)
                .unwrap_or_default()
                .iter()
                .filter_map(|p| info(&p.id).map(|i| i.id))
                .collect(),
        }
    }

    fn removal_plan(&self, scope: Scope, path: &str, settings: bool) -> RemovalPlan {
        let all = scope == Scope::All;
        let paths: Vec<&str> = self
            .folders
            .iter()
            .map(|f| f.path)
            .filter(|p| all || *p == path)
            .collect();
        let mut folders = Vec::new();
        let mut addons = Vec::new();
        for dir in &paths {
            for id in self.leaving(scope, dir) {
                if let Some(a) = info(id) {
                    folders.push(format!("{dir}\\Interface\\AddOns\\{}", a.folder));
                    addons.push(a.id);
                }
            }
        }
        let n = folders.len();
        let mut rows = Vec::new();
        let mut add = |step, paths: Vec<String>, files: usize, bytes| {
            rows.push(RemovalRow {
                step,
                paths,
                files,
                bytes,
            });
        };
        if all && self.module.state != ModuleState::Stopped {
            add(Step::Voice, vec!["Voice".into()], 1, 0);
        }
        if n > 0 {
            add(Step::Copies, Vec::new(), n * 8, 2_100_000 * n as u64);
            add(Step::Addons, folders, n * 12, 2_400_000 * n as u64);
            if all || settings {
                add(Step::Settings, Vec::new(), n * 2, 40_000);
            }
        }
        if all {
            let state: Vec<&State> = self.folders.iter().collect();
            if self.module.has_model() {
                add(Step::Models, Vec::new(), 12, 1_500_000_000);
            }
            let passwords = state.iter().filter(|f| f.profile.is_some()).count();
            if passwords > 0 {
                add(Step::Passwords, Vec::new(), passwords, 0);
            }
            if self.autostart.on {
                let entry = "KikitaWoWAddonManager".into();
                add(Step::Autostart, vec![entry], 1, 0);
            }
            add(Step::Data, vec![DATA.into()], 4, 60_000);
            /* как в настоящем режиме: программа убирает себя после закрытия */
            add(Step::Program, vec![EXE.into()], 1, 0);
        }
        RemovalPlan {
            rows,
            addons,
            ..RemovalPlan::default()
        }
    }

    fn remove(&mut self, scope: Scope, path: String, settings: bool) {
        self.wipe = (self.wipe.0 + 1, Some((scope, path.clone(), settings)));
        let number = self.wipe.0;
        let mut at = 0;
        if self.running {
            let (seq, event) = (self.wipe_seq, RemovalEvent::Waiting);
            self.emit(Event::Removal { seq, event });
            at = 4000;
        }
        for row in self.removal_plan(scope, &path, settings).rows {
            self.after(at, Task::Wipe(number, Some(row.step)));
            at += 700;
        }
        self.after(at, Task::Wipe(number, None));
    }

    fn wipe_step(&mut self, step: Option<Step>) {
        self.running = false;
        if let Some(step) = step {
            if step == Step::Voice {
                self.set_state(ModuleState::Stopped);
            }
            if step == Step::Autostart {
                self.autostart = Autostart::default();
                self.out.push(Event::Autostart(Some(self.autostart)));
            }
            let (seq, event) = (self.wipe_seq, RemovalEvent::Step(step));
            self.out.push(Event::Removal { seq, event });
            return;
        }
        let Some((scope, path, _)) = self.wipe.1.clone() else {
            return;
        };
        let partial =
            self.script.name == "wipe-partial" && !std::mem::replace(&mut self.wipe_failed, true);
        let left = if partial {
            vec![
                (
                    Step::Addons,
                    format!("{path}\\Interface\\AddOns\\KikitaWoWWhoFilter\\Core.lua"),
                    Reason::Busy,
                ),
                (Step::Models, format!("{DATA}\\models\\ru"), Reason::Denied),
            ]
        } else {
            let gone: Vec<(&str, Vec<&str>)> = self
                .folders
                .iter()
                .filter(|f| scope == Scope::All || f.path == path)
                .map(|f| (f.path, self.leaving(scope, f.path)))
                .collect();
            for (dir, ids) in gone {
                let Some(folder) = self.folders.iter_mut().find(|f| f.path == dir) else {
                    continue;
                };
                folder.installed.retain(|x| !ids.contains(&x.0));
                if scope == Scope::All {
                    folder.profile = None;
                }
                if ids.contains(&"voice") {
                    folder.voice = false;
                }
            }
            Vec::new()
        };
        let wiped = scope == Scope::All && left.is_empty();
        let event = RemovalEvent::Done {
            left,
            untouched: false,
            wiped,
        };
        self.out.push(Event::Removal {
            seq: self.wipe_seq,
            event,
        });
    }
}

impl Environment for Sim {
    fn launch(&mut self) -> Launch {
        let selected = self.script.selected.then(|| self.installation(0)).flatten();
        Launch {
            migrate: None,
            games: selected.iter().cloned().collect(),
            names: Vec::new(),
            selected_error: (selected.is_some() && self.script.drive_off).then_some(Case::Z7),
            selected,
            checked: !self.script.drive_off,
            network: Some(self.script.network),
            running: self.script.running,
            model_update: self.script.model_update,
            with_app: self
                .script
                .with_app
                .then(|| self.module.id.to_string())
                .into_iter()
                .collect(),
            autostart: Some(self.autostart),
            incident: self.script.incident,
            resume: Vec::new(),
            resume_at: String::new(),
        }
    }

    fn send(&mut self, command: Command) {
        match command {
            Command::PlanRemoval {
                seq,
                scope,
                at,
                settings,
            } => {
                let plan = self.removal_plan(scope, &at.path, settings);
                let event = RemovalEvent::Planned(plan);
                self.after(150, Task::Emit(Event::Removal { seq, event }));
            }
            Command::Remove {
                seq,
                scope,
                at,
                settings,
            } => {
                self.wipe_seq = seq;
                self.remove(scope, at.path, settings);
            }
            Command::CancelRemoval => self.wipe = (self.wipe.0 + 1, None),
            Command::Recover | Command::TakeQueue | Command::SaveQueue { .. } => {}
            Command::CheckProgram => self.program_offer(),
            Command::UpdateProgram { ids, modules, .. } => self.program_update(ids, modules),
            Command::CancelProgram => self
                .tasks
                .retain(|t| !matches!(t.1, Task::ProgramDone(..) | Task::Emit(Event::Program(_)))),
            Command::Search => {
                /* с выбранной игрой поиск только дополняет список установок */
                let ms = if self.script.selected {
                    0
                } else {
                    700 * u64::from(self.script.search_steps)
                };
                for &i in self.script.found {
                    if let Some(found) = self.installation(i) {
                        self.after(ms, Task::Emit(Event::Found(found)));
                    }
                }
                self.after(ms, Task::Emit(Event::SearchDone));
            }
            Command::Select(path) => {
                let client = self
                    .script
                    .folders
                    .iter()
                    .find(|f| f.path == path)
                    .and_then(|f| f.client);
                self.emit(match client {
                    Some(client) => Event::Selected(Installation { path, client }),
                    None => Event::Rejected {
                        path,
                        case: Case::Z4,
                    },
                });
            }
            Command::Browse => {}
            Command::Local(at) => {
                let rows = self.rows(&at.path);
                self.emit(Event::Local {
                    path: at.path,
                    rows,
                });
            }
            Command::Check(at) => {
                let event = Event::Checked {
                    rows: self.rows(&at.path),
                    path: at.path,
                    network: self.script.network,
                    problem: None,
                    running: self.running,
                };
                self.after(900, Task::Emit(event));
                self.program_offer();
            }
            Command::Install(plan) => self.start(plan),
            Command::CancelInstall => self.run = None,
            Command::WaitGame(_) => self.after(8000, Task::GameClosed),
            Command::CancelWait => self.tasks.retain(|t| !matches!(t.1, Task::GameClosed)),
            /* игра не запускается: только изображается */
            Command::Play(at) => {
                self.running = true;
                self.playing = Some(at.path.clone());
                self.emit(Event::Running {
                    path: at.path,
                    running: true,
                });
                self.after(8000, Task::PlayedClosed);
            }
            Command::Probe(at) => self.emit(Event::Running {
                path: at.path,
                running: self.running,
            }),
            /* «игрок сам запустил игру» — только в сценарии с открытой игрой */
            Command::WatchGames(on) => {
                if on
                    && self.running
                    && let Some(found) = self.installation(0)
                {
                    self.after(2000, Task::Emit(Event::Detected(found)));
                }
            }
            Command::Rename { .. } | Command::Forget(_) => {}
            Command::Module { command, .. } => self.module_command(command),
            Command::Login(command) => self.login_command(command),
            Command::SetAutostart(value) => {
                self.autostart = value;
                self.emit(Event::Autostart(Some(value)));
            }
        }
    }

    fn poll(&mut self, ms: u64) -> Vec<Event> {
        let end = self.clock + ms;
        loop {
            let next = self
                .tasks
                .iter()
                .enumerate()
                .filter(|(_, t)| t.0 <= end)
                .min_by_key(|(i, t)| (t.0, *i))
                .map(|(i, _)| i);
            let Some(i) = next else { break };
            let (due, task) = self.tasks.remove(i);
            self.clock = self.clock.max(due);
            self.execute(task);
        }
        self.clock = end;
        std::mem::take(&mut self.out)
    }

    fn next_due(&self) -> Option<u64> {
        if !self.out.is_empty() {
            return Some(0);
        }
        self.tasks
            .iter()
            .map(|t| t.0.saturating_sub(self.clock))
            .min()
    }

    fn folder_choices(&self) -> Vec<(String, &'static str, bool)> {
        self.script
            .folders
            .iter()
            .map(|f| (f.path.to_string(), f.note, f.client.is_some()))
            .collect()
    }

    fn login_hints(&self, _at: &Installation) -> (String, String) {
        ("KIKITA".into(), "logon.example-server.ru".into())
    }

    fn requested_speech(&self) -> Option<&'static str> {
        self.script.requested_speech
    }

    fn default_speech(&mut self, system: &str) {
        self.system_speech(system);
    }

    #[cfg(test)]
    fn set_running(&mut self, running: bool) {
        self.running = running;
    }
}

impl Sim {
    fn size_known(&self) -> bool {
        !matches!(self.script.net, Net::Unknown)
    }

    fn receive(&mut self, item: &str, left: u64) -> Chunk {
        self.ticks += 1;
        /* на медленной сети обрыв приходит посреди файла */
        let now = !matches!(self.script.net, Net::Slow) || self.ticks.is_multiple_of(2);
        if item == self.script.drops.0 && self.drops > 0 && now {
            self.drops -= 1;
            return Chunk::Drop;
        }
        let bytes = match self.script.net {
            Net::Normal => 4_000_000,
            Net::Slow => 200_000,
            Net::Stall if (6..90).contains(&self.ticks) => return Chunk::Stall,
            Net::Stall | Net::Unknown => 900_000,
        };
        Chunk::Data(bytes.min(left))
    }

    fn model_check_fails(&mut self) -> bool {
        std::mem::take(&mut self.model_check_fails)
    }
}

impl Store {
    /// Магазин состояния поверх имитации.
    pub fn simulated(script: Scenario, catalog: &'static Catalog, clock: fn() -> u32) -> Store {
        Store::new(Box::new(Sim::new(script)), catalog, clock)
    }

    pub fn scenario(name: &str, clock: fn() -> u32) -> Store {
        Store::simulated(scenario(name), &CATALOG, clock)
    }
}
