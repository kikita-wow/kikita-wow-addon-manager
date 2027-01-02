//! Граница Voice на подменах: без микрофона, клавиш, сети и настоящих папок.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kikita_game::platform::{Platform, PlatformError, PlatformResult, Process};
use kikita_game::{Client, client::RegistryHint};
use kikita_net::models::ModelFile;
use kikita_voice::games::{self, Game};
use kikita_voice::migrate::migrate;
use kikita_voice::*;

const OK_SHA: &str = "2689367b205c16ce32ed4200942b8b8b1e262dfc70d9bc9fbc77c49699a4f1df";

fn temp() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "kikita-voice-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn set(id: &str) -> Model {
    Model {
        id: id.into(),
        version: 1,
        languages: vec![id.into()],
        min_engine: 0,
        archive: None,
        files: vec![ModelFile {
            name: "a.tzf".into(),
            size: 2,
            sha256: OK_SHA.into(),
            gzip: None,
        }],
    }
}

fn put(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("a.tzf"), "ok").unwrap();
}

#[derive(Default)]
struct Shared {
    other: AtomicBool,
    /// Загрузка идёт, пока не разрешат.
    hold: AtomicBool,
    /// Загрузка не замечает отмены.
    deaf: AtomicBool,
    panic_download: AtomicBool,
    dead: AtomicBool,
    starts: AtomicUsize,
    stops: AtomicUsize,
    downloaded: Mutex<Vec<String>>,
    language: Mutex<String>,
    signals: Mutex<Option<Signals>>,
}

struct Fake(Arc<Shared>);
struct Running(Arc<Shared>);

impl Session for Running {
    fn alive(&self) -> bool {
        !self.0.dead.load(SeqCst)
    }
    fn language(&self) -> String {
        self.0.language.lock().unwrap().clone()
    }
    fn set_language(&mut self, language: &str) -> Result<(), ErrorCode> {
        *self.0.language.lock().unwrap() = language.into();
        Ok(())
    }
    fn models_changed(&self) {}
    fn stop(self: Box<Self>) -> bool {
        self.0.stops.fetch_add(1, SeqCst);
        !self.0.dead.load(SeqCst)
    }
}

impl Backend for Fake {
    fn supported(&self) -> bool {
        true
    }
    fn other_running(&self) -> bool {
        self.0.other.load(SeqCst)
    }
    fn language(&self) -> Result<String, ErrorCode> {
        Ok(self.0.language.lock().unwrap().clone())
    }
    fn save_language(&self, language: &str) -> Result<(), ErrorCode> {
        *self.0.language.lock().unwrap() = language.into();
        Ok(())
    }
    fn reset_settings(&self) -> Result<(), ErrorCode> {
        *self.0.language.lock().unwrap() = "ru".into();
        Ok(())
    }
    fn model(&self, language: &str) -> Option<Model> {
        ["ru", "pl"].contains(&language).then(|| set(language))
    }
    fn models(&self) -> Vec<Model> {
        vec![set("ru"), set("pl")]
    }
    fn languages(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn download(
        &self,
        model: &Model,
        root: &Path,
        cancel: &Cancel,
        progress: &mut dyn FnMut(&Progress),
    ) -> Result<(), kikita_net::Error> {
        assert!(!self.0.panic_download.load(SeqCst), "сбой загрузки");
        progress(&Progress {
            done: 1,
            total: Some(2),
            speed: Some(7),
            ..Default::default()
        });
        while self.0.hold.load(SeqCst) {
            if !self.0.deaf.load(SeqCst) {
                cancel.check()?;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        cancel.check()?;
        put(&model.directory(root));
        self.0.downloaded.lock().unwrap().push(model.id.clone());
        Ok(())
    }
    fn start(&self, signals: Signals) -> Result<Box<dyn Session>, ErrorCode> {
        *self.0.signals.lock().unwrap() = Some(signals);
        self.0.starts.fetch_add(1, SeqCst);
        Ok(Box::new(Running(self.0.clone())))
    }
}

fn open(shared: &Arc<Shared>, data: &Path) -> (Voice, Receiver<Event>) {
    shared.language.lock().unwrap().clone_from(&"ru".into());
    let (tx, rx) = mpsc::channel();
    let places = Places {
        data: data.into(),
        old: Vec::new(),
    };
    let voice = Voice::spawn(Arc::new(Fake(shared.clone())), places, move |e| {
        let _ = tx.send(e);
    });
    (voice, rx)
}

fn wait(rx: &Receiver<Event>, want: Event) -> Vec<Event> {
    let mut seen = Vec::new();
    let until = Instant::now() + Duration::from_secs(5);
    while let Ok(event) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
        seen.push(event.clone());
        if event == want {
            return seen;
        }
    }
    panic!("нет {want:?}, было: {seen:?}");
}

#[test]
fn start_downloads_once_and_double_start_and_stop() {
    let (shared, data) = (Arc::new(Shared::default()), temp());
    let (voice, rx) = open(&shared, &data);
    voice.send(Command::Start);
    voice.send(Command::Start);
    let seen = wait(&rx, Event::State(State::Running));
    assert!(
        seen.iter()
            .any(|e| matches!(e, Event::Download(p) if p.speed == Some(7)))
    );
    voice.send(Command::Start);
    voice.send(Command::Stop);
    wait(&rx, Event::State(State::Stopped));
    assert_eq!(
        (shared.starts.load(SeqCst), shared.stops.load(SeqCst)),
        (1, 1)
    );
    voice.send(Command::Start);
    wait(&rx, Event::State(State::Running));
    // Закрытие программы освобождает Voice.
    drop(voice);
    assert_eq!(shared.stops.load(SeqCst), 2);
    assert_eq!(*shared.downloaded.lock().unwrap(), ["ru"]);
    fs::remove_dir_all(data).unwrap();
}

#[test]
fn language_change_during_download_switches_the_set() {
    let (shared, data) = (Arc::new(Shared::default()), temp());
    shared.hold.store(true, SeqCst);
    let (voice, rx) = open(&shared, &data);
    voice.send(Command::Start);
    wait(&rx, Event::State(State::Preparing));
    voice.send(Command::SetLanguage("pl".into()));
    wait(&rx, Event::Language("pl".into()));
    shared.hold.store(false, SeqCst);
    wait(&rx, Event::State(State::Running));
    assert_eq!(*shared.downloaded.lock().unwrap(), ["pl"]);
    voice.send(Command::SetLanguage("xx".into()));
    wait(&rx, Event::Error(ErrorCode::UnknownLanguage));
    drop(voice);
    fs::remove_dir_all(data).unwrap();
}

#[test]
fn cancel_does_not_start_later() {
    let (shared, data) = (Arc::new(Shared::default()), temp());
    shared.hold.store(true, SeqCst);
    let (voice, rx) = open(&shared, &data);
    voice.send(Command::Start);
    wait(&rx, Event::State(State::Preparing));
    voice.send(Command::Cancel);
    wait(&rx, Event::State(State::Stopped));
    shared.hold.store(false, SeqCst);
    // Повтор после отмены скачивает заново и запускает.
    voice.send(Command::Start);
    let seen = wait(&rx, Event::State(State::Running));
    assert!(!seen.iter().any(|e| matches!(e, Event::Error(_))));
    assert_eq!(shared.starts.load(SeqCst), 1);
    drop(voice);
    fs::remove_dir_all(data).unwrap();
}

#[test]
fn panics_become_errors() {
    let (shared, data) = (Arc::new(Shared::default()), temp());
    shared.panic_download.store(true, SeqCst);
    let (voice, rx) = open(&shared, &data);
    voice.send(Command::Start);
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let event = rx.recv_timeout(until - Instant::now()).unwrap();
        if event == Event::Error(ErrorCode::Crashed) {
            break;
        }
    }
    shared.panic_download.store(false, SeqCst);
    voice.send(Command::Start);
    wait(&rx, Event::State(State::Running));
    // Упавший рабочий поток: ошибка и освобождение.
    shared.dead.store(true, SeqCst);
    wait(&rx, Event::Error(ErrorCode::Crashed));
    assert_eq!(shared.stops.load(SeqCst), 1);
    drop(voice);
    fs::remove_dir_all(data).unwrap();
}

#[test]
fn missing_set_of_a_running_voice_is_downloaded() {
    let (shared, data) = (Arc::new(Shared::default()), temp());
    let (voice, rx) = open(&shared, &data);
    voice.send(Command::Start);
    wait(&rx, Event::State(State::Running));
    // Язык сменили в игре.
    *shared.language.lock().unwrap() = "pl".into();
    wait(&rx, Event::ModelReady("pl".into()));
    (shared.signals.lock().unwrap().as_ref().unwrap())(Signal::Recording(true));
    wait(&rx, Event::Recording(true));
    drop(voice);
    fs::remove_dir_all(data).unwrap();
}

#[test]
fn closing_frees_the_microphone_before_a_stuck_download() {
    let (shared, data) = (Arc::new(Shared::default()), temp());
    let (voice, rx) = open(&shared, &data);
    voice.send(Command::Start);
    wait(&rx, Event::State(State::Running));
    (shared.signals.lock().unwrap().as_ref().unwrap())(Signal::Recording(true));
    wait(&rx, Event::Recording(true));
    shared.hold.store(true, SeqCst);
    shared.deaf.store(true, SeqCst);
    voice.send(Command::SetLanguage("pl".into()));
    while !matches!(rx.recv_timeout(Duration::from_secs(5)), Ok(Event::Download(p)) if p.done == 1)
    {
    }
    let closing = std::thread::spawn(move || drop(voice));
    wait(&rx, Event::Recording(false));
    assert_eq!(shared.stops.load(SeqCst), 1);
    assert!(!closing.is_finished());
    shared.hold.store(false, SeqCst);
    closing.join().unwrap();
    fs::remove_dir_all(data).unwrap();
}

#[test]
fn late_signal_about_the_previous_language_is_ignored() {
    let (shared, data) = (Arc::new(Shared::default()), temp());
    let (voice, rx) = open(&shared, &data);
    voice.send(Command::Start);
    wait(&rx, Event::State(State::Running));
    (shared.signals.lock().unwrap().as_ref().unwrap())(Signal::ModelMissing("pl".into()));
    voice.send(Command::PrepareModel);
    wait(&rx, Event::ModelReady("ru".into()));
    drop(voice);
    assert_eq!(*shared.downloaded.lock().unwrap(), ["ru"]);
    fs::remove_dir_all(data).unwrap();
}

#[test]
fn old_program_is_reported_and_left_alone() {
    let (shared, data) = (Arc::new(Shared::default()), temp());
    shared.other.store(true, SeqCst);
    let (voice, rx) = open(&shared, &data);
    wait(&rx, Event::State(State::OldProgram));
    voice.send(Command::Start);
    wait(&rx, Event::Error(ErrorCode::OldProgramRunning));
    assert_eq!(shared.starts.load(SeqCst), 0);
    voice.send(Command::Stop);
    voice.send(Command::Cancel);
    voice.send(Command::SetLanguage("xx".into()));
    let seen = wait(&rx, Event::Error(ErrorCode::UnknownLanguage));
    assert!(!seen.contains(&Event::State(State::Stopped)));
    shared.other.store(false, SeqCst);
    wait(&rx, Event::State(State::Stopped));
    drop(voice);
    fs::remove_dir_all(data).unwrap();
}

#[test]
fn old_data_is_copied_once_and_kept() {
    let root = temp();
    let (old, older, home) = (root.join("old"), root.join("older"), root.join("new"));
    put(&old.join("models").join("ru-1"));
    put(&older.join("model"));
    let settings = r#"{"lang":"pl","key":"F5"}"#;
    fs::write(old.join("config.json"), settings).unwrap();
    fs::write(older.join("config.json"), "{}").unwrap();
    // Недописанный набор на новом месте заменяется целым.
    fs::create_dir_all(home.join("models").join("ru-1")).unwrap();
    let sources = [root.join("нет"), old.clone(), older.clone()];
    let mut second = set("pl");
    second.files[0].name = "a.tzf".into();
    let done = migrate(&sources, &home, &[set("ru"), second]).unwrap();
    assert_eq!((done.settings, done.models), (true, 2));
    assert!(set("ru").intact(&home.join("models").join("ru-1")));
    assert_eq!(
        fs::read_to_string(home.join("config.json")).unwrap(),
        settings
    );
    assert!(old.join("models/ru-1/a.tzf").exists() && older.join("model/a.tzf").exists());
    fs::write(home.join("config.json"), "своё").unwrap();
    let again = migrate(&sources, &home, &[set("ru"), set("pl")]).unwrap();
    assert_eq!(again, Default::default());
    assert_eq!(
        fs::read_to_string(home.join("config.json")).unwrap(),
        "своё"
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn links_do_not_lead_migration_outside() {
    let root = temp();
    let link = |link: &Path, to: &Path| {
        let done = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([link, to])
            .output();
        assert!(done.unwrap().status.success());
    };
    let (old, home) = (root.join("old"), root.join("new"));
    put(&old.join("model"));
    // В прежней папке есть и повреждённый набор: он тоже не меняется.
    let broken = old.join("models").join("ru-1");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join("a.tzf"), "no").unwrap();
    fs::create_dir_all(&home).unwrap();
    link(&home.join("models"), &old.join("models"));
    assert!(migrate(&[&old], &home, &[set("ru")]).is_err());
    assert_eq!(fs::read(broken.join("a.tzf")).unwrap(), b"no");
    assert_eq!(fs::read_dir(old.join("models")).unwrap().count(), 1);
    // Ссылка на месте самого набора заменяется копией, а цель остаётся.
    fs::remove_dir(home.join("models")).unwrap();
    fs::create_dir(home.join("models")).unwrap();
    link(&home.join("models").join("ru-1"), &broken);
    link(&home.join("models").join("ru-1.migrating"), &broken);
    assert_eq!(migrate(&[&old], &home, &[set("ru")]).unwrap().models, 1);
    assert!(set("ru").intact(&home.join("models").join("ru-1")));
    assert_eq!(fs::read(broken.join("a.tzf")).unwrap(), b"no");
    fs::remove_dir_all(root).unwrap();
}

struct Processes(Vec<Process>);

impl Platform for Processes {
    fn file_version(&self, _: &Path) -> PlatformResult<Option<(u16, u16, u16)>> {
        Ok(Some((3, 3, 5)))
    }
    fn processes(&self) -> PlatformResult<Vec<Process>> {
        Ok(self.0.clone())
    }
    fn registry_paths(&self, _: &[RegistryHint]) -> PlatformResult<Vec<PathBuf>> {
        Err(PlatformError::Unsupported)
    }
    fn shortcut_targets(&self) -> PlatformResult<Vec<PathBuf>> {
        Err(PlatformError::Unsupported)
    }
    fn fixed_drives(&self) -> PlatformResult<Vec<PathBuf>> {
        Err(PlatformError::Unsupported)
    }
    fn skip_dirs(&self) -> &[&str] {
        &[]
    }
    fn free_space(&self, _: &Path) -> PlatformResult<u64> {
        Err(PlatformError::Unsupported)
    }
    fn volume_present(&self, _: &Path) -> bool {
        true
    }
    fn user_data_dir(&self) -> PlatformResult<PathBuf> {
        Err(PlatformError::Unsupported)
    }
}

#[test]
fn renamed_game_with_addon_and_focus_wins() {
    let root = temp();
    let processes: Vec<Process> = [("one", 5, true), ("two", 9, true), ("bare", 2, false)]
        .into_iter()
        .map(|(name, pid, addon)| {
            let dir = root.join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("Renamed.exe"), "").unwrap();
            if addon {
                fs::write(dir.join("addon"), "").unwrap();
            }
            Process {
                pid,
                name: "Renamed.exe".into(),
                exe: Some(dir.join("Renamed.exe")),
            }
        })
        .collect();
    let has = |_: &Client, dir: &Path| dir.join("addon").exists();
    let found = games::running(&Processes(processes.clone()), &[], &has);
    assert_eq!(found.iter().map(|g| g.pid).collect::<Vec<_>>(), [5, 9]);
    let pick = |current, focus: u32| {
        games::choose(found.clone(), current, &|pid| pid == focus).map(|g: Game| g.pid)
    };
    assert_eq!(pick(None, 0), Some(5));
    assert_eq!(pick(Some(9), 0), Some(9));
    assert_eq!(pick(Some(5), 9), Some(9));
    // Вторая копия из той же папки остаётся выбранной и без фокуса.
    let mut twins = processes.clone();
    twins.push(Process {
        pid: 7,
        ..processes[0].clone()
    });
    let found = games::running(&Processes(twins), &[], &has);
    let kept = games::choose(found, Some(7), &|_| false);
    assert_eq!(kept.map(|g| g.pid), Some(7));
    // Путь процесса скрыт системой: игра узнаётся по известной папке.
    let hidden = vec![Process {
        exe: None,
        ..processes[0].clone()
    }];
    let known = [root.join("one"), root.join("bare")];
    let found = games::running(&Processes(hidden.clone()), &known, &has);
    assert_eq!(found.iter().map(|g| g.pid).collect::<Vec<_>>(), [5]);
    assert!(games::running(&Processes(hidden), &[], &has).is_empty());
    let _: io::Result<()> = fs::remove_dir_all(root);
}
