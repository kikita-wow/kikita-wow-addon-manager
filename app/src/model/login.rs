//! Тексты входа: на каждый код ошибки и этап ядра — свой ключ перевода.
//! «Что случилось и что сделать» записано в файлах языков.

use kikita_login::{ErrorCode, Stage};

macro_rules! codes {
    ($($code:ident),* $(,)?) => {
        /// Все коды ядра: тест проверяет, что у каждого есть текст.
        #[cfg(test)]
        pub const CODES: &[ErrorCode] = &[$(ErrorCode::$code),*];

        /// Полнота проверяется компилятором.
        pub fn error_key(code: ErrorCode) -> &'static str {
            match code {
                $(ErrorCode::$code => concat!("login.e.", stringify!($code)),)*
            }
        }
    };
}

codes!(
    Unavailable,
    Busy,
    Cancelled,
    Internal,
    GameNotFound,
    UnsupportedClient,
    BadServer,
    BadAccount,
    BadWtfAccount,
    BadPassword,
    PasswordRequired,
    ConsentMissing,
    ConsentStale,
    ConsentUnreadable,
    ProfileMissing,
    ProfileMismatch,
    ProfilePending,
    ProfileUnreadable,
    ProfileDamaged,
    AddonMissing,
    AddonIncompatible,
    ProfileWriteFailed,
    VaultSave,
    VaultRead,
    VaultDelete,
    PasswordNotSaved,
    PasswordRejected,
    ConfigUnreadable,
    AgreementsNeeded,
    Disturbed,
    WindowUnavailable,
    ServerUnconfirmed,
    ServerMismatch,
    ServerConfigChanged,
    GameAlreadyRunning,
    GameClosed,
    LaunchFailed,
    LaunchElevated,
    ProcessCheckFailed,
    LoginTimeout,
    InputInterrupted,
);

pub fn stage_key(stage: Stage) -> &'static str {
    match stage {
        Stage::SavingPassword => "login.stage.saving",
        Stage::Launching => "login.stage.launching",
        Stage::WaitingLoginScreen => "login.stage.waiting",
        Stage::Entering => "login.stage.entering",
    }
}
