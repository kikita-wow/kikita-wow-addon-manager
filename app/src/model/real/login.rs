//! Вход по профилю настоящим ядром и то, что о готовности знает только программа.

use std::path::Path;

use kikita_login::{Command as Ask, ErrorCode, Event as Reply, Game, Host, Service, Vault};

use super::*;
use crate::model::data::Panel;

/// Исполнитель команд входа: настоящий сервис или подмена в тестах.
pub trait LoginPort {
    fn send(&self, command: Ask);
}

impl LoginPort for Service {
    fn send(&self, command: Ask) {
        Service::send(self, command);
    }
}

pub type Sink = Box<dyn Fn(Reply) + Send + Sync>;
pub type PortFactory = Box<dyn FnOnce(&Path, Arc<dyn Host>, Sink) -> Box<dyn LoginPort>>;

pub struct LoginSetup {
    pub port: PortFactory,
    /// Хранилище паролей для полного удаления; `None` — не трогать.
    pub vault: Option<Arc<dyn Vault>>,
    /// Папка EXE, откуда переносятся профили прежней программы.
    pub migrate: Option<PathBuf>,
}

/// Входа нет: ни одна команда не доходит до системы.
struct Off(Sink);

impl LoginPort for Off {
    fn send(&self, command: Ask) {
        if !matches!(command, Ask::Cancel) {
            (self.0)(Reply::Error(ErrorCode::Unavailable));
        }
    }
}

impl LoginSetup {
    /// Настоящая система: диспетчер паролей, окно игры, ввод.
    pub fn system(migrate: Option<PathBuf>) -> Self {
        Self {
            port: Box::new(|data, host, sink| Box::new(Service::system(data, host, sink))),
            vault: Some(kikita_login::system_vault()),
            migrate,
        }
    }

    /// Для проверок с отдельной папкой данных.
    pub fn off() -> Self {
        Self {
            port: Box::new(|_, _, sink| Box::new(Off(sink))),
            vault: None,
            migrate: None,
        }
    }
}

/// Хранилища нет: план удаления получает из него только файлы.
pub(super) struct NoVault;

impl Vault for NoVault {
    fn save(&self, _: &str, _: &str, _: &kikita_login::Secret) -> Result<(), ErrorCode> {
        Err(ErrorCode::Unavailable)
    }
    fn read(&self, _: &str) -> Result<kikita_login::Secret, ErrorCode> {
        Err(ErrorCode::Unavailable)
    }
    fn delete(&self, _: &str) -> Result<(), ErrorCode> {
        Err(ErrorCode::Unavailable)
    }
    fn list(&self) -> Result<Vec<String>, ErrorCode> {
        Err(ErrorCode::Unavailable)
    }
}

pub(super) struct LoginHost {
    pub platform: Arc<dyn Platform>,
    pub catalog: Vec<Listed>,
}

impl Host for LoginHost {
    fn addon_version(&self, game: &Game) -> Option<String> {
        let client = client_of(&game.client)?;
        let folder = ADDONS.iter().find(|a| a.panel == Panel::Login)?.folder;
        let addon = self.catalog.iter().find(|a| a.folder == folder)?;
        let installer = Installer::new(client, &*self.platform);
        match installer.state(&game.dir, &spec(addon, client)?) {
            Ok(AddonState::Installed { version }) => version,
            _ => None,
        }
    }
}

/// Папка аккаунта, если она одна, и адрес сервера, если все файлы игры согласны.
pub(super) fn hints(client: &Client, game: &Path) -> (String, String) {
    let join = |parts: &[&str]| parts.iter().fold(game.to_path_buf(), |p, s| p.join(s));
    let entries = |dir: &Path| {
        fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_dir())
    };
    let mut accounts: Vec<String> = entries(&join(client.settings).join("Account"))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.eq_ignore_ascii_case("SavedVariables"))
        .collect();
    let account = match accounts.len() {
        1 => accounts.remove(0),
        _ => String::new(),
    };
    let (locales, name) = client.locale_realmlist;
    let mut servers: Vec<String> = client
        .realmlists
        .iter()
        .map(|parts| join(parts))
        .chain(entries(&game.join(locales)).map(|e| e.path().join(name)))
        .filter_map(|path| fs::read(path).ok())
        .flat_map(|data| {
            String::from_utf8_lossy(&data)
                .lines()
                .filter_map(server_of)
                .collect::<Vec<_>>()
        })
        .collect();
    servers.sort();
    servers.dedup();
    let server = match servers.len() {
        1 => servers.remove(0),
        _ => String::new(),
    };
    (account, server)
}

/// `set realmlist <адрес>`, кавычки не обязательны.
fn server_of(line: &str) -> Option<String> {
    let mut words = line.trim_start_matches('\u{feff}').split_whitespace();
    let set = words.next()?.eq_ignore_ascii_case("set");
    let realmlist = words.next()?.eq_ignore_ascii_case("realmlist");
    let value = words.next()?.trim_matches('"');
    (set && realmlist && !value.is_empty()).then(|| value.to_ascii_lowercase())
}
