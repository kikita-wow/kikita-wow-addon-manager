//! Voice внутри общей программы: команды на входе, события на выходе, без окна и текстов.
//!
//! Всё долгое идёт в своих потоках. Паника становится событием [`ErrorCode::Crashed`] или
//! [`ErrorCode::Internal`], поэтому программе нужен `panic = "unwind"`.

#![deny(clippy::unwrap_used, clippy::expect_used)]

mod controller;
pub mod games;
pub mod migrate;
#[cfg(windows)]
mod real;

use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use controller::Voice;
pub use kikita_net::{Cancel, models::Model, progress::Progress};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Start,
    Stop,
    /// Код языка речи: `ru`, `en`.
    SetLanguage(String),
    /// Скачать модель выбранного языка, не запуская распознавание.
    PrepareModel,
    /// Отменить загрузку и ещё не состоявшийся запуск.
    Cancel,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Stopped,
    /// Качается модель.
    Preparing,
    Starting,
    /// Ждёт клавишу в игре (или саму игру).
    Running,
    Stopping,
    /// Микрофоном и клавишами владеет отдельный Voice или другая копия программы.
    OldProgram,
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    OldProgramRunning,
    Unsupported,
    UnknownLanguage,
    Download(kikita_net::Error),
    /// Настройки не прочитаны или не записаны.
    Settings,
    Migration,
    StartFailed,
    /// Поток Voice упал; микрофон и клавиши освобождены.
    Crashed,
    Internal,
    /// Файлы модели целы, но движок их не открыл.
    ModelBroken,
    Microphone,
    MicrophoneSilent,
    Recognition,
    /// Текст не введён в игру.
    Delivery,
    /// Часть клавиш не распознана или повторяется.
    Hotkeys,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    State(State),
    Language(String),
    /// Доступные языки речи: код и название. Приходит один раз после открытия.
    Languages(Vec<(String, String)>),
    Download(Progress),
    /// Модель языка на месте.
    ModelReady(String),
    Migrated {
        settings: bool,
        models: usize,
    },
    /// `elevated`: игра от администратора, а программа нет, ввод не дойдёт.
    GameAttached {
        dir: PathBuf,
        elevated: bool,
    },
    GameClosed,
    /// Запущена игра со старым или неполным аддоном Voice.
    AddonOutdated(PathBuf),
    Recording(bool),
    Error(ErrorCode),
}

/// Сообщения работающего Voice.
#[derive(Clone, Debug)]
pub enum Signal {
    Game { dir: PathBuf, elevated: bool },
    GameClosed,
    AddonOutdated(PathBuf),
    Recording(bool),
    ModelMissing(String),
    ModelReady(String),
    ModelBroken(String),
    Microphone,
    Silent,
    Speech,
    Delivery,
    Hotkeys,
}

pub type Signals = Box<dyn Fn(Signal) + Send>;

/// Всё, что касается системы и самого Voice. В тестах подменяется.
pub trait Backend: Send + Sync + 'static {
    fn supported(&self) -> bool;
    /// Держит ли Voice кто-то другой. Спрашивают, только пока свой не запущен.
    fn other_running(&self) -> bool;
    fn language(&self) -> Result<String, ErrorCode>;
    /// Сохранить язык при остановленном Voice.
    fn save_language(&self, language: &str) -> Result<(), ErrorCode>;
    /// Вернуть настройки по умолчанию при остановленном Voice. Файл остаётся на месте:
    /// иначе перенос из прежней программы вернул бы удалённое.
    fn reset_settings(&self) -> Result<(), ErrorCode>;
    fn model(&self, language: &str) -> Option<Model>;
    /// Все наборы каталога: по ним переносится скачанное прежними программами.
    fn models(&self) -> Vec<Model>;
    /// Код и название.
    fn languages(&self) -> Vec<(String, String)>;
    fn download(
        &self,
        model: &Model,
        root: &Path,
        cancel: &Cancel,
        progress: &mut dyn FnMut(&Progress),
    ) -> Result<(), kikita_net::Error>;
    fn start(&self, signals: Signals) -> Result<Box<dyn Session>, ErrorCode>;
}

/// Запущенный Voice. `Drop` обязан освобождать микрофон и клавиши.
pub trait Session: Send {
    fn alive(&self) -> bool;
    fn language(&self) -> String;
    fn set_language(&mut self, language: &str) -> Result<(), ErrorCode>;
    fn models_changed(&self);
    /// `false`: поток завершился с ошибкой.
    fn stop(self: Box<Self>) -> bool;
}

/// Где лежат данные. Модели общие для всех игр: `<data>/voice/models`.
#[derive(Clone, Debug)]
pub struct Places {
    pub data: PathBuf,
    /// Откуда один раз копируются настройки и модели прежних программ.
    pub old: Vec<PathBuf>,
}

impl Places {
    /// `program` — папка EXE программы; прежние места берутся у системы и рядом с ней.
    pub fn new(data: &Path, program: &Path) -> Self {
        #[cfg(windows)]
        let system = vec![kikita_wow_voice_input::platform::data_dir()];
        #[cfg(not(windows))]
        let system: Vec<PathBuf> = Vec::new();
        Self {
            data: data.to_path_buf(),
            old: system
                .into_iter()
                .chain([program.to_path_buf(), program.join("KikitaWoWVoice")])
                .collect(),
        }
    }

    pub fn home(&self) -> PathBuf {
        self.data.join("voice")
    }

    pub fn models(&self) -> PathBuf {
        self.home().join("models")
    }
}

/// Настоящий Voice. `games` — известные программе папки игр (нужны для языка по умолчанию).
pub fn system_backend(places: &Places, games: Vec<PathBuf>) -> Arc<dyn Backend> {
    #[cfg(windows)]
    return Arc::new(real::Real::new(places.home(), games));
    #[cfg(not(windows))]
    {
        let _ = (places, games);
        Arc::new(Unsupported)
    }
}

#[cfg(not(windows))]
struct Unsupported;

#[cfg(not(windows))]
impl Backend for Unsupported {
    fn supported(&self) -> bool {
        false
    }
    fn other_running(&self) -> bool {
        false
    }
    fn language(&self) -> Result<String, ErrorCode> {
        Err(ErrorCode::Unsupported)
    }
    fn save_language(&self, _: &str) -> Result<(), ErrorCode> {
        Err(ErrorCode::Unsupported)
    }
    fn reset_settings(&self) -> Result<(), ErrorCode> {
        Ok(())
    }
    fn model(&self, _: &str) -> Option<Model> {
        None
    }
    fn models(&self) -> Vec<Model> {
        Vec::new()
    }
    fn languages(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn download(
        &self,
        _: &Model,
        _: &Path,
        _: &Cancel,
        _: &mut dyn FnMut(&Progress),
    ) -> Result<(), kikita_net::Error> {
        Ok(())
    }
    fn start(&self, _: Signals) -> Result<Box<dyn Session>, ErrorCode> {
        Err(ErrorCode::Unsupported)
    }
}
