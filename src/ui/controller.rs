//! Управление Voice вне потока окна. Перехватчики включаются только по Start.

use kikita_wow_voice_input::runtime::Runtime;
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread::{self, JoinHandle},
    time::Duration,
};

pub enum Command {
    Start(PathBuf),
    Stop,
    Shutdown,
}
pub enum Event {
    Running(Result<(), String>),
    Stopped(Result<(), String>),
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
            // Платформенный поток Voice владеет своими COM-ресурсами.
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
