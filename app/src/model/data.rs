//! Описания клиентов, аддонов и модулей. Новый добавляется записью, а не веткой в коде.

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Клиенты описаны один раз — в таблице kikita-game.
pub use kikita_game::Client;

/// Что показывает карточка сверх общего.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Panel {
    None,
    /// Фоновый модуль: запуск, остановка, язык речи.
    Background,
    Login,
}

#[derive(Debug)]
pub struct AddonInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub short: &'static str,
    pub icon: &'static str,
    pub folder: &'static str,
    /// Прежние имена папки: их тоже удаляем.
    pub previous: &'static [&'static str],
    /// ID аддонов, нужных этому.
    pub needs: &'static [&'static str],
    /// Общая часть: уходит вместе с последним, кому нужна.
    pub library: bool,
    pub command: &'static str,
    pub panel: Panel,
    /// Пробный: помечен и не входит в «Установить всё».
    pub trial: bool,
    /// ID клиентов, для которых есть сборка (у модуля — на которых проверен).
    pub clients: &'static [&'static str],
    pub description: &'static str,
    pub version: &'static str,
    /// Размер загрузки в байтах.
    pub size: u64,
    pub notes: &'static [&'static str],
    /// Фоновый модуль программы, которым управляет карточка.
    pub module: Option<Module>,
    /// Данные игрока внутри папки аддона: переживают обновление.
    pub preserve: &'static [Keep],
}

/// Описание фонового модуля.
#[derive(Debug)]
pub struct Module {
    /// Имя для игрока: «Остановить Voice».
    pub name: &'static str,
}

/// Файл с одной таблицей Lua (только литералы).
#[derive(Debug)]
pub struct Keep {
    pub path: &'static str,
    pub variable: &'static str,
    pub fields: &'static [&'static str],
    pub max_len: u64,
}

impl AddonInfo {
    pub fn preserved(&self) -> Vec<kikita_game::Preserved> {
        use kikita_game::{Check, Preserved};
        self.preserve
            .iter()
            .map(|k| Preserved {
                path: k.path.into(),
                check: Check::LuaTable {
                    variable: k.variable.into(),
                    fields: k.fields.iter().map(|&f| f.into()).collect(),
                    max_len: k.max_len,
                },
            })
            .collect()
    }
}

/// Настройки, которые модуль Voice пишет для своего аддона.
const VOICE_STATE: Keep = Keep {
    path: "State.lua",
    variable: "KikitaWoWVoice_State",
    fields: &[
        "written",
        "stamp",
        "key",
        "mic",
        "lang",
        "words",
        "overlay",
        "mode",
        "bindings",
        "whisperTarget",
        "autoSend",
        "sounds",
        "mics",
        "id",
        "name",
    ],
    max_len: 64 * 1024,
};

pub struct Catalog {
    pub clients: &'static [Client],
    pub addons: &'static [AddonInfo],
}

impl Catalog {
    /// Все поддерживаемые клиенты одной строкой.
    pub fn client_names(&self) -> String {
        let names: Vec<_> = self.clients.iter().map(|c| c.short).collect();
        names.join(", ")
    }

    pub fn client(&self, id: &str) -> Option<&'static Client> {
        self.clients.iter().find(|c| c.id == id)
    }
}

/// Установка игры: папка и клиент в ней.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Installation {
    pub path: String,
    pub client: &'static str,
}

pub const WOTLK: &str = kikita_game::LEGACY_ID;

pub const CATALOG: Catalog = Catalog {
    clients: kikita_game::CLIENTS,
    addons: &ADDONS,
};

pub const ADDONS: [AddonInfo; 6] = [
    AddonInfo {
        id: "voice",
        name: "Kikita WoW Voice Input",
        short: "Voice Input",
        icon: "mic",
        folder: "KikitaWoWVoiceInput",
        previous: &["KikitaWoWVoice"],
        needs: &["ui"],
        library: false,
        command: "/kiv",
        panel: Panel::Background,
        trial: false,
        clients: &[WOTLK],
        description: "addon.voice.desc",
        version: "0.4.1",
        size: 4_000_000,
        notes: &["note.lib", "note.schema"],
        module: Some(Module { name: "Voice" }),
        preserve: &[VOICE_STATE],
    },
    AddonInfo {
        id: "who",
        name: "Kikita WoW Who Filter",
        short: "Who Filter",
        icon: "search-users",
        folder: "KikitaWoWWhoFilter",
        previous: &[],
        needs: &["ui"],
        library: false,
        command: "/kiuf",
        panel: Panel::None,
        trial: false,
        clients: &[WOTLK],
        description: "addon.who.desc",
        version: "0.3.1",
        size: 2_400_000,
        notes: &["note.lib", "note.native-controls"],
        module: None,
        preserve: &[],
    },
    AddonInfo {
        id: "inventory",
        name: "Kikita WoW Inventory",
        short: "Inventory",
        icon: "bag",
        folder: "KikitaWoWInventory",
        previous: &[],
        needs: &["ui"],
        library: false,
        command: "/kiinv",
        panel: Panel::None,
        trial: false,
        clients: &[WOTLK],
        description: "addon.inventory.desc",
        version: "0.3.1",
        size: 2_100_000,
        notes: &["note.lib", "note.slots"],
        module: None,
        preserve: &[],
    },
    AddonInfo {
        id: "center",
        name: "Kikita WoW Addon Center",
        short: "Addon Center",
        icon: "hub",
        folder: "KikitaWoWAddonCenter",
        previous: &[],
        needs: &["ui"],
        library: false,
        command: "/kikita",
        panel: Panel::None,
        trial: false,
        clients: &[WOTLK],
        description: "addon.center.desc",
        version: "0.3.1",
        size: 1_800_000,
        notes: &["note.lib", "note.cards", "note.transfer-text"],
        module: None,
        preserve: &[],
    },
    AddonInfo {
        id: "ui",
        name: "Kikita WoW UI",
        short: "UI",
        icon: "palette",
        folder: "KikitaWoWUI",
        previous: &[],
        needs: &[],
        library: true,
        command: "/kui",
        panel: Panel::None,
        trial: false,
        clients: &[WOTLK],
        description: "addon.ui.desc",
        version: "0.2.1",
        size: 2_900_000,
        notes: &["note.blizzard", "note.templates", "note.themes"],
        module: None,
        preserve: &[],
    },
    AddonInfo {
        id: "login",
        name: "Kikita WoW Advanced Login",
        short: "Advanced Login",
        icon: "key",
        folder: "KikitaWoWAdvancedLogin",
        previous: &[],
        needs: &["ui"],
        library: false,
        command: "/kial",
        panel: Panel::Login,
        trial: true,
        clients: &[WOTLK],
        description: "addon.login.desc",
        version: "0.1.1",
        size: 1_500_000,
        notes: &["note.lib", "note.permissions"],
        module: None,
        preserve: &[],
    },
];

/// Те же описания для ядра удаления.
pub fn products() -> Vec<kikita_game::uninstall::Product> {
    ADDONS
        .iter()
        .map(|a| kikita_game::uninstall::Product {
            id: a.id.into(),
            folders: std::iter::once(a.folder)
                .chain(a.previous.iter().copied())
                .map(Into::into)
                .collect(),
            needs: a.needs.iter().map(|&n| n.into()).collect(),
            library: a.library,
        })
        .collect()
}

pub mod msg {
    pub const PICK_FOLDER: &str = "msg.pick-folder";
    pub const INVALID_GAME: &str = "msg.invalid-game";
    pub const CHECKING: &str = "msg.checking";
    pub const CHECKED: &str = "msg.checked";
    pub const INSTALL_START: &str = "msg.install-start";
    pub const CLOSE_GAME: &str = "msg.close-game";
    pub const STOP_VOICE: &str = "msg.stop-voice";
    pub const STOP_FIRST: &str = "err.stop-first";
    pub const BUSY: &str = "msg.busy";
    pub const OFFLINE: &str = "msg.offline";
    pub const LIMIT: &str = "msg.limit";
    pub const UNKNOWN_VERSION: &str = "msg.unknown-version";
    pub const MODULE_STARTING: &str = "msg.module-starting";
    pub const MODULE_STARTED: &str = "msg.module-started";
    pub const MODULE_STOPPING: &str = "msg.module-stopping";
    pub const MODULE_STOPPED: &str = "msg.module-stopped";
    pub const CLOSE_BEFORE_LAUNCH: &str = "msg.close-before-launch";
    pub const NEED_PROFILE: &str = "msg.need-profile";
    pub const NEED_FOLDER_NAME: &str = "msg.need-folder-name";
    pub const NEED_SERVER: &str = "msg.need-server";
    pub const NEED_ACCOUNT: &str = "msg.need-account";
    pub const NEED_PASSWORD: &str = "msg.need-password";
    pub const PROFILE_NOT_FOUND: &str = "msg.profile-not-found";
    pub const PROFILE_SAVED: &str = "msg.profile-saved";
    pub const FORGOTTEN: &str = "msg.forgotten";
    pub const LAUNCHING: &str = "msg.launching";
    pub const FILLED: &str = "msg.filled";
    pub const SUBMITTED: &str = "msg.submitted";
    pub const SIGNED_IN: &str = "msg.signed-in";
    pub const CONFIRM_FORGET: &str = "msg.confirm-forget";
}
