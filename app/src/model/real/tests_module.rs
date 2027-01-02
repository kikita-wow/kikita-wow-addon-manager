//! Фоновый модуль в настоящем режиме: игра поддельная, Voice подменён — ни микрофона,
//! ни клавиш, ни реестра.

use kikita_net::models::ModelFile;
use kikita_net::progress::Progress;
use kikita_voice::{Backend, ErrorCode, Model, Places, Session, Signals};

use super::super::{Bundled, ModuleSetup};
use super::*;
use crate::model::autostart::{FileStartup, Startup};
use crate::model::env::ModuleState;
use crate::model::store::Phase;

const VOICE: &str = "KikitaWoWVoiceInput";
/// SHA-256 строки `ok` — содержимого файла поддельной модели.
const OK_SHA: &str = "2689367b205c16ce32ed4200942b8b8b1e262dfc70d9bc9fbc77c49699a4f1df";

#[derive(Default)]
struct Shared {
    language: Mutex<String>,
    hold: AtomicBool,
    downloads: Mutex<Vec<String>>,
    starts: AtomicUsize,
    stops: AtomicUsize,
    resets: AtomicUsize,
    /// Кто последним спрашивал список наборов.
    asked: Mutex<Option<std::thread::ThreadId>>,
}

struct Voiced(Arc<Shared>);

impl Session for Voiced {
    fn alive(&self) -> bool {
        true
    }
    fn language(&self) -> String {
        lock(&self.0.language).clone()
    }
    fn set_language(&mut self, language: &str) -> Result<(), ErrorCode> {
        *lock(&self.0.language) = language.into();
        Ok(())
    }
    fn models_changed(&self) {}
    fn stop(self: Box<Self>) -> bool {
        self.0.stops.fetch_add(1, Ordering::SeqCst);
        true
    }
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

impl Backend for Voiced {
    fn supported(&self) -> bool {
        true
    }
    fn other_running(&self) -> bool {
        false
    }
    fn language(&self) -> Result<String, ErrorCode> {
        Ok(lock(&self.0.language).clone())
    }
    fn save_language(&self, language: &str) -> Result<(), ErrorCode> {
        *lock(&self.0.language) = language.into();
        Ok(())
    }
    fn reset_settings(&self) -> Result<(), ErrorCode> {
        self.0.resets.fetch_add(1, Ordering::SeqCst);
        *lock(&self.0.language) = "ru".into();
        Ok(())
    }
    fn model(&self, language: &str) -> Option<Model> {
        ["ru", "pl"].contains(&language).then(|| set(language))
    }
    fn models(&self) -> Vec<Model> {
        *lock(&self.0.asked) = Some(std::thread::current().id());
        vec![set("ru"), set("pl")]
    }
    fn languages(&self) -> Vec<(String, String)> {
        vec![
            ("ru".into(), "Русский".into()),
            ("pl".into(), "Polski".into()),
        ]
    }
    fn download(
        &self,
        model: &Model,
        root: &Path,
        cancel: &Cancel,
        progress: &mut dyn FnMut(&Progress),
    ) -> Result<(), kikita_net::Error> {
        progress(&Progress {
            done: 1,
            total: Some(2),
            ..Default::default()
        });
        while self.0.hold.load(Ordering::SeqCst) {
            cancel.check()?;
            std::thread::sleep(Duration::from_millis(5));
        }
        let dir = model.directory(root);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.tzf"), "ok").unwrap();
        lock(&self.0.downloads).push(model.id.clone());
        Ok(())
    }
    fn start(&self, _: Signals) -> Result<Box<dyn Session>, ErrorCode> {
        self.0.starts.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Voiced(self.0.clone())))
    }
}

struct Module {
    world: World,
    shared: Arc<Shared>,
    server: Server,
}

impl Module {
    fn new(name: &str) -> Module {
        let shared = Arc::new(Shared::default());
        *lock(&shared.language) = "ru".into();
        Module {
            world: World::new(name),
            shared,
            server: releases(Arc::default()),
        }
    }

    fn startup(&self) -> Arc<FileStartup> {
        Arc::new(FileStartup {
            file: self.world.data.join("autostart.txt"),
            exe: self.world.root.join("manager.exe"),
        })
    }

    fn store(&self) -> Store {
        let shared = self.shared.clone();
        let real = Real::new(Options {
            data: self.world.data.clone(),
            game: Some(self.world.game.clone()),
            platform: Arc::new(Fake {
                running: self.world.running.clone(),
                panics: false,
                game: self.world.game.clone(),
            }),
            endpoints: Endpoints {
                api: self.server.url.clone(),
                web: self.server.url.clone(),
            },
            http: server::config(),
            browse: || None,
            start: fake_start,
            removal: Roots::default(),
            bundled: vec![Bundled {
                folder: VOICE,
                version: "2.0.0",
                archive: zip_of(VOICE, "2.0.0").leak(),
            }],
            modules: vec![ModuleSetup {
                id: "voice",
                places: Places {
                    data: self.world.data.clone(),
                    old: Vec::new(),
                },
                backend: Arc::new(move |_, _| Arc::new(Voiced(shared.clone()))),
            }],
            startup: Some(self.startup()),
            wake: None,
            login: LoginSetup::off(),
            program: ProgramSetup::off(),
        })
        .unwrap();
        let mut s = Store::new(Box::new(real), &CATALOG, || 0);
        s.open();
        checked(&mut s);
        s
    }

    fn model(&self, id: &str) -> PathBuf {
        set(id).directory(&self.world.data.join("voice/models"))
    }
}

/// События модуля приходят из его потоков: будить окно в тесте некому.
fn settle(s: &mut Store, what: &str, done: impl Fn(&Store) -> bool) {
    let start = Instant::now();
    loop {
        s.wake();
        for t in s.take_timers() {
            s.fire(t.epoch, t.event);
        }
        if done(s) {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "не дождались: {what}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn running(s: &Store) -> bool {
    s.module("voice").unwrap().state == ModuleState::Running
}

#[test]
fn one_button_installs_the_addon_and_its_model_and_update_keeps_player_data() {
    let m = Module::new("module-install");
    let mut s = m.store();
    assert_eq!(s.bulk_ids().len(), 5, "Voice — обычный аддон списка");
    s.install(&["voice"]).unwrap();
    settle(&mut s, "установку", |s| s.busy.is_none());
    assert_eq!(m.world.version(VOICE).as_deref(), Some("2.0.0"));
    assert!(m.model("ru").join("a.tzf").exists(), "модель скачана");

    let state = m.world.addon(VOICE).join("State.lua");
    fs::write(&state, "KikitaWoWVoice_State = { key = \"F9\" }\n").unwrap();
    let toc_path = m.world.addon(VOICE).join(format!("{VOICE}.toc"));
    fs::write(&toc_path, toc("1.0.0")).unwrap();
    drop(s);
    let mut s = m.store();
    s.install(&["voice"]).unwrap();
    settle(&mut s, "обновление", |s| s.busy.is_none());
    assert_eq!(m.world.version(VOICE).as_deref(), Some("2.0.0"));
    let kept = fs::read_to_string(&state).unwrap();
    assert!(kept.contains("F9"), "{kept}");
}

#[test]
fn speech_keeps_the_old_language_until_the_new_one_is_ready_and_update_restarts() {
    let m = Module::new("module-speech");
    let mut s = m.store();
    s.install(&["voice"]).unwrap();
    settle(&mut s, "установку", |s| s.busy.is_none());
    s.start_module("voice").unwrap();
    settle(&mut s, "запуск", running);

    m.shared.hold.store(true, Ordering::SeqCst);
    s.choose_speech("voice", "pl").unwrap();
    settle(&mut s, "загрузку", |s| {
        s.module("voice").unwrap().speech.download.is_some()
    });
    assert_eq!(s.module("voice").unwrap().speech.active, "ru");
    assert_eq!(*lock(&m.shared.language), "ru");
    m.shared.hold.store(false, Ordering::SeqCst);
    settle(&mut s, "смену языка", |s| {
        s.module("voice").unwrap().speech.active == "pl"
    });

    let toc_path = m.world.addon(VOICE).join(format!("{VOICE}.toc"));
    fs::write(&toc_path, toc("1.0.0")).unwrap();
    s.check().unwrap();
    checked_after(&mut s);
    s.install(&["voice"]).unwrap();
    settle(
        &mut s,
        "обновление и перезапуск",
        |s| s.busy.is_none() && running(s),
    );
    assert_eq!(m.shared.stops.load(Ordering::SeqCst), 1);
    assert_eq!(m.shared.starts.load(Ordering::SeqCst), 2);
}

fn checked_after(s: &mut Store) {
    settle(s, "проверку", |s| s.busy.is_none() && s.checked);
}

#[test]
fn with_program_and_autostart_are_remembered_and_full_removal_undoes_them() {
    let m = Module::new("module-removal");
    let mut s = m.store();
    s.install(&["voice"]).unwrap();
    settle(&mut s, "установку", |s| s.busy.is_none());
    assert!(
        !s.module("voice").unwrap().with_app,
        "по умолчанию выключено"
    );
    assert!(!m.startup().read().on);
    s.set_with_app("voice", true);
    s.set_autostart(true);
    assert!(m.startup().read().on);
    written(&mut s, &m.world, "настройку", |v| {
        v["with_app"] == json!(["voice"])
    });
    drop(s);

    let mut s = m.store();
    settle(&mut s, "включение вместе с программой", running);
    s.open_removal(Scope::All).unwrap();
    settle(&mut s, "список удаляемого", |s| {
        s.removal
            .as_ref()
            .is_some_and(|r| r.phase == Phase::Confirm)
    });
    s.run_removal();
    settle(&mut s, "удаление", |s| {
        s.removal.as_ref().is_some_and(|r| r.wiped)
    });
    assert_eq!(m.shared.stops.load(Ordering::SeqCst), 1, "Voice остановлен");
    assert!(!m.startup().read().on, "автозапуск убран");
    assert!(!m.model("ru").exists());
    assert!(m.world.version(VOICE).is_none());
}

/// Настройки модуля есть и у программы: галочка удаляет обе части, без неё целы обе.
#[test]
fn module_settings_go_only_with_the_checkbox() {
    for with_settings in [false, true] {
        let m = Module::new(&format!("module-settings-{with_settings}"));
        let mut s = m.store();
        s.install(&["voice"]).unwrap();
        settle(&mut s, "установку", |s| s.busy.is_none());
        *lock(&m.shared.language) = "pl".into();
        let confirm = |s: &Store| {
            s.removal
                .as_ref()
                .is_some_and(|r| r.phase == Phase::Confirm)
        };
        s.open_removal(Scope::Addon("voice")).unwrap();
        settle(&mut s, "список", confirm);
        if with_settings {
            s.toggle_removal_settings();
            settle(&mut s, "новый список", confirm);
        }
        s.run_removal();
        settle(&mut s, "удаление", |s| {
            s.removal.as_ref().is_some_and(|r| r.phase == Phase::Done)
        });
        let resets = m.shared.resets.load(Ordering::SeqCst);
        assert_eq!(resets, usize::from(with_settings));
        let language = lock(&m.shared.language).clone();
        assert_eq!(language, if with_settings { "ru" } else { "pl" });
    }
}

#[test]
fn removing_a_model_does_not_hold_the_window() {
    let m = Module::new("module-pack");
    let dir = m.model("pl");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a.tzf"), "ok").unwrap();
    let mut s = m.store();
    s.install(&["voice"]).unwrap();
    settle(&mut s, "установку", |s| s.busy.is_none());
    let pack = s.module("voice").unwrap().speech.find("pl").unwrap();
    let pack = pack.pack.clone();
    s.remove_pack("voice", &pack).unwrap();
    settle(&mut s, "удаление набора", |_| !dir.exists());
    let asked = *lock(&m.shared.asked);
    assert_ne!(asked, Some(std::thread::current().id()));
}
