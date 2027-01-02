//! Настоящее ядро поверх местного сервера и поддельной игры во временной папке.

use std::io::Write;
use std::sync::atomic::AtomicUsize;

use kikita_game::client::{RegistryHint, Version};
use kikita_game::platform::{PlatformResult, Process, System};
use sha2::{Digest, Sha256};

use kikita_game::uninstall::{Reason, Step};

use super::*;
use crate::model::data::CATALOG;
use crate::model::env::Scope;
use crate::model::store::Phase;
use crate::model::store::{Action, Busy, JobStatus, Store};

#[path = "../../../../crates/net/tests/common/mod.rs"]
mod server;
pub(super) use server::{Reply, Server};

/// Настройки настоящего режима для поддельной игры без сети.
pub(super) fn options(w: &World) -> Options {
    Options {
        data: w.data.clone(),
        game: Some(w.game.clone()),
        platform: Arc::new(Fake {
            running: w.running.clone(),
            panics: false,
            game: w.game.clone(),
        }),
        endpoints: Endpoints {
            api: "http://127.0.0.1:1".into(),
            web: "http://127.0.0.1:1".into(),
        },
        http: server::config(),
        browse: || None,
        start: fake_start,
        removal: Roots::default(),
        bundled: Vec::new(),
        modules: Vec::new(),
        startup: None,
        wake: None,
        login: LoginSetup::off(),
        program: ProgramSetup::off(),
    }
}

/// Настоящая система, но запущенность игры задаётся тестом.
pub(super) struct Fake {
    running: Arc<AtomicBool>,
    panics: bool,
    game: PathBuf,
}

impl Platform for Fake {
    fn file_version(&self, exe: &Path) -> PlatformResult<Option<Version>> {
        System.file_version(exe)
    }
    fn processes(&self) -> PlatformResult<Vec<Process>> {
        assert!(!self.panics, "проверка паники рабочего потока");
        Ok(if self.running.load(Ordering::SeqCst) {
            vec![Process {
                pid: 7,
                name: "Wow.exe".into(),
                exe: Some(self.game.join("Wow.exe")),
            }]
        } else {
            Vec::new()
        })
    }
    fn registry_paths(&self, _: &[RegistryHint]) -> PlatformResult<Vec<PathBuf>> {
        Ok(Vec::new())
    }
    fn shortcut_targets(&self) -> PlatformResult<Vec<PathBuf>> {
        Ok(Vec::new())
    }
    fn fixed_drives(&self) -> PlatformResult<Vec<PathBuf>> {
        Ok(Vec::new())
    }
    fn skip_dirs(&self) -> &[&str] {
        &[]
    }
    fn free_space(&self, _: &Path) -> PlatformResult<u64> {
        Ok(u64::MAX)
    }
    fn volume_present(&self, _: &Path) -> bool {
        true
    }
    fn user_data_dir(&self) -> PlatformResult<PathBuf> {
        System.user_data_dir()
    }
}

pub(super) struct World {
    pub(super) root: PathBuf,
    pub(super) game: PathBuf,
    pub(super) data: PathBuf,
    pub(super) running: Arc<AtomicBool>,
}

impl World {
    pub(super) fn new(name: &str) -> World {
        let root = std::env::temp_dir().join(format!("kikita-real-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        World::at(root)
    }

    fn at(root: PathBuf) -> World {
        let (game, data) = (root.join("game"), root.join("data"));
        fs::create_dir_all(game.join("Data")).unwrap();
        fs::write(game.join("Data/common.MPQ"), "").unwrap();
        fs::write(game.join("Wow.exe"), "").unwrap();
        World {
            game: platform::canonical(&game).unwrap(),
            root,
            data,
            running: Arc::default(),
        }
    }

    fn addon(&self, folder: &str) -> PathBuf {
        self.game.join("Interface/AddOns").join(folder)
    }

    pub(super) fn put_old(&self, folder: &str, version: &str) {
        let dir = self.addon(folder);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{folder}.toc")), toc(version)).unwrap();
        fs::write(dir.join("Core.lua"), "-- old").unwrap();
    }

    pub(super) fn version(&self, folder: &str) -> Option<String> {
        let text = fs::read(self.addon(folder).join(format!("{folder}.toc"))).ok()?;
        kikita_game::toc_version(&String::from_utf8_lossy(&text))
    }

    fn store(&self, server: &str, panics: bool) -> Store {
        let mut http = server::config();
        http.response_timeout = Duration::from_secs(5);
        http.idle_timeout = Duration::from_secs(5);
        let real = Real::new(Options {
            data: self.data.clone(),
            game: Some(self.game.clone()),
            platform: Arc::new(Fake {
                running: self.running.clone(),
                panics,
                game: self.game.clone(),
            }),
            endpoints: Endpoints {
                api: server.into(),
                web: server.into(),
            },
            http,
            browse: || None,
            start: fake_start,
            removal: Roots::default(),
            bundled: Vec::new(),
            modules: Vec::new(),
            startup: None,
            wake: None,
            login: LoginSetup::off(),
            program: ProgramSetup::off(),
        })
        .unwrap();
        let mut store = Store::new(Box::new(real), &CATALOG, || 0);
        store.open();
        store
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn toc(version: &str) -> String {
    format!("## Interface: 30300\n## Version: {version}\nCore.lua\n")
}

pub(super) fn zip_of(folder: &str, version: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    /* большой файл, чтобы загрузку можно было застать на середине */
    let filler = vec![b'-'; 400_000];
    let core = [b"-- new\n".to_vec(), filler].concat();
    for (name, data) in [
        (format!("{folder}/{folder}.toc"), toc(version).into_bytes()),
        (format!("{folder}/Core.lua"), core),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(&data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// Сервер с релизом 2.0.0 каждого аддона каталога; `slow` — пауза между порциями.
pub(super) fn releases(slow: Arc<AtomicUsize>) -> Server {
    let address: Arc<Mutex<String>> = Arc::default();
    let own = address.clone();
    let server = Server::start(move |seen| {
        let shipped = catalog::parse(catalog::SHIPPED).unwrap();
        let url = lock(&own).clone();
        for addon in &shipped {
            let asset = &addon.builds[0].asset;
            let data = zip_of(&addon.folder, "2.0.0");
            if seen
                .path
                .starts_with(&format!("/repos/{}/releases", addon.repo))
            {
                let sha: String = Sha256::digest(&data)
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                let body = json!([{"draft": false, "tag_name": "v2.0.0", "assets": [{
                    "name": asset,
                    "browser_download_url":
                        format!("{url}/{}/releases/download/v2.0.0/{asset}", addon.repo),
                    "digest": format!("sha256:{sha}"),
                    "size": data.len(),
                }]}]);
                return Reply::new(200, body.to_string());
            }
            if seen
                .path
                .starts_with(&format!("/{}/releases/download/", addon.repo))
            {
                let mut reply = Reply::file(seen, &data, "\"tag\"");
                let ms = slow.load(Ordering::SeqCst) as u64;
                if ms > 0 {
                    reply.slow = Some((20_000, Duration::from_millis(ms)));
                }
                return reply;
            }
        }
        Reply::new(404, "")
    });
    lock(&address).clone_from(&server.url);
    server
}

/// Крутит таймеры окна, пока условие не выполнится.
pub(super) fn until(s: &mut Store, what: &str, done: impl Fn(&Store) -> bool) {
    let start = Instant::now();
    let mut queue = s.take_timers();
    while !done(s) {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "не дождались: {what}"
        );
        if queue.is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        } else {
            let t = queue.remove(0);
            std::thread::sleep(Duration::from_millis(t.ms.min(5)));
            s.fire(t.epoch, t.event);
        }
        queue.extend(s.take_timers());
    }
    queue.into_iter().for_each(|t| s.later(t.ms, t.event));
}

pub(super) fn checked(s: &mut Store) {
    until(s, "проверку", |s| s.checked && s.busy.is_none());
}

const WHO: &str = "KikitaWoWWhoFilter";

#[test]
fn installs_and_updates_everything_but_program_modules() {
    let world = World::new("install");
    world.put_old(WHO, "1.0.0");
    let server = releases(Arc::default());
    let mut s = world.store(&server.url, false);
    checked(&mut s);
    assert_eq!(s.bulk_ids(), ["who"], "сначала обновление");
    for a in &s.addons {
        assert_eq!(a.excluded, matches!(a.id, "voice" | "login"), "{}", a.id);
    }
    s.install(&["who"]).unwrap();
    until(&mut s, "обновление", |s| s.busy.is_none());
    assert_eq!(world.version(WHO).as_deref(), Some("2.0.0"));
    assert!(s.bulk_ids().is_empty());
    s.install(&["inventory", "center", "ui"]).unwrap();
    until(&mut s, "установку", |s| s.busy.is_none());
    assert_eq!((s.queue.done, s.queue.failed), (3, 0));
    assert!(!world.data.join(QUEUE).exists());
    assert!(world.version("KikitaWoWUI").is_some());
    assert!(world.version("KikitaWoWVoiceInput").is_none());
}

#[test]
fn cancel_removes_the_partial_file_and_keeps_the_old_version() {
    let world = World::new("cancel");
    world.put_old(WHO, "1.0.0");
    let slow = Arc::new(AtomicUsize::new(200));
    let server = releases(slow);
    let mut s = world.store(&server.url, false);
    checked(&mut s);
    s.install(&["who"]).unwrap();
    until(&mut s, "данные", |s| {
        s.job_view("who").is_some_and(|v| v.done > 0)
    });
    s.cancel_install();
    assert_eq!(s.busy, None);
    until(&mut s, "отмену", |s| s.env.next_due().is_none());
    assert_eq!(world.version(WHO).as_deref(), Some("1.0.0"));
    let left: Vec<_> = fs::read_dir(world.data.join(DOWNLOADS))
        .unwrap()
        .flatten()
        .collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(!world.data.join(QUEUE).exists());
}

#[test]
fn late_cancel_still_shows_what_is_on_disk() {
    let world = World::new("late");
    world.put_old(WHO, "1.0.0");
    let server = releases(Arc::default());
    let mut s = world.store(&server.url, false);
    checked(&mut s);
    s.install(&["who"]).unwrap();
    until(&mut s, "данные", |s| s.can_cancel_install());
    /* окно ещё видит загрузку, а замена уже прошла */
    let start = Instant::now();
    while world.version(WHO).as_deref() != Some("2.0.0") {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
    s.cancel_install();
    until(&mut s, "покой", |s| s.env.next_due().is_none());
    assert_eq!(s.addons[1].installed.as_deref(), Some("2.0.0"));
}

#[test]
fn closing_suspends_the_download_and_the_next_start_continues() {
    let world = World::new("suspend");
    world.put_old(WHO, "1.0.0");
    let slow = Arc::new(AtomicUsize::new(200));
    let server = releases(slow.clone());
    let mut s = world.store(&server.url, false);
    checked(&mut s);
    s.install(&["who"]).unwrap();
    until(&mut s, "данные", |s| {
        s.job_view("who").is_some_and(|v| v.done > 0)
    });
    s.shutdown();
    drop(s);
    assert!(world.data.join(QUEUE).exists());
    let partial = fs::read_dir(world.data.join(DOWNLOADS))
        .unwrap()
        .flatten()
        .any(|e| e.path().extension().is_some_and(|x| x == "kkpart"));
    assert!(partial, "скачанное сохраняется");
    slow.store(0, Ordering::SeqCst);
    let mut s = world.store(&server.url, false);
    until(&mut s, "продолжение", |s| {
        s.queue.done == 1 && s.busy.is_none()
    });
    assert_eq!(world.version(WHO).as_deref(), Some("2.0.0"));
    assert!(
        server.requests().iter().any(|r| r.range().is_some()),
        "докачка, а не заново"
    );
    assert!(!world.data.join(QUEUE).exists());
}

#[test]
fn open_game_is_waited_for() {
    let world = World::new("running");
    world.put_old(WHO, "1.0.0");
    let server = releases(Arc::default());
    let mut s = world.store(&server.url, false);
    checked(&mut s);
    world.running.store(true, Ordering::SeqCst);
    s.install(&["who"]).unwrap();
    until(&mut s, "ожидание игры", |s| s.pending.is_some());
    assert_eq!(world.version(WHO).as_deref(), Some("1.0.0"));
    world.running.store(false, Ordering::SeqCst);
    until(&mut s, "установку после игры", |s| {
        s.pending.is_none() && s.busy.is_none() && s.queue.done == 1
    });
    assert_eq!(world.version(WHO).as_deref(), Some("2.0.0"));
}

#[test]
fn damaged_download_fails_one_addon_and_retry_works() {
    let world = World::new("partial");
    world.put_old(WHO, "1.0.0");
    let good = releases(Arc::default());
    let upstream = good.url.clone();
    let broken = Arc::new(AtomicBool::new(true));
    let flag = broken.clone();
    let mut s = world.store(&upstream, false);
    checked(&mut s);
    /* мусор на месте архива Who Filter: остальные ставятся */
    let downloads = world.data.join(DOWNLOADS);
    fs::create_dir_all(downloads.join("KikitaWoWWhoFilter-2.0.0.zip")).unwrap();
    flag.store(false, Ordering::SeqCst);
    s.install(&["who", "ui"]).unwrap();
    until(&mut s, "итог", |s| s.busy.is_none());
    assert_eq!((s.queue.done, s.queue.failed), (1, 1));
    assert_eq!(s.addons[1].job.as_ref().unwrap().status, JobStatus::Error);
    assert_eq!(world.version(WHO).as_deref(), Some("1.0.0"));
    fs::remove_dir(downloads.join("KikitaWoWWhoFilter-2.0.0.zip")).unwrap();
    s.retry();
    until(&mut s, "повтор", |s| s.busy.is_none());
    assert_eq!(world.version(WHO).as_deref(), Some("2.0.0"));
}

#[test]
fn no_server_keeps_installed_addons() {
    let world = World::new("offline");
    world.put_old(WHO, "1.0.0");
    let mut s = world.store("http://127.0.0.1:1", false);
    checked(&mut s);
    assert_eq!(s.addons[1].action, Action::Current);
    assert_eq!(s.addons[2].action, Action::Unavailable);
    assert!(s.banner().is_some());
}

#[test]
fn panic_in_worker_is_an_error_not_a_hang() {
    let world = World::new("panic");
    let server = releases(Arc::default());
    let mut s = world.store(&server.url, true);
    until(&mut s, "ошибку", |s| {
        s.incident.as_ref().is_some_and(|i| i.case == Case::U20)
    });
    assert_ne!(s.busy, Some(Busy::Installing));
    until(&mut s, "покой", |s| {
        s.busy.is_none() && s.env.next_due().is_none()
    });
}

const CHILD: &str = "KIKITA_TEST_CRASH_DIR";

/// Не тест сам по себе: процесс, который гибнет посреди замены.
#[test]
fn crash_child() {
    let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) else {
        return;
    };
    let world = World::at(root.clone());
    let archive = root.join("who.zip");
    let data = zip_of(WHO, "2.0.0");
    fs::write(&archive, &data).unwrap();
    let sha: String = Sha256::digest(&data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let platform = System;
    let mut installer = Installer::new(&CLIENTS[0], &platform);
    let renames = AtomicUsize::new(0);
    installer.fs = FsOps::with_hook(Arc::new(move |op, path| {
        /* прежняя версия уже отодвинута, новая ещё не на месте */
        if op == kikita_game::fsops::Op::Rename
            && path.components().any(|c| c.as_os_str() == "staging")
            && path.ends_with(WHO)
            && renames.fetch_add(1, Ordering::SeqCst) == 0
        {
            std::process::exit(7);
        }
        kikita_game::fsops::Fault::Pass
    }));
    let spec = AddonSpec::new(WHO, &format!("{WHO}.toc"));
    let result = installer.install(
        kikita_game::Request {
            game: &world.game,
            addon: &spec,
            archive: &archive,
            sha256: &sha,
            version: "2.0.0",
        },
        &AtomicBool::new(false),
    );
    /* сюда дойти не должны: папку мира убирает родитель */
    std::mem::forget(world);
    panic!("процесс не прерван: {result:?}");
}

#[test]
fn killed_process_is_recovered_at_the_next_start() {
    let world = World::new("crash");
    world.put_old(WHO, "1.0.0");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "model::real::tests::crash_child"])
        .env(CHILD, &world.root)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(7));
    assert_eq!(world.version(WHO), None, "аддона на месте нет");
    let server = releases(Arc::default());
    let mut s = world.store(&server.url, false);
    checked(&mut s);
    assert_eq!(world.version(WHO).as_deref(), Some("2.0.0"));
    assert!(s.journal.iter().any(|e| e.text.key == "case.z12"));
}

#[test]
fn lost_saved_folder_is_reported_and_searched_again() {
    let world = World::new("lost");
    let server = releases(Arc::default());
    let mut s = world.store(&server.url, false);
    checked(&mut s);
    drop(s);
    fs::remove_file(world.game.join("Data/common.MPQ")).unwrap();
    let real = Real::new(Options {
        data: world.data.clone(),
        game: None,
        platform: Arc::new(Fake {
            running: Arc::default(),
            panics: false,
            game: world.game.clone(),
        }),
        endpoints: Endpoints {
            api: server.url.clone(),
            web: server.url.clone(),
        },
        http: server::config(),
        browse: || None,
        start: fake_start,
        removal: Roots::default(),
        bundled: Vec::new(),
        modules: Vec::new(),
        startup: None,
        wake: None,
        login: LoginSetup::off(),
        program: ProgramSetup::off(),
    })
    .unwrap();
    let mut s = Store::new(Box::new(real), &CATALOG, || 0);
    assert!(s.game.valid, "прошлая папка показана сразу");
    s.open();
    until(&mut s, "поиск", |s| {
        !s.game.valid && !s.searching && s.busy.is_none()
    });
    assert!(s.journal.iter().any(|e| e.text.key == "log.searching"));
}

/// Настоящий GitHub и настоящая система: `cargo test -- --ignored live`.
#[test]
#[ignore = "нужна сеть"]
fn live_github_who_filter() {
    let world = World::new("live");
    let start = || {
        let real = Real::new(Options {
            data: world.data.clone(),
            game: Some(world.game.clone()),
            platform: Arc::new(System),
            endpoints: Endpoints::default(),
            http: http::Config::default(),
            browse: || None,
            start: fake_start,
            removal: Roots::default(),
            bundled: Vec::new(),
            modules: Vec::new(),
            startup: None,
            wake: None,
            login: LoginSetup::off(),
            program: ProgramSetup::off(),
        })
        .unwrap();
        let mut s = Store::new(Box::new(real), &CATALOG, || 0);
        s.open();
        checked(&mut s);
        s
    };
    let mut s = start();
    assert_eq!(s.addons[1].action, Action::Install);
    /* отмена раньше, чем пришли первые данные: кнопка здесь ещё недоступна */
    s.install(&["who"]).unwrap();
    s.env.send(Command::CancelInstall);
    s.drain_for_test();
    until(&mut s, "отмену", |s| s.env.next_due().is_none());
    assert_eq!(world.version(WHO), None, "отменено");
    drop(s);
    let mut s = start();
    s.install(&["who"]).unwrap();
    until(&mut s, "установку", |s| s.busy.is_none());
    let version = world.version(WHO).unwrap();
    println!("установлен Who Filter {version}");
    let toc_path = world.addon(WHO).join(format!("{WHO}.toc"));
    let text = fs::read_to_string(&toc_path).unwrap();
    fs::write(&toc_path, text.replace(&version, "0.0.1")).unwrap();
    drop(s);
    let mut s = start();
    assert_eq!(s.addons[1].action, Action::Update);
    s.install(&["who"]).unwrap();
    until(&mut s, "обновление", |s| s.busy.is_none());
    assert_eq!(world.version(WHO), Some(version));
    println!("обновлён с 0.0.1");
}

/// Игру не запускает: только отмечает, что и откуда запустили бы.
pub(super) fn fake_start(exe: &Path, dir: &Path) -> io::Result<()> {
    if dir.join("refuse").exists() {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    fs::write(dir.join("started"), text(exe))
}

impl World {
    /// Как обычный запуск: папка не задана, игры берутся из настроек и поиска.
    fn normal(&self) -> Store {
        let real = Real::new(Options {
            data: self.data.clone(),
            game: None,
            platform: Arc::new(Fake {
                running: self.running.clone(),
                panics: false,
                game: self.game.clone(),
            }),
            endpoints: Endpoints {
                api: "http://127.0.0.1:9".into(),
                web: "http://127.0.0.1:9".into(),
            },
            http: server::config(),
            browse: || None,
            start: fake_start,
            removal: Roots::default(),
            bundled: Vec::new(),
            modules: Vec::new(),
            startup: None,
            wake: None,
            login: LoginSetup::off(),
            program: ProgramSetup::off(),
        })
        .unwrap();
        let mut store = Store::new(Box::new(real), &CATALOG, || 0);
        store.open();
        store
    }

    fn saved(&self) -> Value {
        serde_json::from_slice(&fs::read(self.data.join("settings.json")).unwrap()).unwrap()
    }
}

/// Ждёт, пока задания рабочего потока не запишут настройки.
fn written(s: &mut Store, world: &World, what: &str, done: impl Fn(&Value) -> bool) {
    until(s, what, |_| {
        world.data.join("settings.json").exists() && done(&world.saved())
    });
}

#[test]
fn old_settings_are_read_and_names_and_removal_are_kept() {
    let world = World::new("games");
    let second = World::at(world.root.join("second"));
    fs::create_dir_all(&world.data).unwrap();
    /* файл самой первой версии: одна папка без клиента */
    let old = json!({"game": world.game, "theme": "dark"});
    fs::write(world.data.join("settings.json"), old.to_string()).unwrap();
    let mut s = world.normal();
    checked(&mut s);
    let first = text(&world.game);
    let other = text(&second.game);
    assert_eq!(s.game.path, first);
    s.set_game(&other).unwrap();
    until(&mut s, "вторую игру", |s| {
        s.game.path == other && s.checked && s.busy.is_none()
    });
    assert_eq!(s.installations.len(), 2);
    s.rename_game(&other, "Тестовый");
    written(&mut s, &world, "имя", |v| {
        v["names"][&other] == "Тестовый"
    });
    assert_eq!(world.saved()["selected"], 1);
    assert_eq!(world.saved()["theme"], "dark", "чужие поля не теряются");
    drop(s);

    let mut s = world.normal();
    checked(&mut s);
    assert_eq!(s.game.path, other, "последняя выбранная");
    assert_eq!(s.game_name(&other), "Тестовый");
    assert_eq!(s.installations.len(), 2);
    s.remove_game(&other).unwrap();
    written(&mut s, &world, "удаление", |v| {
        v["installs"].as_array().unwrap().len() == 1 && v["selected"] == 0
    });
    assert_eq!(s.installations.len(), 1);
    assert!(
        second.game.join("Wow.exe").exists(),
        "файлы игры не тронуты"
    );
    assert_eq!(world.saved()["removed"], json!([other]));
    drop(s);

    let mut s = world.normal();
    checked(&mut s);
    assert_eq!(s.installations.len(), 1);
    s.set_game(&other).unwrap();
    written(&mut s, &world, "возврат", |v| {
        v["removed"] == json!([])
    });
}

#[test]
fn play_starts_the_found_exe_in_the_game_folder() {
    let world = World::new("play");
    let server = releases(Arc::default());
    let mut s = world.store(&server.url, false);
    checked(&mut s);
    s.play().unwrap();
    assert!(s.game.running, "кнопка скрыта сразу");
    let marker = world.game.join("started");
    until(&mut s, "запуск", |s| {
        marker.exists() && !s.game.running
    });
    let started = PathBuf::from(fs::read_to_string(&marker).unwrap());
    assert_eq!(started, world.game.join("Wow.exe"));

    fs::write(world.game.join("refuse"), "").unwrap();
    s.play().unwrap();
    until(&mut s, "сбой запуска", |s| {
        s.incident.as_ref().is_some_and(|i| i.case == Case::G1)
    });
    assert!(!s.game.running, "кнопка вернулась");
}

#[test]
fn open_game_is_not_started_twice_and_closing_returns_the_button() {
    let world = World::new("twice");
    let server = releases(Arc::default());
    let mut s = world.store(&server.url, false);
    checked(&mut s);
    world.running.store(true, Ordering::SeqCst);
    s.probe();
    until(&mut s, "открытую игру", |s| s.game.running);
    assert_eq!(s.banner(), None, "открытая игра — не предупреждение");
    assert!(!world.game.join("started").exists());
    world.running.store(false, Ordering::SeqCst);
    until(&mut s, "закрытие", |s| !s.game.running);
}

#[test]
fn a_game_started_by_the_player_is_selected_by_itself() {
    let world = World::new("detect");
    let mut s = world.normal();
    until(&mut s, "пустой поиск", |s| !s.searching);
    assert!(!s.game.valid);
    world.running.store(true, Ordering::SeqCst);
    until(&mut s, "запущенную игру", |s| s.game.valid);
    assert_eq!(s.game.path, text(&world.game));
}

/* ---------- Удаление: только временные папки этого теста ---------- */

fn put(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "x").unwrap();
}

/// Аддоны, их настройки, копии и чужое рядом.
fn furnished(name: &str) -> (World, Vec<PathBuf>, Vec<PathBuf>) {
    let w = World::new(name);
    for folder in ["KikitaWoWWhoFilter", "KikitaWoWInventory", "KikitaWoWUI"] {
        w.put_old(folder, "2.0.0");
    }
    let sv = w.game.join("WTF/Account/me/Realm/Hero/SavedVariables");
    let ours = vec![
        w.addon("KikitaWoWWhoFilter"),
        w.addon("KikitaWoWInventory"),
        w.addon("KikitaWoWUI"),
        sv.join("KikitaWoWWhoFilter.lua"),
        w.root.join("voice/models/ru/model.bin"),
    ];
    let keep = vec![
        w.addon("KikitaWoWWhoFilterPlus").join("a.lua"),
        sv.join("Foreign.lua"),
        w.game.join("Wow.exe"),
        w.root.join("voice/config.json"),
        w.root.join("app.exe"),
    ];
    ours[3..].iter().for_each(|p| put(p));
    keep.iter().filter(|p| !p.exists()).for_each(|p| put(p));
    (w, ours, keep)
}

fn removing(w: &World, server: &Server) -> Store {
    removing_with(w, server, None)
}

fn removing_with(w: &World, server: &Server, own: Option<OwnFiles>) -> Store {
    let mut http = server::config();
    http.response_timeout = Duration::from_secs(5);
    let real = Real::new(Options {
        data: w.data.clone(),
        game: Some(w.game.clone()),
        platform: Arc::new(Fake {
            running: w.running.clone(),
            panics: false,
            game: w.game.clone(),
        }),
        endpoints: Endpoints {
            api: server.url.clone(),
            web: server.url.clone(),
        },
        http,
        browse: || None,
        start: fake_start,
        removal: Roots {
            voice: vec![w.root.join("voice")],
            exe: Some(w.root.join("app.exe")),
            own,
            ..Roots::default()
        },
        bundled: Vec::new(),
        modules: Vec::new(),
        startup: None,
        wake: None,
        login: LoginSetup::off(),
        program: ProgramSetup::off(),
    })
    .unwrap();
    let mut store = Store::new(Box::new(real), &CATALOG, || 0);
    store.open();
    checked(&mut store);
    store
}

fn phase(s: &mut Store, want: Phase) {
    let what = format!("этап {want:?}");
    until(s, &what, |s| {
        s.removal.as_ref().is_some_and(|r| r.phase == want)
    });
}

#[test]
fn real_full_removal_waits_for_the_game_and_writes_nothing_back() {
    let (w, ours, keep) = furnished("wipe");
    let server = releases(Arc::default());
    let mut s = removing(&w, &server);
    s.open_removal(Scope::All).unwrap();
    phase(&mut s, Phase::Confirm);
    let plan = s.removal.as_ref().unwrap().plan.clone();
    let steps: Vec<_> = plan.rows.iter().map(|r| r.step).collect();
    assert_eq!(
        steps,
        [Step::Addons, Step::Settings, Step::Models, Step::Data]
    );
    assert_eq!(plan.remains, Some(text(&w.root.join("app.exe"))));

    w.running.store(true, Ordering::SeqCst);
    s.run_removal();
    phase(&mut s, Phase::Waiting);
    assert!(ours.iter().all(|p| p.exists()));
    assert!(!s.close_removal(), "отмена ожидания");
    assert!(s.removal.is_none());
    checked(&mut s);

    s.open_removal(Scope::All).unwrap();
    phase(&mut s, Phase::Confirm);
    s.run_removal();
    phase(&mut s, Phase::Waiting);
    w.running.store(false, Ordering::SeqCst);
    phase(&mut s, Phase::Done);
    assert!(ours.iter().all(|p| !p.exists()));
    assert!(keep.iter().all(|p| p.is_file()));
    assert!(s.removal.as_ref().unwrap().wiped);
    assert!(s.close_removal(), "программа закрывается");
    s.shutdown();
    assert!(!w.data.exists(), "настройки не записаны заново");
}

#[test]
fn real_one_addon_and_shared_part() {
    let (w, _, keep) = furnished("wipe-one");
    let server = releases(Arc::default());
    let mut s = removing(&w, &server);
    assert_eq!(s.open_removal(Scope::Addon("ui")), Err("err.needed"));
    let sv = w
        .game
        .join("WTF/Account/me/Realm/Hero/SavedVariables/KikitaWoWWhoFilter.lua");
    for (id, folder, leaves) in [
        ("who", "KikitaWoWWhoFilter", vec!["who"]),
        ("inventory", "KikitaWoWInventory", vec!["inventory", "ui"]),
    ] {
        s.open_removal(Scope::Addon(id)).unwrap();
        phase(&mut s, Phase::Confirm);
        assert_eq!(s.removal.as_ref().unwrap().plan.addons, leaves);
        s.run_removal();
        phase(&mut s, Phase::Done);
        assert!(!w.addon(folder).exists());
        assert!(!s.close_removal());
        checked(&mut s);
    }
    assert!(!w.addon("KikitaWoWUI").exists());
    assert!(sv.is_file(), "настройки остались");
    assert!(keep.iter().all(|p| p.is_file()));
    assert!(w.root.join("voice/models/ru/model.bin").is_file());
    assert!(w.data.join("settings.json").is_file());
}

/// Настройки уходят, только если в момент «Удалить» галочка стоит, сколько бы раз её ни щёлкали.
#[test]
fn real_settings_follow_the_checkbox() {
    for (clicks, gone) in [(0, false), (1, true), (2, false), (3, true)] {
        let (w, _, keep) = furnished(&format!("wipe-check-{clicks}"));
        let server = releases(Arc::default());
        let mut s = removing(&w, &server);
        let sv = w
            .game
            .join("WTF/Account/me/Realm/Hero/SavedVariables/KikitaWoWWhoFilter.lua");
        s.open_removal(Scope::Addon("who")).unwrap();
        phase(&mut s, Phase::Confirm);
        for _ in 0..clicks {
            s.toggle_removal_settings();
            phase(&mut s, Phase::Confirm);
        }
        let shown = crate::controller_removal::view(s.removal.as_ref().unwrap(), &|m| {
            m.render(crate::model::i18n::Lang::Ru)
        });
        assert_eq!(shown.data.checked, gone);
        s.run_removal();
        phase(&mut s, Phase::Done);
        assert!(!w.addon("KikitaWoWWhoFilter").exists());
        assert_eq!(!sv.exists(), gone, "щелчков: {clicks}");
        assert!(keep.iter().all(|p| p.is_file()));
        s.shutdown();
    }
}

#[cfg(windows)]
#[test]
fn real_partial_removal_can_be_repeated() {
    use std::os::windows::fs::OpenOptionsExt;
    let (w, ours, keep) = furnished("wipe-partial");
    let server = releases(Arc::default());
    let own = w.root.join("own & files");
    fs::create_dir_all(&own).unwrap();
    let (exe, link, beside) = (own.join("Kikita.exe"), own.join("K.lnk"), own.join("x.txt"));
    fs::write(&exe, "x").unwrap();
    fs::write(&beside, "x").unwrap();
    crate::platform::write_link(&link, &exe).unwrap();
    let files = OwnFiles {
        exe: exe.clone(),
        shortcuts: vec![own.clone()],
    };
    let mut s = removing_with(&w, &server, Some(files));
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(w.addon("KikitaWoWUI").join("Core.lua"))
        .unwrap();
    s.open_removal(Scope::All).unwrap();
    phase(&mut s, Phase::Confirm);
    s.run_removal();
    phase(&mut s, Phase::Partial);
    let r = s.removal.as_ref().unwrap();
    assert!(!r.wiped);
    assert!(r.left.iter().any(|l| l.2 == Reason::Busy));
    assert!(w.data.join("settings.json").is_file());
    assert!(link.is_file() && exe.is_file(), "программа остаётся целой");
    drop(held);
    /* сначала новый список, потом удаление */
    s.run_removal();
    phase(&mut s, Phase::Confirm);
    s.run_removal();
    phase(&mut s, Phase::Done);
    assert!(ours.iter().all(|p| !p.exists()));
    assert!(keep.iter().all(|p| p.is_file()));
    assert!(!link.exists() && exe.is_file(), "сам файл — после выхода");
    s.shutdown();
    let deadline = Instant::now() + Duration::from_secs(20);
    while exe.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!exe.exists() && beside.is_file());
}

#[path = "tests_module.rs"]
mod background;

#[path = "tests_login.rs"]
mod login_tests;
