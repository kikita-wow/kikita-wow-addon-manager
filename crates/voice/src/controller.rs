//! Поток, который по одной разбирает команды, сигналы Voice и итоги загрузок.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::{
    Backend, Cancel, Command, ErrorCode, Event, Model, Places, Progress, Session, Signal, State,
    migrate,
};

const TICK: Duration = Duration::from_millis(100);
const OTHER_EVERY: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(60);

enum Msg {
    Command(Command),
    Signal(u64, Signal),
    Progress(u64, Progress),
    /// `None`: поток загрузки упал.
    Downloaded(u64, Option<Result<(), kikita_net::Error>>),
    Quit,
}

/// Ручка из потока окна. Ни один вызов не блокирует; `Drop` останавливает Voice и ждёт этого.
pub struct Voice {
    tx: Sender<Msg>,
    thread: Option<JoinHandle<()>>,
}

impl Voice {
    /// `events` вызывается из потока Voice: передавайте событие в поток окна и не ждите его.
    pub fn spawn(
        backend: Arc<dyn Backend>,
        places: Places,
        events: impl Fn(Event) + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let inner = tx.clone();
        let thread = std::thread::spawn(move || {
            Controller {
                backend,
                places,
                events: Box::new(events),
                tx: inner,
                state: State::Stopped,
                session: None,
                generation: 0,
                download: None,
                downloads: 0,
                start_wanted: false,
                recording: false,
                language: String::new(),
                retry: None,
                checked: Instant::now(),
            }
            .run(rx);
        });
        Self {
            tx,
            thread: Some(thread),
        }
    }

    pub fn send(&self, command: Command) {
        let _ = self.tx.send(Msg::Command(command));
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Download {
    id: u64,
    model: Model,
    language: String,
    cancel: Cancel,
    thread: JoinHandle<()>,
}

struct Controller {
    backend: Arc<dyn Backend>,
    places: Places,
    events: Box<dyn Fn(Event) + Send>,
    tx: Sender<Msg>,
    state: State,
    session: Option<Box<dyn Session>>,
    /// Номер запуска: сигналы прежних отбрасываются.
    generation: u64,
    download: Option<Download>,
    downloads: u64,
    start_wanted: bool,
    /// Окну сказано, что идёт запись.
    recording: bool,
    language: String,
    /// Когда повторить неудавшуюся загрузку при работающем Voice.
    retry: Option<Instant>,
    checked: Instant,
}

impl Controller {
    fn run(mut self, rx: Receiver<Msg>) {
        self.guarded(Self::opened);
        // Отменённые загрузки дописывают файлы: новая и выход ждут их.
        loop {
            match rx.recv_timeout(TICK) {
                Ok(Msg::Quit) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Msg::Command(command)) => self.guarded(|c| c.command(command)),
                Ok(Msg::Signal(generation, signal)) => {
                    if generation == self.generation && self.session.is_some() {
                        self.guarded(|c| c.signal(signal));
                    }
                }
                Ok(Msg::Progress(id, progress)) => {
                    let current = |d: &Download| d.id == id && d.cancel.check().is_ok();
                    if self.download.as_ref().is_some_and(current) {
                        self.guarded(|c| c.emit(Event::Download(progress)));
                    }
                }
                Ok(Msg::Downloaded(id, result)) => self.guarded(|c| c.downloaded(id, result)),
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.guarded(Self::tick);
        }
        // Закрытие программы: скачанное остаётся для докачки.
        let download = self.download.take();
        if let Some(download) = &download {
            download.cancel.suspend();
        }
        // Микрофон и клавиши не ждут, пока сеть отпустит загрузку.
        self.guarded(|c| {
            c.end_session();
        });
        if let Some(download) = download {
            let _ = download.thread.join();
        }
    }

    fn guarded(&mut self, work: impl FnOnce(&mut Self)) {
        if catch_unwind(AssertUnwindSafe(|| work(self))).is_ok() {
            return;
        }
        let _ = catch_unwind(AssertUnwindSafe(|| {
            self.start_wanted = false;
            self.cancel_download();
            self.end_session();
            self.emit(Event::Error(ErrorCode::Internal));
            self.set(State::Stopped);
        }));
    }

    fn emit(&self, event: Event) {
        (self.events)(event);
    }

    fn set(&mut self, state: State) {
        if self.state != state {
            self.state = state;
            self.emit(Event::State(state));
        }
    }

    /// Команда остановки не отменяет того, что Voice занят другой программой.
    fn set_stopped(&mut self) {
        if self.state != State::OldProgram {
            self.set(State::Stopped);
        }
    }

    fn fail(&mut self, code: ErrorCode) {
        self.emit(Event::Error(code));
    }

    fn opened(&mut self) {
        if !self.backend.supported() {
            self.set(State::Unsupported);
            return;
        }
        self.migrate();
        self.emit(Event::Languages(self.backend.languages()));
        match self.backend.language() {
            Ok(language) => self.speak(language),
            Err(e) => self.fail(e),
        }
        if self.backend.other_running() {
            self.set(State::OldProgram);
        } else {
            self.emit(Event::State(self.state));
        }
    }

    fn migrate(&mut self) {
        let models = self.backend.models();
        match migrate::migrate(&self.places.old, &self.places.home(), &models) {
            Ok(done) if done.settings || done.models > 0 => self.emit(Event::Migrated {
                settings: done.settings,
                models: done.models,
            }),
            Ok(_) => {}
            Err(_) => self.fail(ErrorCode::Migration),
        }
    }

    fn speak(&mut self, language: String) {
        if self.language != language {
            self.language.clone_from(&language);
            self.emit(Event::Language(language));
        }
    }

    fn command(&mut self, command: Command) {
        if !self.backend.supported() {
            self.fail(ErrorCode::Unsupported);
            return;
        }
        match command {
            Command::Start => self.start(),
            Command::Stop => {
                self.start_wanted = false;
                self.cancel_download();
                if self.session.is_some() {
                    self.set(State::Stopping);
                    if !self.end_session() {
                        self.fail(ErrorCode::Crashed);
                    }
                }
                self.set_stopped();
            }
            Command::Cancel => {
                self.start_wanted = false;
                self.retry = None;
                self.cancel_download();
                if self.session.is_none() {
                    self.set_stopped();
                }
            }
            Command::SetLanguage(language) => self.set_language(language),
            Command::PrepareModel => {
                if let Some((language, model)) = self.current_model() {
                    if self.intact(&model) {
                        self.emit(Event::ModelReady(language));
                    } else {
                        self.fetch(language, model);
                        if self.session.is_none() {
                            self.set(State::Preparing);
                        }
                    }
                }
            }
        }
    }

    fn current_model(&mut self) -> Option<(String, Model)> {
        let language = match &self.session {
            Some(session) => session.language(),
            None => match self.backend.language() {
                Ok(language) => language,
                Err(e) => {
                    self.fail(e);
                    return None;
                }
            },
        };
        let model = self.backend.model(&language);
        if model.is_none() {
            self.fail(ErrorCode::UnknownLanguage);
        }
        Some((language, model?))
    }

    fn intact(&self, model: &Model) -> bool {
        model.intact(&model.directory(&self.places.models()))
    }

    fn start(&mut self) {
        if self.session.is_some() || self.start_wanted {
            self.emit(Event::State(self.state));
            return;
        }
        if self.backend.other_running() {
            self.set(State::OldProgram);
            self.fail(ErrorCode::OldProgramRunning);
            return;
        }
        let Some((language, model)) = self.current_model() else {
            return;
        };
        if self.intact(&model) {
            self.cancel_download();
            self.launch();
        } else {
            self.start_wanted = true;
            self.fetch(language, model);
            self.set(State::Preparing);
        }
    }

    fn launch(&mut self) {
        self.start_wanted = false;
        self.set(State::Starting);
        self.generation += 1;
        let (tx, generation) = (self.tx.clone(), self.generation);
        let signals = Box::new(move |signal| {
            let _ = tx.send(Msg::Signal(generation, signal));
        });
        match self.backend.start(signals) {
            Ok(session) => {
                let language = session.language();
                self.session = Some(session);
                self.speak(language);
                self.set(State::Running);
            }
            Err(e) => {
                self.set(if e == ErrorCode::OldProgramRunning {
                    State::OldProgram
                } else {
                    State::Stopped
                });
                self.fail(e);
            }
        }
    }

    /// `false`: Voice завершился с ошибкой.
    fn end_session(&mut self) -> bool {
        self.retry = None;
        let clean = self.session.take().is_none_or(|s| s.stop());
        // Сигналы остановленного Voice уже не слушают.
        if std::mem::take(&mut self.recording) {
            self.emit(Event::Recording(false));
        }
        clean
    }

    fn set_language(&mut self, language: String) {
        let Some(model) = self.backend.model(&language) else {
            self.fail(ErrorCode::UnknownLanguage);
            return;
        };
        let saved = match &mut self.session {
            Some(session) => session.set_language(&language),
            None => self.backend.save_language(&language),
        };
        if let Err(e) = saved {
            self.fail(e);
            return;
        }
        self.retry = None;
        let loading = self
            .download
            .as_ref()
            .is_some_and(|d| d.cancel.check().is_ok());
        if self.download.as_ref().is_some_and(|d| d.model != model) {
            self.cancel_download();
        }
        self.speak(language.clone());
        if !loading && self.session.is_none() {
            return;
        }
        if !self.intact(&model) {
            self.fetch(language, model);
        } else if self.start_wanted {
            self.cancel_download();
            self.launch();
        } else if self.session.is_none() {
            self.cancel_download();
            self.set(State::Stopped);
            self.emit(Event::ModelReady(language));
        }
    }

    /// Отменяет загрузку; поток остаётся у следующей или у выхода, чтобы дождаться его.
    fn cancel_download(&mut self) {
        if let Some(download) = &self.download {
            download.cancel.cancel();
        }
    }

    fn fetch(&mut self, language: String, model: Model) {
        let mut previous = self.download.take();
        if let Some(d) = &mut previous
            && d.model == model
            && d.cancel.check().is_ok()
        {
            // Один набор на несколько языков: докладывать о выбранном последним.
            d.language = language;
            self.download = previous;
            return;
        }
        self.retry = None;
        self.downloads += 1;
        let (id, cancel, tx) = (self.downloads, Cancel::default(), self.tx.clone());
        let (backend, root) = (self.backend.clone(), self.places.models());
        let (stop, wanted) = (cancel.clone(), model.clone());
        let thread = std::thread::spawn(move || {
            if let Some(previous) = previous {
                previous.cancel.cancel();
                let _ = previous.thread.join();
            }
            let result = catch_unwind(AssertUnwindSafe(|| {
                std::fs::create_dir_all(&root).map_err(|e| kikita_net::Error::Disk {
                    path: root.clone(),
                    kind: e.kind(),
                })?;
                backend.download(&wanted, &root, &stop, &mut |p| {
                    let _ = tx.send(Msg::Progress(id, *p));
                })
            }));
            let _ = tx.send(Msg::Downloaded(id, result.ok()));
        });
        self.download = Some(Download {
            id,
            model,
            language,
            cancel,
            thread,
        });
    }

    fn downloaded(&mut self, id: u64, result: Option<Result<(), kikita_net::Error>>) {
        if self.download.as_ref().is_none_or(|d| d.id != id) {
            return;
        }
        let Some(download) = self.download.take() else {
            return;
        };
        let _ = download.thread.join();
        // Отменённая могла успеть доделать работу: запуск после отмены не нужен.
        if download.cancel.check().is_err() {
            return;
        }
        match result {
            Some(Ok(())) => {
                self.emit(Event::ModelReady(download.language));
                if let Some(session) = &self.session {
                    session.models_changed();
                } else if self.start_wanted {
                    self.launch();
                } else {
                    self.set(State::Stopped);
                }
            }
            failure => {
                self.start_wanted = false;
                if self.session.is_some() {
                    self.retry = Some(Instant::now() + RETRY);
                } else {
                    self.set(State::Stopped);
                }
                self.fail(match failure {
                    Some(Err(e)) => ErrorCode::Download(e),
                    _ => ErrorCode::Crashed,
                });
            }
        }
    }

    fn signal(&mut self, signal: Signal) {
        let event = match signal {
            Signal::Game { dir, elevated } => Event::GameAttached { dir, elevated },
            Signal::GameClosed => Event::GameClosed,
            Signal::AddonOutdated(dir) => Event::AddonOutdated(dir),
            Signal::Recording(on) => {
                self.recording = on;
                Event::Recording(on)
            }
            Signal::ModelReady(language) => Event::ModelReady(language),
            Signal::ModelMissing(language) => return self.missing(language, None),
            Signal::ModelBroken(language) => {
                return self.missing(language, Some(ErrorCode::ModelBroken));
            }
            Signal::Microphone => Event::Error(ErrorCode::Microphone),
            Signal::Silent => Event::Error(ErrorCode::MicrophoneSilent),
            Signal::Speech => Event::Error(ErrorCode::Recognition),
            Signal::Delivery => Event::Error(ErrorCode::Delivery),
            Signal::Hotkeys => Event::Error(ErrorCode::Hotkeys),
        };
        self.emit(event);
    }

    /// Voice не открыл набор: докачать, если файлов нет или они испорчены.
    fn missing(&mut self, language: String, intact: Option<ErrorCode>) {
        // Запоздавший сигнал о прежнем языке не сбивает загрузку нового.
        if self
            .session
            .as_ref()
            .is_none_or(|s| s.language() != language)
        {
            return;
        }
        let Some(model) = self.backend.model(&language) else {
            self.fail(ErrorCode::UnknownLanguage);
            return;
        };
        if !self.intact(&model) {
            if self.retry.is_none() {
                self.fetch(language, model);
            }
        } else if let Some(code) = intact {
            self.fail(code);
        }
    }

    fn tick(&mut self) {
        if self.session.as_ref().is_some_and(|s| !s.alive()) {
            self.end_session();
            self.cancel_download();
            self.set(State::Stopped);
            self.fail(ErrorCode::Crashed);
        }
        if let Some(session) = &self.session {
            let language = session.language();
            // Язык могли сменить в игре.
            if language != self.language {
                self.retry = None;
                self.speak(language.clone());
                self.missing(language, None);
            }
        }
        if self.retry.is_some_and(|t| Instant::now() >= t) {
            self.retry = None;
            if self.session.is_some() {
                self.missing(self.language.clone(), None);
            }
        }
        if self.state == State::OldProgram && self.checked.elapsed() >= OTHER_EVERY {
            self.checked = Instant::now();
            if !self.backend.other_running() {
                self.set(State::Stopped);
            }
        }
    }
}
