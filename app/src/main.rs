//! Окно Kikita WoW Addon Manager: настоящее ядро; имитация — только по ключу `--mock`.
#![windows_subsystem = "windows"]

mod args;
mod controller;
mod controller_removal;
mod fatal;
mod icons;
mod model;
mod platform;
mod png;
mod prefs;
mod relaunch;

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{ComponentHandle, Timer};

use kikita_game::platform::{Platform, System};
use kikita_net::github::Endpoints;
use kikita_net::http::{Config, HostPolicy, ProxyMode};
use kikita_net::selfupdate::{self, Startup as Started, Trial, Updater};
use kikita_net::versions;

use controller::{Controller, Start};
use fatal::Fatal;
use kikita_voice::Places;
use model::autostart::{FileStartup, Startup};
use model::data::{ADDONS, CATALOG};
use model::env::ProgramEvent;
use model::i18n::Lang;
use model::real::{
    Bundled, LoginSetup, ModuleSetup, Options, OwnFiles, ProgramSetup, Real, Roots, Wake,
};
use model::store::Store;
use platform::tray::{Click, Tray};

slint::include_modules!();

mod bundled {
    include!(concat!(env!("OUT_DIR"), "/bundled.rs"));
}

/// Тема и язык системы, значок окна по теме панели задач.
fn sync_system(ui: &AppWindow, c: &Rc<RefCell<Controller>>, panel: Option<bool>) {
    /* вызов может прийти во время действия: тогда следующий обновит */
    let Ok(mut c) = c.try_borrow_mut() else {
        return;
    };
    if cfg!(windows) {
        c.set_system_light(platform::system_light());
    }
    c.set_system_lang(system_lang());
    let light = panel
        .or_else(platform::panel_light)
        .unwrap_or_else(|| c.system_light());
    if !icons::apply(ui.window(), light) {
        /* до появления окна это ожидаемо: повтор по его событиям */
        c.note_icon_missing();
    }
}

fn system_lang() -> Lang {
    Lang::from_tag(&platform::ui_language())
}

fn after(ms: u64, f: impl FnOnce() + 'static) {
    Timer::single_shot(Duration::from_millis(ms), f);
}

/// Последовательность действий для замеров и снимков.
fn demo(kind: &str, c: &Rc<RefCell<Controller>>) {
    let steps: Vec<(&'static str, &'static str)> = match kind {
        "install" => vec![("install-all", "")],
        "install-one" => vec![("install", "")],
        "speech" => vec![("speech-pick", "es")],
        /* крестик при включённом модуле */
        "hide" => vec![("quit", "")],
        "start" => vec![("module-start", "")],
        /* список к этому времени уже составлен */
        "wipe" => vec![
            ("wipe", ""),
            ("wipe-run", ""),
            ("wipe-run", ""),
            ("wipe-run", ""),
        ],
        _ => {
            let mut v = vec![
                ("open", "voice"),
                ("open", "who"),
                ("open", "inventory"),
                ("open", "center"),
                ("open", "ui"),
                ("open", "login"),
                ("filter", "1"),
                ("filter", "2"),
                ("filter", "0"),
                ("journal", ""),
                ("journal", ""),
            ];
            v.extend([("add-folder", ""), ("close-dialog", "")]);
            v.extend([
                ("settings", ""),
                ("settings", ""),
                ("lang-menu", ""),
                ("escape", ""),
                ("toggle-theme", ""),
                ("toggle-theme", ""),
                ("open", "voice"),
            ]);
            v
        }
    };
    for (i, (name, arg)) in steps.into_iter().enumerate() {
        let c = Rc::downgrade(c);
        after(1200 + 400 * i as u64, move || {
            if let Some(c) = c.upgrade() {
                c.borrow_mut().run(name, arg);
            }
        });
    }
}

/// «Обновить всё», когда проверка закончилась и есть что обновлять.
fn update_when_ready(c: std::rc::Weak<RefCell<Controller>>, tries: u32) {
    after(200, move || {
        let Some(shared) = c.upgrade() else { return };
        let ready = {
            let controller = shared.borrow();
            let store = &controller.store;
            store.busy.is_none() && (store.program_in_all() || !store.bulk_ids().is_empty())
        };
        if ready {
            shared.borrow_mut().run("install-all", "");
        } else if tries > 0 {
            update_when_ready(c, tries - 1);
        }
    });
}

/// Ярлык «запустить игру»: ждём, пока прочитаются игра и профиль. Если вход не
/// настроен или игра уже открыта, остаётся просто окно.
fn launch_when_ready(c: std::rc::Weak<RefCell<Controller>>, tries: u32) {
    after(200, move || {
        let Some(shared) = c.upgrade() else { return };
        let ready = shared.borrow().store.launch_by_link();
        match ready {
            Some(true) => shared.borrow_mut().run("launch", ""),
            None if tries > 0 => launch_when_ready(c, tries - 1),
            _ => {}
        }
    });
}

fn snapshot(window: &slint::Window, path: &std::path::Path) -> Result<(), String> {
    let buffer = window.take_snapshot().map_err(|e| e.to_string())?;
    let data = png::encode(buffer.width(), buffer.height(), buffer.as_bytes());
    std::fs::write(path, data).map_err(|e| e.to_string())
}

/// Метка сквозной проверки в конце своего EXE; в обычной сборке её нет.
fn test_mark(name: &str) -> Option<String> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let bytes = std::fs::read(std::env::current_exe().ok()?).ok()?;
    let tail = &bytes[bytes.len().saturating_sub(64)..];
    let at = tail
        .windows(name.len())
        .rposition(|w| w == name.as_bytes())?;
    String::from_utf8(tail[at + name.len()..].to_vec()).ok()
}

fn current_version() -> String {
    test_mark("KKVERSION:").unwrap_or_else(|| env!("CARGO_PKG_VERSION").into())
}

/// Чем закончился запуск обновления программы.
#[derive(Default)]
struct Update {
    /// Новая версия на пробе: подтвердить после показа окна.
    trial: Option<Trial>,
    rolled_back: bool,
}

fn main() -> ExitCode {
    let argv: Vec<OsString> = std::env::args_os().skip(1).collect();
    let exe = std::env::current_exe().ok();
    let mut update = Update::default();
    /* первым делом: служебные запуски самообновления */
    if let Some(exe) = &exe {
        match selfupdate::startup(&Updater::new(exe.clone()), &argv) {
            Started::Exit(code) => return ExitCode::from(u8::try_from(code).unwrap_or(1)),
            Started::Restarting(handoff) => {
                std::mem::forget(handoff);
                return ExitCode::SUCCESS;
            }
            Started::Trial(trial) => {
                if test_mark("KKVERSION:").as_deref() == Some("crash") {
                    return ExitCode::FAILURE;
                }
                update.trial = Some(trial);
            }
            Started::RolledBack { .. } => update.rolled_back = true,
            Started::Normal => {}
        }
    }
    let restored = exe
        .as_deref()
        .and_then(|exe| relaunch::restore(exe, &argv, update.trial.is_some()));
    let line: Vec<String> = restored.unwrap_or_else(|| {
        argv.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .filter(|a| !a.starts_with("--kikita-update-"))
            .collect()
    });
    let watched = update.trial.is_some() && relaunch::watched(&argv);
    let parsed = args::parse(line.iter().cloned());
    let (lang, light, shot, exit_after) = match &parsed {
        Ok(a) => (a.lang, a.light, a.shot.clone(), a.exit_after),
        Err(_) => (None, None, None, None),
    };
    let result = parsed
        .map_err(Fatal::from)
        .and_then(|args| run(args, line, update));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            /* новая версия без окна — помощник сразу вернёт прежнюю */
            if !watched {
                fatal::show(
                    &error,
                    lang.unwrap_or_else(system_lang),
                    light.unwrap_or_else(platform::system_light),
                    shot,
                    exit_after,
                );
            }
            ExitCode::FAILURE
        }
    }
}

fn run(args: args::Args, line: Vec<String>, update: Update) -> Result<(), Fatal> {
    let forced = args.light.is_some();
    let data = (!args.mock)
        .then(|| data_dir(args.data.clone()))
        .transpose()?;
    let program = program_setup(args.sources.as_deref(), line)?;
    /* с заданной папкой настоящие данные пользователя не трогаются */
    let isolated = args.data.is_some();
    let removal = removal_roots(isolated);
    let repository = program.sources.repository.clone();
    let author = program.sources.author.clone();
    let support = program.sources.support.clone();
    let contact = program.sources.contact.clone();
    /* вторая копия только показывает уже открытое окно */
    let instance = match &data {
        Some(dir) => match platform::Instance::acquire(dir) {
            Ok(Some(instance)) => Some(instance),
            Ok(None) => return Ok(()),
            Err(platform::Taken::Hung) => return Err(Fatal::Hung),
            Err(platform::Taken::NoAccess(e)) => return Err(Fatal::Data(dir.clone(), e)),
        },
        None => None,
    };
    /* имитация ничего не читает и не запоминает */
    let prefs_dirs: Vec<PathBuf> = data.iter().cloned().collect();
    let mode = match args.light {
        Some(true) => prefs::Mode::Light,
        Some(false) => prefs::Mode::Dark,
        None => prefs::Mode::parse(&prefs::load(&prefs_dirs, prefs::THEME)),
    };

    let ui = AppWindow::new()?;
    let mut store = match data {
        Some(data) => {
            let weak = ui.as_weak();
            let wake: Wake = Arc::new(move || {
                let _ = weak.upgrade_in_event_loop(|ui| {
                    ui.invoke_shell("wake".into(), "".into());
                });
            });
            let dir = data.clone();
            real_store(data, args.game.clone(), removal, isolated, wake, program)
                .map_err(|e| Fatal::Data(dir, e))?
        }
        None => Store::scenario(&args.scenario, platform::local_seconds),
    };
    let tag = platform::ui_language();
    store.default_speech(tag.split(['-', '_', '.']).next().unwrap_or(""));
    /* окно показывается сразу, поиск идёт в фоне */
    store.open();
    let lang_forced = args.lang.is_some();
    let lang_choice = args
        .lang
        .or_else(|| prefs::parse_lang(&prefs::load(&prefs_dirs, prefs::LANGUAGE)));
    let start = Start {
        mode,
        forced,
        system_light: platform::system_light(),
        lang_choice,
        lang_forced,
        system_lang: system_lang(),
        simulated: args.mock,
        prefs: prefs_dirs,
        repository,
        author,
        support,
        contact,
    };
    let controller = Controller::new(&ui, store, start);
    let weak = ui.as_weak();
    /* снимок не должен оставлять значок у часов */
    let tray = args.shot.is_none().then(|| {
        Tray::new(move |click| {
            let _ = weak.upgrade_in_event_loop(move |ui| {
                let (name, arg) = match click {
                    Click::Open => ("tray-open", 0),
                    Click::Item(i) => ("tray-stop", i),
                    Click::Exit => ("tray-exit", 0),
                };
                ui.invoke_shell(name.into(), arg.to_string().into());
            });
        })
    });
    let tray = tray.flatten();
    /* без значка свёрнутой открываться некуда */
    let hidden = args.autostart && args.minimized && tray.is_some();
    controller.borrow_mut().attach_tray(tray, hidden);
    let c = controller.clone();
    ui.on_shell(move |name, arg| c.borrow_mut().run(&name, &arg));
    /* Alt+F4 и закрытие с панели задач — как крестик */
    let c = controller.clone();
    ui.window().on_close_requested(move || {
        if let Ok(mut c) = c.try_borrow_mut() {
            c.run("quit", "");
        }
        slint::CloseRequestResponse::KeepWindowShown
    });
    {
        let mut c = controller.borrow_mut();
        c.render();
        if let Some(id) = &args.select {
            c.run("open", id);
        }
    }
    ui.window().set_size(slint::LogicalSize::new(
        args.size.0 as f32,
        args.size.1 as f32,
    ));

    let weak = Rc::downgrade(&controller);
    let icon_ui = ui.as_weak();
    ui.window().on_winit_window_event(move |_, event| {
        /* значок и рамка ставятся, когда окно уже есть, и заново после пересоздания */
        if let Some(ui) = icon_ui.upgrade()
            && icons::pending(ui.window())
        {
            let _ = icon_ui.upgrade_in_event_loop(|ui| ui.invoke_system_changed());
        }
        match event {
            /* игрок вернулся в окно: один вопрос, не открыта ли игра */
            winit::event::WindowEvent::Focused(true) => {
                if let Some(c) = weak.upgrade()
                    && let Ok(mut c) = c.try_borrow_mut()
                {
                    c.focused();
                }
            }
            winit::event::WindowEvent::ThemeChanged(theme) => {
                if let Some(c) = weak.upgrade()
                    && let Ok(mut c) = c.try_borrow_mut()
                {
                    c.set_system_light(*theme == winit::window::Theme::Light);
                }
                if let Some(ui) = icon_ui.upgrade() {
                    ui.invoke_system_changed();
                }
            }
            winit::event::WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(ui) = icon_ui.upgrade() {
                    ui.invoke_system_changed();
                }
            }
            _ => {}
        }
        EventResult::Propagate
    });
    let weak = ui.as_weak();
    let c = controller.clone();
    let panel = args.panel;
    ui.on_system_changed(move || {
        if let Some(ui) = weak.upgrade() {
            sync_system(&ui, &c, panel);
        }
    });
    let weak = ui.as_weak();
    platform::watch_theme(move || {
        let _ = weak.upgrade_in_event_loop(|ui| ui.invoke_system_changed());
    });
    if !hidden {
        ui.show()?;
    }
    if let Some(instance) = &instance {
        let weak = ui.as_weak();
        instance.on_show(move |ack| {
            let _ = weak.upgrade_in_event_loop(move |ui| {
                ui.invoke_shell("tray-open".into(), "".into());
                platform::acknowledge(ack);
            });
        });
    }

    if !hidden {
        controller::dress(&ui)?;
    }

    let weak = ui.as_weak();
    let c = controller.clone();
    let maximized = args.maximized;
    let open = args.open.clone();
    let kind = args.demo.clone();
    let real = !args.mock;
    let launch = args.launch_game;
    after(0, move || {
        let Some(ui) = weak.upgrade() else { return };
        /* окно открылось: новая версия годится, прежнюю можно не возвращать */
        let mut events = Vec::new();
        if let Some(trial) = update.trial {
            let version = current_version();
            match trial.confirm() {
                Ok(()) => {
                    /* возврата уже не будет: аргументы перезапуска не нужны */
                    if let Ok(exe) = std::env::current_exe() {
                        let _ = std::fs::remove_file(relaunch::path(&exe));
                    }
                    events.push(ProgramEvent::Updated(version));
                }
                Err(e) => {
                    /* помощник вернёт прежнюю версию: очередь и установка — за ней */
                    eprintln!("обновление не подтверждено: {e}");
                    let _ = slint::quit_event_loop();
                    return;
                }
            }
        }
        if update.rolled_back {
            events.push(ProgramEvent::RolledBack);
        }
        if real {
            let mut c = c.borrow_mut();
            c.program(events);
        }
        if let Some(light) = platform::decorate(ui.window()) {
            c.borrow_mut().set_system_light(light);
        }
        if maximized {
            ui.window().set_maximized(true);
        }
        if let Some(open) = open {
            let c = c.clone();
            let wait = if ["speech", "profile", "confirm", "tip-mark", "report"]
                .contains(&open.as_str())
                || open.starts_with("wipe")
            {
                1200
            } else {
                0
            };
            after(wait, move || {
                let mut c = c.borrow_mut();
                match open.as_str() {
                    "confirm" => c.run("confirm", "delete-profile"),
                    "wipe-addon" => c.run("remove-addon", ""),
                    "language" => c.run("lang-menu", ""),
                    /* только для снимков: на настоящих данных ничего не меняет */
                    "card" => c.run("open-current", ""),
                    "details" => c.show_details(),
                    "tip-mark" => c.hover(272.0, 441.0),
                    "tip-lang" => c.hover(811.0, 18.0),
                    "games" => c.run("folder", ""),
                    "speech" => c.run("speech-menu", ""),
                    other => c.run(other, ""),
                }
            });
        }
        if launch {
            launch_when_ready(Rc::downgrade(&c), 300);
        }
        if let Some(kind) = kind {
            if kind == "update-all" {
                update_when_ready(Rc::downgrade(&c), 300);
            } else {
                demo(&kind, &c);
            }
        }
    });

    if let Some(path) = args.shot.clone() {
        let weak = ui.as_weak();
        after(args.shot_after, move || {
            if let Some(ui) = weak.upgrade() {
                if let Err(e) = snapshot(ui.window(), &path) {
                    eprintln!("Снимок не сохранён: {e}");
                }
                let _ = ui.hide();
            }
            let _ = slint::quit_event_loop();
        });
    }
    if let Some(ms) = args.exit_after {
        after(ms, || {
            let _ = slint::quit_event_loop();
        });
    }
    /* спрятанное окно не завершает программу: выходим только по просьбе */
    slint::run_event_loop_until_quit()?;
    let _ = ui.hide();
    if let Some(instance) = &instance {
        instance.closing();
    }
    /* загрузка приостанавливается, начатая замена доводится до конца */
    let mut c = controller.borrow_mut();
    c.attach_tray(None, true);
    c.store.shutdown();
    Ok(())
}

/// Настройки: заданная папка, иначе рядом с программой или в папке пользователя.
fn data_dir(given: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(dir) = given {
        return Ok(dir);
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let beside = exe.parent().ok_or("нет папки программы")?;
    let user = System.user_data_dir().map_or_else(
        |_| beside.to_path_buf(),
        |d| d.join("KikitaWoWAddonManager"),
    );
    Ok(kikita_game::settings::choose_dir(beside, &user))
}

/// Каталог, ключи и замена собственного EXE. Без ключей в `sources.json` всё это молчит.
fn program_setup(
    sources: Option<&std::path::Path>,
    args: Vec<String>,
) -> Result<ProgramSetup, String> {
    let text = match sources {
        Some(file) => std::fs::read_to_string(file).map_err(|e| e.to_string())?,
        None => versions::SHIPPED_SOURCES.into(),
    };
    Ok(ProgramSetup {
        sources: versions::Settings::parse(&text).map_err(|e| e.to_string())?,
        updater: std::env::current_exe().ok().map(Updater::new),
        version: current_version(),
        args,
    })
}

/// Что полное удаление берёт помимо игр и нынешней папки настроек.
fn removal_roots(given: bool) -> Roots {
    let exe = std::env::current_exe().ok();
    let user = System.user_data_dir().ok().filter(|_| !given);
    Roots {
        data: user
            .iter()
            .map(|d| d.join("KikitaWoWAddonManager"))
            .collect(),
        voice: user.iter().map(|d| d.join("KikitaWoWVoice")).collect(),
        /* при проверке с отдельной папкой данных программа себя не удаляет */
        own: exe
            .clone()
            .filter(|_| !given && cfg!(windows))
            .map(|exe| OwnFiles {
                exe,
                shortcuts: platform::shortcut_dirs(),
            }),
        exe,
        outside: Vec::new(),
    }
}

/// Модуль Voice: с отдельной папкой данных прежние настройки не переносятся.
fn modules(data: &std::path::Path, isolated: bool) -> Vec<ModuleSetup> {
    let exe = std::env::current_exe().ok();
    let program = exe.as_deref().and_then(std::path::Path::parent);
    ADDONS
        .iter()
        .filter(|a| a.module.is_some())
        .map(|a| ModuleSetup {
            id: a.id,
            places: match program.filter(|_| !isolated) {
                Some(program) => Places::new(data, program),
                None => Places {
                    data: data.to_path_buf(),
                    old: Vec::new(),
                },
            },
            backend: Arc::new(kikita_voice::system_backend),
        })
        .collect()
}

/// Настоящий реестр — только без отдельной папки данных.
fn startup(data: &std::path::Path, isolated: bool) -> Option<Arc<dyn Startup>> {
    let exe = std::env::current_exe().ok()?;
    if isolated {
        return Some(Arc::new(FileStartup {
            file: data.join("autostart.txt"),
            exe,
        }));
    }
    #[cfg(windows)]
    return Some(Arc::new(platform::Registry { exe }));
    #[cfg(not(windows))]
    None
}

fn real_store(
    data: PathBuf,
    game: Option<PathBuf>,
    removal: Roots,
    isolated: bool,
    wake: Wake,
    program: ProgramSetup,
) -> Result<Store, String> {
    /* местный сервер допустим только для своего каталога из проверки */
    let mut http = Config::default();
    if program
        .sources
        .catalog
        .iter()
        .any(|u| u.starts_with("http://127.0.0.1:"))
        && cfg!(debug_assertions)
    {
        http.hosts = HostPolicy {
            hosts: vec!["127.0.0.1".into()],
            allow_plain_loopback: true,
        };
        http.proxy = ProxyMode::Direct;
    }
    let real = Real::new(Options {
        program,
        bundled: bundled::BUNDLED
            .iter()
            .map(|&(folder, version, archive)| Bundled {
                folder,
                version,
                archive,
            })
            .collect(),
        modules: modules(&data, isolated),
        startup: startup(&data, isolated),
        wake: Some(wake),
        /* с отдельной папкой данных ни паролей, ни окна игры программа не трогает */
        login: if isolated {
            LoginSetup::off()
        } else {
            let exe = std::env::current_exe().ok();
            LoginSetup::system(
                exe.as_deref()
                    .and_then(std::path::Path::parent)
                    .map(Into::into),
            )
        },
        data,
        game,
        platform: Arc::new(System),
        endpoints: Endpoints::default(),
        http,
        browse: platform::browse_folder,
        start: platform::start_game,
        removal,
    })?;
    Ok(Store::new(
        Box::new(real),
        &CATALOG,
        platform::local_seconds,
    ))
}
