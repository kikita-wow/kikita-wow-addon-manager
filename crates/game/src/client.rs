//! Таблица клиентов. Всё, чем клиенты различаются, записано только здесь.

/// Версия EXE: первые три числа из свойств файла.
pub type Version = (u16, u16, u16);

/// Путь внутри папки реестра Blizzard и имя значения с папкой игры.
#[derive(Clone, Copy, Debug)]
pub struct RegistryHint {
    /// Путь относительно `SOFTWARE` (платформа сама перебирает кусты и разрядности).
    pub key: &'static str,
    pub value: &'static str,
}

/// Описание клиента. Новый клиент — новая строка в [`CLIENTS`].
#[derive(Clone, Copy, Debug)]
pub struct Client {
    /// Постоянный ID.
    pub id: &'static str,
    pub title: &'static str,
    /// Короткое название для интерфейса.
    pub short: &'static str,
    /// Файлы, обязательные в папке игры (каждый — список частей пути).
    pub markers: &'static [&'static [&'static str]],
    /// Версия EXE игры.
    pub exe_version: Version,
    /// Имя EXE, которому верим, если версии в файле нет.
    pub fallback_exe: &'static str,
    /// Допустимые `## Interface:` аддонов.
    pub interfaces: &'static [u32],
    /// Папка аддонов внутри игры.
    pub addons: &'static [&'static str],
    /// Папка настроек игрока. Установка в неё не пишет.
    pub settings: &'static [&'static str],
    pub registry: &'static [RegistryHint],
    /// Файлы с адресом сервера относительно папки игры, по порядку проверки.
    pub realmlists: &'static [&'static [&'static str]],
    /// Папка с подпапками языков и имя файла адреса в них.
    pub locale_realmlist: (&'static str, &'static str),
}

/// Клиент для записей старого формата, где клиент не указан.
pub const LEGACY_ID: &str = "wotlk-335a";

pub const CLIENTS: &[Client] = &[Client {
    id: LEGACY_ID,
    title: "World of Warcraft 3.3.5a",
    short: "WoW 3.3.5a",
    markers: &[&["Data", "common.MPQ"]],
    exe_version: (3, 3, 5),
    fallback_exe: "Wow.exe",
    interfaces: &[30300],
    addons: &["Interface", "AddOns"],
    settings: &["WTF"],
    registry: &[
        RegistryHint {
            key: r"Blizzard Entertainment\World of Warcraft",
            value: "InstallPath",
        },
        RegistryHint {
            key: r"Blizzard Entertainment\World of Warcraft",
            value: "GamePath",
        },
    ],
    realmlists: &[
        &["realmlist.wtf"],
        &["Data", "realmlist.wtf"],
        &["WTF", "Config.wtf"],
    ],
    locale_realmlist: ("Data", "realmlist.wtf"),
}];

impl Client {
    /// Версия игры для подписей: `3.3.5`.
    pub fn version_text(&self) -> String {
        let (a, b, c) = self.exe_version;
        format!("{a}.{b}.{c}")
    }
}

/// Неизвестный клиент не угадывается.
pub fn by_id(id: &str) -> Option<&'static Client> {
    CLIENTS.iter().find(|c| c.id == id)
}
