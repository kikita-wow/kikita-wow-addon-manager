//! Управление Voice вне потока окна. Перехватчики включаются только по Start.

use kikita_wow_voice_input::{config::Config, platform::Microphone, runtime::Runtime};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread::{self, JoinHandle},
    time::Duration,
};

pub enum Command {
    Start(PathBuf),
    Stop,
    Read,
    Save(Config),
    Microphones,
    Shutdown,
}
pub enum Event {
    Running(Result<(), String>),
    Stopped(Result<(), String>),
    Settings(Result<Config, String>),
    Saved(Result<(), String>),
    Microphones(Result<Vec<Microphone>, String>),
    Notice(String),
    Closed,
}

pub struct Controller {
    pub commands: Sender<Command>,
    pub events: Receiver<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Controller {
    pub fn new() -> Self {
        let (commands, rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let thread = thread::spawn(move || {
            // WASAPI и перечисление микрофонов требуют COM в вызывающем потоке.
            kikita_wow_voice_input::platform::init_thread();
            let mut runtime: Option<Runtime> = None;
            loop {
                if let Some(active) = runtime.as_ref() {
                    while let Some(message) = active.try_notification() {
                        let _ = tx.send(Event::Notice(message));
                    }
                    if !active.is_running() {
                        let result = runtime.take().unwrap().stop();
                        let _ = tx.send(Event::Stopped(
                            result.and(Err("Voice неожиданно остановился".into())),
                        ));
                    }
                }
                match rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(Command::Start(game)) => {
                        let result = if runtime.is_some() {
                            Err("Voice уже запущен".into())
                        } else {
                            Runtime::start(game).map(|r| {
                                runtime = Some(r);
                            })
                        };
                        let _ = tx.send(Event::Running(result));
                    }
                    Ok(Command::Stop) => {
                        let result = runtime.take().map_or(Ok(()), Runtime::stop);
                        let _ = tx.send(Event::Stopped(result));
                    }
                    Ok(Command::Read) => {
                        let result = runtime
                            .as_ref()
                            .map_or_else(Config::load_checked, |r| Ok(r.settings()));
                        let _ = tx.send(Event::Settings(result));
                    }
                    Ok(Command::Save(settings)) => {
                        let result = match runtime.as_ref() {
                            Some(r) => r.update_settings(settings),
                            None => {
                                kikita_wow_voice_input::runtime::save_stopped_settings(settings)
                            }
                        };
                        let _ = tx.send(Event::Saved(result));
                    }
                    Ok(Command::Microphones) => {
                        let _ = tx.send(Event::Microphones(
                            kikita_wow_voice_input::platform::microphones(),
                        ));
                    }
                    Ok(Command::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                        if let Some(r) = runtime.take() {
                            let _ = r.stop();
                        }
                        let _ = tx.send(Event::Closed);
                        break;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                }
            }
        });
        Self {
            commands,
            events,
            thread: Some(thread),
        }
    }

    /// Вызывать после события Closed.
    pub fn join(&mut self) {
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
