use std::{fmt, io, path::Path, path::PathBuf};

/// Где сработал тайм-аут.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Connect,
    Response,
    /// Данные перестали идти.
    Data,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BadResponse {
    /// HTML вместо данных или 511: вход в сеть (Wi-Fi) либо прокси.
    Portal,
    Malformed,
    /// У файла релиза нет пригодной SHA-256.
    MissingDigest,
    /// Слишком много перенаправлений или нет Location.
    Redirect,
}

/// Ошибка с данными; тексты для игрока составляет программа.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Offline,
    HostNotFound {
        host: String,
    },
    /// Соединение сброшено, отклонено или оборвано.
    Connection {
        host: String,
    },
    Timeout {
        host: String,
        stage: Stage,
    },
    Tls {
        host: String,
        /// Сертификат «просрочен» или «ещё не действует»: вероятно, неверные часы.
        clock_suspect: bool,
        detail: String,
    },
    /// Лимит запросов; `until` — секунды Unix, когда он снимется.
    RateLimited {
        until: u64,
    },
    Server {
        status: u16,
        retry_after: Option<u64>,
    },
    NotFound,
    Http {
        status: u16,
    },
    BadResponse(BadResponse),
    /// Адрес вне разрешённых (в том числе после перенаправления).
    ForbiddenUrl {
        url: String,
    },
    TooLarge {
        limit: u64,
    },
    SizeMismatch {
        expected: u64,
        got: u64,
    },
    ChecksumMismatch,
    /// Архив не соответствует описанию.
    BadArchive {
        detail: String,
    },
    InvalidCatalog {
        detail: String,
    },
    /// Данные имеют более новый формат, чем понимает программа.
    NeedsNewerApp,
    /// Отмена игроком: временные файлы удалены.
    Cancelled,
    /// Остановка (например, закрытие программы): скачанное сохранено.
    Suspended,
    /// Тот же файл уже скачивается.
    Busy {
        path: PathBuf,
    },
    /// `needed` — сколько всего байт требуется, если известно.
    NoSpace {
        needed: Option<u64>,
    },
    /// Файл удалён или удерживается (часто антивирусом).
    FileBlocked {
        path: PathBuf,
    },
    Disk {
        path: PathBuf,
        kind: io::ErrorKind,
    },
}

impl Error {
    /// Есть ли смысл повторить тот же запрос после паузы.
    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            Self::Offline
                | Self::HostNotFound { .. }
                | Self::Connection { .. }
                | Self::Timeout { .. }
                | Self::Server { .. }
        )
    }

    pub(crate) fn disk(path: &Path, error: &io::Error) -> Self {
        // ERROR_SHARING_VIOLATION и ERROR_LOCK_VIOLATION: std не даёт им своего вида.
        if cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33)) {
            return Self::FileBlocked { path: path.into() };
        }
        match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
                Self::NoSpace { needed: None }
            }
            io::ErrorKind::PermissionDenied => Self::FileBlocked { path: path.into() },
            kind => Self::Disk {
                path: path.into(),
                kind,
            },
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Только для журнала.
        write!(f, "{self:?}")
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s11_disk_full_is_reported_as_no_space() {
        let full = io::Error::from(io::ErrorKind::StorageFull);
        assert_eq!(
            Error::disk(Path::new("x"), &full),
            Error::NoSpace { needed: None }
        );
    }
}
