//! Граница с системой: запуск игры и ввод в её окно. В тестах подменяется.

use std::path::Path;

use crate::client::Game;
use crate::error::Res;
use crate::flow::LoginOutcome;
use crate::identity::CredentialKey;
use crate::secret::{Secret, Vault};
use crate::service::Stage;

pub(crate) struct LoginJob<'a> {
    pub game: &'a Game,
    pub key: &'a CredentialKey,
    /// Имя, которое игра подставит сама.
    pub shown: Option<&'a str>,
    /// Отправить вход, а не только заполнить поля.
    pub submit: bool,
    /// Отмена и актуальность разрешения; проверяется перед каждым опасным шагом.
    pub allowed: &'a dyn Fn() -> bool,
    pub vault: &'a dyn Vault,
    pub stage: &'a dyn Fn(Stage),
}

impl LoginJob<'_> {
    pub fn read_secret(&self) -> Res<Secret> {
        self.vault.read(&self.key.target())
    }
}

pub(crate) trait Backend: Send + Sync {
    fn available(&self) -> bool;
    /// Совпадает ли адрес сервера в файлах игры с профилем.
    fn verify_server(&self, game: &Game, key: &CredentialKey) -> Res<()>;
    /// Запуск без входа.
    fn launch(&self, game: &Game, game_exe: &Path) -> Res<()>;
    /// Запуск и не более одной попытки входа.
    fn login(&self, job: LoginJob<'_>) -> Res<LoginOutcome>;
}
