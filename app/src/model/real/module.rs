//! Настоящий фоновый модуль: `kikita_voice` за общей границей. Язык речи переключается
//! только после того, как его набор на месте: до этого работает прежний.

use std::time::Instant;

use kikita_game::uninstall::{Outside, Reason, Step};
use kikita_voice::{Backend, Command as Voiced, ErrorCode, Model, Places, Voice};

use super::*;
use crate::model::env::{
    Language, ModuleCommand, ModuleEvent, ModuleState, Problem, SpeechDownload,
};

/// Настоящий модуль по списку известных игр; тесты подставляют свой.
pub type BackendFactory = Arc<dyn Fn(&Places, Vec<PathBuf>) -> Arc<dyn Backend> + Send + Sync>;

pub struct ModuleSetup {
    /// ID аддона в каталоге окна.
    pub id: &'static str,
    pub places: Places,
    pub backend: BackendFactory,
}

pub(super) type Games = Arc<Mutex<Vec<PathBuf>>>;

/// Список игр меняется, а модуль берёт его при каждом запуске.
struct Hosted {
    base: Arc<dyn Backend>,
    factory: BackendFactory,
    places: Places,
    games: Games,
}

impl Backend for Hosted {
    fn supported(&self) -> bool {
        self.base.supported()
    }
    fn other_running(&self) -> bool {
        self.base.other_running()
    }
    fn language(&self) -> Result<String, ErrorCode> {
        self.base.language()
    }
    fn save_language(&self, language: &str) -> Result<(), ErrorCode> {
        self.base.save_language(language)
    }
    fn reset_settings(&self) -> Result<(), ErrorCode> {
        self.base.reset_settings()
    }
    fn model(&self, language: &str) -> Option<Model> {
        self.base.model(language)
    }
    fn models(&self) -> Vec<Model> {
        self.base.models()
    }
    fn languages(&self) -> Vec<(String, String)> {
        self.base.languages()
    }
    fn download(
        &self,
        model: &Model,
        root: &Path,
        cancel: &Cancel,
        progress: &mut dyn FnMut(&progress::Progress),
    ) -> Result<(), NetError> {
        self.base.download(model, root, cancel, progress)
    }
    fn start(
        &self,
        signals: kikita_voice::Signals,
    ) -> Result<Box<dyn kikita_voice::Session>, ErrorCode> {
        let games = lock(&self.games).clone();
        (self.factory)(&self.places, games).start(signals)
    }
}

fn pack(model: &Model) -> String {
    format!("{}-{}", model.id, model.version)
}

struct Shared {
    id: &'static str,
    backend: Arc<dyn Backend>,
    places: Places,
    out: Out,
    state: Mutex<ModuleState>,
    handle: Mutex<Option<Voice>>,
    /// Идущая смена языка с загрузкой.
    load: Mutex<Option<Cancel>>,
    /// Когда началась загрузка самого модуля: для строки хода.
    fetching: Mutex<Option<Instant>>,
    /// Наборы сверяются и удаляются по одному.
    files: Mutex<()>,
    closing: AtomicBool,
}

impl Shared {
    fn emit(&self, event: ModuleEvent) {
        self.out.send(Event::Module { id: self.id, event });
    }

    fn problem(&self, problem: Problem) {
        self.emit(ModuleEvent::Problem(problem));
    }

    fn active_language(&self) -> String {
        self.backend.language().unwrap_or_default()
    }

    fn speech(&self, active: String) {
        let mut checked: HashMap<String, bool> = HashMap::new();
        let root = self.places.models();
        let languages = self
            .backend
            .languages()
            .into_iter()
            .filter_map(|(code, name)| {
                let model = self.backend.model(&code)?;
                let key = pack(&model);
                let installed = *checked
                    .entry(key.clone())
                    .or_insert_with(|| model.intact(&model.directory(&root)));
                Some(Language {
                    code,
                    name,
                    pack: key,
                    bytes: model.download_size(),
                    installed,
                })
            })
            .collect();
        self.emit(ModuleEvent::Speech { active, languages });
    }

    fn download(&self, code: &str, p: &progress::Progress, started: Instant) {
        self.emit(ModuleEvent::Download(Some(SpeechDownload {
            code: code.into(),
            view: view(p, started.elapsed()),
            checking: false,
        })));
    }

    fn voice_event(&self, event: kikita_voice::Event) {
        use kikita_voice::Event as V;
        match event {
            V::State(state) => {
                *lock(&self.state) = state;
                if state != ModuleState::Preparing && lock(&self.fetching).take().is_some() {
                    self.emit(ModuleEvent::Download(None));
                }
                self.emit(ModuleEvent::State(state));
            }
            V::Language(code) => self.speech(code),
            V::Languages(_) | V::Recording(_) => {}
            V::Download(p) => {
                let started = *lock(&self.fetching).get_or_insert_with(Instant::now);
                self.download(&self.active_language(), &p, started);
            }
            V::ModelReady(_) => {
                if lock(&self.fetching).take().is_some() {
                    self.emit(ModuleEvent::Download(None));
                }
                self.emit(ModuleEvent::Solved(Problem::Download));
                self.speech(self.active_language());
            }
            V::Migrated { settings, models } => self.out.log(format!(
                "voice: перенесено настроек {}, моделей {models}",
                u8::from(settings)
            )),
            V::GameAttached { dir, elevated } => {
                self.out.log(format!("voice: {}", dir.display()));
                self.emit(ModuleEvent::Solved(Problem::NoAddon));
                if elevated {
                    self.problem(Problem::Elevated);
                } else {
                    self.emit(ModuleEvent::Solved(Problem::Elevated));
                }
            }
            V::GameClosed => {
                self.emit(ModuleEvent::Solved(Problem::Elevated));
                self.emit(ModuleEvent::Solved(Problem::NoAddon));
            }
            V::AddonOutdated(dir) => {
                self.out.log(format!("voice: {}", dir.display()));
                self.problem(Problem::NoAddon);
            }
            V::Error(code) => {
                self.out.log(format!("voice: {code:?}"));
                self.problem(match code {
                    ErrorCode::OldProgramRunning => Problem::OldProgram,
                    ErrorCode::Unsupported => Problem::Unsupported,
                    ErrorCode::UnknownLanguage | ErrorCode::Settings | ErrorCode::Migration => {
                        Problem::Settings
                    }
                    ErrorCode::Download(_) => {
                        if lock(&self.fetching).take().is_some() {
                            self.emit(ModuleEvent::Download(None));
                        }
                        Problem::Download
                    }
                    ErrorCode::StartFailed => Problem::StartFailed,
                    ErrorCode::Crashed | ErrorCode::Internal => Problem::Crashed,
                    ErrorCode::ModelBroken => Problem::ModelBroken,
                    ErrorCode::Microphone => Problem::Microphone,
                    ErrorCode::MicrophoneSilent => Problem::Silent,
                    ErrorCode::Recognition => Problem::Recognition,
                    ErrorCode::Delivery => Problem::Delivery,
                    ErrorCode::Hotkeys => Problem::Hotkeys,
                });
            }
        }
    }

    fn send(&self, command: Voiced) {
        if let Some(voice) = lock(&self.handle).as_ref() {
            voice.send(command);
        }
    }

    fn cancel_load(&self) -> bool {
        let load = lock(&self.load).take();
        if let Some(load) = &load {
            load.cancel();
        }
        load.is_some()
    }
}

pub(super) struct Engine {
    shared: Arc<Shared>,
}

impl Engine {
    pub(super) fn new(setup: ModuleSetup, games: Games, out: Out) -> Engine {
        let known = lock(&games).clone();
        let backend: Arc<dyn Backend> = Arc::new(Hosted {
            base: (setup.backend)(&setup.places, known),
            factory: setup.backend,
            places: setup.places.clone(),
            games,
        });
        let shared = Arc::new(Shared {
            id: setup.id,
            backend,
            places: setup.places,
            out,
            state: Mutex::default(),
            handle: Mutex::new(None),
            load: Mutex::new(None),
            fetching: Mutex::new(None),
            files: Mutex::new(()),
            closing: AtomicBool::new(false),
        });
        let engine = Engine { shared };
        engine.spawn();
        engine
    }

    pub(super) fn id(&self) -> &'static str {
        self.shared.id
    }

    pub(super) fn places(&self) -> &Places {
        &self.shared.places
    }

    fn spawn(&self) {
        let mut handle = lock(&self.shared.handle);
        if handle.is_some() || self.shared.closing.load(Ordering::SeqCst) {
            return;
        }
        /* слабая ссылка: поток модуля не должен держать сам себя */
        let events = Arc::downgrade(&self.shared);
        *handle = Some(Voice::spawn(
            self.shared.backend.clone(),
            self.shared.places.clone(),
            move |event| {
                if let Some(shared) = events.upgrade() {
                    shared.voice_event(event);
                }
            },
        ));
    }

    pub(super) fn command(&self, command: ModuleCommand) {
        let shared = &self.shared;
        match command {
            ModuleCommand::Start => {
                self.spawn();
                shared.send(Voiced::Start);
            }
            ModuleCommand::Stop => shared.send(Voiced::Stop),
            ModuleCommand::Cancel => {
                shared.cancel_load();
                shared.send(Voiced::Cancel);
                shared.emit(ModuleEvent::Download(None));
            }
            ModuleCommand::SetLanguage(code) => self.set_language(code),
            ModuleCommand::RemovePack(key) => self.remove_pack(key),
            ModuleCommand::WithApp(_) => {}
        }
    }

    fn set_language(&self, code: String) {
        let shared = &self.shared;
        self.spawn();
        if shared.cancel_load() {
            shared.emit(ModuleEvent::Download(None));
        }
        let Some(model) = shared.backend.model(&code) else {
            shared.problem(Problem::Settings);
            return;
        };
        let root = shared.places.models();
        let cancel = Cancel::default();
        *lock(&shared.load) = Some(cancel.clone());
        let shared = self.shared.clone();
        let spawned = std::thread::Builder::new()
            .name("kikita-speech".into())
            .spawn(move || {
                /* сверка читает весь набор: потоку окна это долго */
                let intact = {
                    let _files = lock(&shared.files);
                    model.intact(&model.directory(&root))
                };
                if intact {
                    if cancel.check().is_ok() {
                        lock(&shared.load).take();
                        shared.send(Voiced::SetLanguage(code));
                    }
                    return;
                }
                let started = Instant::now();
                shared.download(&code, &progress::Progress::default(), started);
                let result = catch_unwind(AssertUnwindSafe(|| {
                    fs::create_dir_all(&root).map_err(|e| NetError::Disk {
                        path: root.clone(),
                        kind: e.kind(),
                    })?;
                    shared.backend.download(&model, &root, &cancel, &mut |p| {
                        if cancel.check().is_ok() {
                            shared.download(&code, p, started);
                        }
                    })
                }));
                /* отменённую заменил другой выбор: молчим */
                if cancel.check().is_err() {
                    return;
                }
                lock(&shared.load).take();
                match result {
                    Ok(Ok(())) => {
                        shared.send(Voiced::SetLanguage(code));
                        shared.emit(ModuleEvent::Download(None));
                    }
                    failed => {
                        let case = match failed {
                            Ok(Err(e)) => {
                                shared.out.log(format!("voice: {e}"));
                                from_net(&e, true)
                            }
                            _ => Case::U20,
                        };
                        shared.emit(ModuleEvent::SpeechFailed { code, case });
                    }
                }
            });
        if spawned.is_err() {
            self.shared.emit(ModuleEvent::Download(None));
            self.shared.problem(Problem::Crashed);
        }
    }

    /// Удаление и сверка остальных наборов читают диск: не в потоке окна.
    fn remove_pack(&self, key: String) {
        let shared = self.shared.clone();
        let spawned = std::thread::Builder::new()
            .name("kikita-speech".into())
            .spawn(move || {
                let _files = lock(&shared.files);
                let active = shared.active_language();
                let Some(model) = shared.backend.models().into_iter().find(|m| pack(m) == key)
                else {
                    return;
                };
                if shared.backend.model(&active).is_some_and(|m| m == model) {
                    return;
                }
                if let Err(e) = fs::remove_dir_all(model.directory(&shared.places.models())) {
                    shared.out.log(format!("voice: {e}"));
                }
                shared.speech(active);
            });
        if spawned.is_err() {
            self.shared.problem(Problem::Crashed);
        }
    }

    /// Свои настройки модуля уходят вместе с настройками его аддона.
    pub(super) fn reset_settings(&self) -> bool {
        let shared = &self.shared;
        let done = shared.backend.reset_settings();
        if let Err(code) = &done {
            shared.out.log(format!("voice: {code:?}"));
        }
        shared.speech(shared.active_language());
        done.is_ok()
    }

    /// Набор действующего языка для установки: на месте или скачать. Ход — в `report`.
    pub(super) fn ensure_model(
        &self,
        cancel: &Cancel,
        report: &mut dyn FnMut(&progress::Progress),
    ) -> Result<(), NetError> {
        let shared = &self.shared;
        let language = shared.active_language();
        let Some(model) = shared.backend.model(&language) else {
            return Err(NetError::InvalidCatalog { detail: language });
        };
        let root = shared.places.models();
        if !model.intact(&model.directory(&root)) {
            fs::create_dir_all(&root).map_err(|e| NetError::Disk {
                path: root.clone(),
                kind: e.kind(),
            })?;
            shared.backend.download(&model, &root, cancel, report)?;
        }
        shared.speech(language);
        Ok(())
    }

    /// Освободить микрофон, клавиши и файлы. Ждёт, поэтому не из потока окна во время работы.
    pub(super) fn stop(&self, suspend: bool) {
        let load = lock(&self.shared.load).take();
        if let Some(load) = load {
            if suspend {
                load.suspend();
            } else {
                load.cancel();
            }
        }
        let handle = lock(&self.shared.handle).take();
        drop(handle);
    }

    pub(super) fn close(&self) {
        self.shared.closing.store(true, Ordering::SeqCst);
        self.stop(true);
    }

    fn busy(&self) -> bool {
        lock(&self.shared.handle).is_some()
            && (crate::model::store::module::active(*lock(&self.shared.state))
                || lock(&self.shared.load).is_some())
    }
}

/// Полное удаление останавливает модуль до того, как убирать его файлы.
pub(super) struct StopModule {
    pub engine: Arc<Engine>,
    pub name: String,
}

impl Outside for StopModule {
    fn step(&self) -> Step {
        Step::Voice
    }

    fn found(&self) -> Vec<String> {
        if self.engine.busy() {
            vec![self.name.clone()]
        } else {
            Vec::new()
        }
    }

    fn remove(&self) -> Result<(), Reason> {
        self.engine.stop(false);
        *lock(&self.engine.shared.state) = ModuleState::Stopped;
        self.engine
            .shared
            .emit(ModuleEvent::State(ModuleState::Stopped));
        Ok(())
    }
}

/// Запись запуска вместе с системой.
pub(super) struct RemoveStartup(pub Arc<dyn Startup>);

impl Outside for RemoveStartup {
    fn step(&self) -> Step {
        Step::Autostart
    }

    fn found(&self) -> Vec<String> {
        if self.0.read().on {
            vec!["Kikita WoW Addon Manager".into()]
        } else {
            Vec::new()
        }
    }

    fn remove(&self) -> Result<(), Reason> {
        self.0
            .write(Autostart::default())
            .map_err(|_| Reason::Denied)
    }
}
