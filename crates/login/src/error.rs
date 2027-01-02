//! Ошибки — только коды. Тексты для игрока составляет программа.

macro_rules! codes {
    ($($(#[$doc:meta])* $name:ident,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum ErrorCode { $($(#[$doc])* $name,)* }
        impl ErrorCode {
            /// Постоянный код для журнала и таблицы переводов.
            pub fn code(self) -> &'static str {
                match self { $(Self::$name => stringify!($name),)* }
            }
        }
    };
}

codes! {
    /// Действие доступно только в Windows.
    Unavailable,
    /// Уже выполняется другая команда.
    Busy,
    Cancelled,
    /// Внутренняя ошибка (паника).
    Internal,
    GameNotFound,
    UnsupportedClient,
    BadServer,
    BadAccount,
    BadWtfAccount,
    BadPassword,
    PasswordRequired,
    /// В игре не включено запоминание или интерфейс не перезагружен.
    ConsentMissing,
    /// Настройки игры старее уже виденных или разрешение отозвано.
    ConsentStale,
    ConsentUnreadable,
    ProfileMissing,
    /// Другой аккаунт или сервер: сначала удалить профиль.
    ProfileMismatch,
    /// Старая запись хранилища ещё не очищена.
    ProfilePending,
    ProfileUnreadable,
    /// Файл профиля повреждён: удалить или сохранить заново.
    ProfileDamaged,
    AddonMissing,
    AddonIncompatible,
    /// Настройки клиента не прочитаны: вид экрана входа неизвестен.
    ConfigUnreadable,
    ProfileWriteFailed,
    VaultSave,
    VaultRead,
    VaultDelete,
    PasswordNotSaved,
    /// В игре ещё не приняты соглашения: экрана входа нет.
    AgreementsNeeded,
    /// Сервер уже отказал этому имени и паролю: ждём, пока игрок их исправит.
    PasswordRejected,
    /// Игрок щёлкнул или печатал в игре во время ввода: пароль не введён.
    Disturbed,
    WindowUnavailable,
    ServerUnconfirmed,
    ServerMismatch,
    ServerConfigChanged,
    GameAlreadyRunning,
    GameClosed,
    LaunchFailed,
    /// Игра запускается только от имени администратора.
    LaunchElevated,
    ProcessCheckFailed,
    LoginTimeout,
    InputInterrupted,
}

impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for ErrorCode {}

pub type Res<T> = Result<T, ErrorCode>;
