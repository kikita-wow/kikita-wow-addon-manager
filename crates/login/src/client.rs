//! Игра: папка и ID клиента из `kikita-game`. Здесь — только то, что нужно входу
//! и чего нет в общей таблице. Новый клиент — новая строка [`LOGIN_CLIENTS`].

use std::path::{Path, PathBuf};

use kikita_game::Client;
use kikita_game::detect::{Probe, probe};
use kikita_game::platform::{Platform, System};

use crate::error::{ErrorCode as E, Res};

/// Выбранная игрой установка.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub dir: PathBuf,
    pub client: String,
}

pub(crate) struct LoginClient {
    pub id: &'static str,
    /// Файл разрешений игрового аддона внутри `<settings>/Account/<имя>/`.
    pub consent: &'static [&'static str],
    /// Имя таблицы в этом файле.
    pub consent_variable: &'static str,
    /// Настройки клиента и имя настройки с запомненным аккаунтом.
    pub config: &'static [&'static str],
    pub account_setting: &'static str,
    /// Настройки «соглашение принято».
    pub agreements: &'static [&'static str],
    /// Журнал, который игра пишет при загрузке экрана входа.
    pub screen_log: &'static [&'static str],
    /// Журнал с ответом сервера на вход.
    pub connection_log: &'static [&'static str],
    /// Классы главного окна игры.
    pub windows: &'static [&'static str],
    /// Ответы сервера, после которых имя и пароль надо исправить. Сравнивается начало.
    pub rejections: &'static [&'static str],
    /// Самая старая версия игрового аддона, с которой вход совместим. Более новые
    /// подходят: формат файла разрешений проверяется отдельно при чтении.
    pub min_addon: [u32; 3],
}

/// Ошибка запуска: отказ из-за прав администратора отличается от прочих.
pub(crate) fn launch_error(e: std::io::Error) -> E {
    const ELEVATION_REQUIRED: i32 = 740;
    if cfg!(windows) && e.raw_os_error() == Some(ELEVATION_REQUIRED) {
        E::LaunchElevated
    } else {
        E::LaunchFailed
    }
}

const LOGIN_CLIENTS: &[LoginClient] = &[LoginClient {
    id: kikita_game::LEGACY_ID,
    consent: &["SavedVariables", "KikitaWoWAdvancedLogin.lua"],
    consent_variable: "KikitaWoWAdvancedLoginDB",
    config: &["WTF", "Config.wtf"],
    account_setting: "accountName",
    agreements: &["readTOS", "readEULA"],
    screen_log: &["Logs", "GlueXML.log"],
    connection_log: &["Logs", "connection.log"],
    windows: &["GxWindowClassD3d", "GxWindowClassOpenGl"],
    rejections: &["LOGIN_UNKNOWN_ACCOUNT", "LOGIN_INCORRECT_PASSWORD"],
    min_addon: [0, 1, 1],
}];

/// `0.1.10` или `v0.1.10-beta` → `[0, 1, 10]`; иначе `None`.
pub(crate) fn addon_version(text: &str) -> Option<[u32; 3]> {
    let text = text.trim();
    let core = text.strip_prefix('v').unwrap_or(text);
    let core = core.split(['-', '+', ' ']).next()?;
    let mut parts = core.split('.').map(|p| p.parse().ok());
    let version = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(version)
}

pub(crate) fn rules(id: &str) -> Res<(&'static Client, &'static LoginClient)> {
    let client = kikita_game::client::by_id(id).ok_or(E::UnsupportedClient)?;
    let login = LOGIN_CLIENTS
        .iter()
        .find(|c| c.id == id)
        .ok_or(E::UnsupportedClient)?;
    Ok((client, login))
}

/// EXE игры по содержимому папки, а не по имени.
pub(crate) fn find_exe(game: &Game) -> Res<PathBuf> {
    find_exe_with(&System, game)
}

pub(crate) fn find_exe_with(platform: &dyn Platform, game: &Game) -> Res<PathBuf> {
    let (client, _) = rules(&game.client)?;
    match probe(platform, client, &game.dir) {
        Probe::Game(found) => Ok(found.exe),
        _ => Err(E::GameNotFound),
    }
}

/// Есть ли на пути ссылка или junction.
pub(crate) fn has_link(path: &Path) -> bool {
    path.ancestors().any(|p| {
        std::fs::symlink_metadata(p).is_ok_and(|m| {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                m.file_attributes() & 0x400 != 0
            }
            #[cfg(not(windows))]
            {
                m.file_type().is_symlink()
            }
        })
    })
}
