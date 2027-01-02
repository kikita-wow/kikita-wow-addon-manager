use std::fmt;
use std::io;
use std::path::PathBuf;

use crate::client::Version;

/// Почему сборка аддона отвергнута.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArchiveError {
    /// Не читается как ZIP.
    Broken,
    Checksum,
    /// Чужой или опасный путь.
    Path(String),
    Duplicate(String),
    Link(String),
    TooLarge,
    TooManyFiles,
    MissingToc,
    /// В TOC указан файл, которого нет.
    MissingFile(String),
    Version {
        expected: String,
        found: Option<String>,
    },
    Interface {
        found: Vec<u32>,
    },
    /// Сборка не объявляет этот клиент.
    Client {
        client: String,
    },
}

/// Ошибка с данными. Текст для игрока составляет программа.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    NotGame {
        dir: PathBuf,
    },
    /// Игра другой версии.
    WrongVersion {
        dir: PathBuf,
        found: Version,
    },
    /// `pid == None` — проверить не удалось, считаем запущенной.
    GameRunning {
        pid: Option<u32>,
    },
    NoPermission {
        path: PathBuf,
    },
    Busy {
        path: PathBuf,
    },
    NoSpace {
        path: PathBuf,
        need: Option<u64>,
        free: Option<u64>,
    },
    BadArchive(ArchiveError),
    /// Аддон изменён: сохраняемый файл не прошёл проверку или меняется во время установки.
    AddonModified {
        path: PathBuf,
    },
    /// Ссылка, junction или файл на месте папки.
    UnsafePath {
        path: PathBuf,
    },
    /// Неверное описание аддона.
    BadSpec,
    /// Другая установка уже идёт.
    AnotherOperation,
    Cancelled,
    /// Не удалась замена и откат; копия цела, восстановление повторится при запуске.
    RollbackFailed {
        backup: PathBuf,
        cause: Box<Error>,
    },
    /// Журнал восстановления не читается или нечего восстанавливать.
    Recovery {
        journal: PathBuf,
    },
    /// Настройки записаны более новой программой.
    NewerSettings {
        format: u32,
    },
    Io {
        path: PathBuf,
        kind: io::ErrorKind,
        code: Option<i32>,
    },
}

impl fmt::Display for Error {
    /// Только для журнала.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for Error {}

impl From<ArchiveError> for Error {
    fn from(e: ArchiveError) -> Self {
        Self::BadArchive(e)
    }
}
