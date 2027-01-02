//! Единственная граница между логикой и внешним миром: команды туда, события обратно.
//! За ней имитация (`sim`) или настоящее ядро (`real`); экраны и `Store` их не различают.

use std::collections::BTreeSet;

use kikita_game::uninstall::{Reason, Step};
/// Состояние фонового модуля.
pub use kikita_voice::State as ModuleState;

use super::cases::Case;
use super::data::{Installation, Panel};
use super::i18n::{Arg, Msg};
use super::progress::View;
use super::store::{Network, Stage};

/// Что известно сразу при запуске, без обращения к сети и дискам игры.
#[derive(Default)]
pub struct Launch {
    /// Игры из настроек программы.
    pub games: Vec<Installation>,
    /// Свои имена игр: `(путь, имя)`.
    pub names: Vec<(String, String)>,
    /// Папка прошлого запуска.
    pub selected: Option<Installation>,
    /// Почему прошлой папкой сейчас нельзя пользоваться.
    pub selected_error: Option<Case>,
    /// Обновления для неё уже проверены (имеет смысл только у имитации).
    pub checked: bool,
    pub network: Option<Network>,
    pub running: bool,
    /// Новая версия набора моделей: `(нужна новая программа)`.
    pub model_update: Option<bool>,
    /// Случай, о котором программа сообщает сразу.
    pub incident: Option<Case>,
    /// Установка, прерванная закрытием программы: продолжить после проверки.
    pub resume: Vec<&'static str>,
    /// Папка игры, для которой она начиналась.
    pub resume_at: String,
    /// Модули, которые игрок велел включать вместе с программой.
    pub with_app: BTreeSet<String>,
    /// Запуск вместе с системой; `None` — здесь не поддерживается.
    pub autostart: Option<Autostart>,
    /// Папка EXE, откуда перенести профили входа прежней программы.
    pub migrate: Option<std::path::PathBuf>,
}

/// Сборка, которую можно поставить.
#[derive(Clone, Debug)]
pub struct Target {
    pub version: String,
    /// Берётся из самой программы, без сети.
    pub bundled: bool,
}

/// Что известно об аддоне выбранной установки.
#[derive(Clone, Debug)]
pub struct AddonRow {
    pub id: &'static str,
    pub installed: Option<String>,
    /// Установлен не полностью.
    pub broken: bool,
    pub target: Option<Target>,
    /// Почему эту сборку поставить нельзя.
    pub blocked: Option<&'static str>,
    /// Эта сборка программы такой продукт не ставит.
    pub excluded: bool,
    /// Почему отозвана установленная версия.
    pub revoked: Option<Reasons>,
}

/// Причина из подписанного каталога на обоих языках.
pub use kikita_net::versions::Text as Reasons;

/// Новая версия самой программы.
#[derive(Clone, Debug)]
pub struct Offer {
    pub from: String,
    pub to: String,
    /// Эта версия уже не встала: «Обновить всё» её само не берёт.
    pub failed: bool,
    /// С нынешней версии обновиться нельзя: программу скачивают заново.
    pub too_old: bool,
}

#[derive(Debug)]
pub enum ProgramEvent {
    /// Что каталог говорит о программе.
    Offer {
        offer: Option<Offer>,
        /// Почему отозвана нынешняя версия.
        revoked: Option<Reasons>,
    },
    Progress(View),
    /// `key` — текст для игрока, `detail` — для журнала.
    Failed {
        key: &'static str,
        detail: String,
    },
    Cancelled,
    /// Замена начата: программу пора закрыть.
    Restarting,
    /// Работает уже новая версия.
    Updated(String),
    /// Новая версия не встала, работает прежняя.
    RolledBack,
    /// Что осталось сделать после перезапуска.
    Resume {
        game: Option<String>,
        ids: Vec<&'static str>,
        /// Модули, работавшие до перезапуска.
        modules: Vec<&'static str>,
    },
}

#[derive(Clone, Debug)]
pub struct Item {
    pub id: &'static str,
    pub repair: bool,
    /// Обновляется только модель речи.
    pub model_only: bool,
    pub panel: Panel,
    /// Встроенная сборка: загружать нечего.
    pub offline: bool,
    /// Сколько байт модели предстоит скачать.
    pub model: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct Plan {
    /// Номер запуска: события отменённого запуска отбрасываются.
    pub run: u32,
    pub installation: Installation,
    pub items: Vec<Item>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    /// Всё наше с компьютера.
    All,
    /// Один аддон выбранной игры.
    Addon(&'static str),
}

/// Что удалится на одном этапе.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemovalRow {
    pub step: Step,
    /// Верхние папки и файлы.
    pub paths: Vec<String>,
    /// Сколько файлов.
    pub files: usize,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemovalPlan {
    pub rows: Vec<RemovalRow>,
    /// Какие аддоны уходят (для одного — он сам и ненужные общие части).
    pub addons: Vec<&'static str>,
    /// Файл самой программы, который она не удаляет.
    pub remains: Option<String>,
    /// Что удалить не получится, и почему. `Kept` — нужно чужому аддону.
    pub left: Vec<(Step, String, Reason)>,
    /// Игры неизвестного клиента: их программа не трогает.
    pub unknown: Vec<String>,
}

#[derive(Debug)]
pub enum RemovalEvent {
    Planned(RemovalPlan),
    /// Ждём закрытия игры.
    Waiting,
    Step(Step),
    Done {
        /// Что осталось и почему.
        left: Vec<(Step, String, Reason)>,
        /// Отменено: ничего не тронуто.
        untouched: bool,
        /// Удаляли всё, и повторять нечего.
        wiped: bool,
    },
}

use super::autostart::Autostart;

/// Что окно просит у фонового модуля.
#[derive(Debug)]
pub enum ModuleCommand {
    Start,
    Stop,
    /// Язык речи; недостающий набор сначала скачивается, прежний язык до этого работает.
    SetLanguage(String),
    /// Отменить загрузку и ещё не состоявшийся запуск.
    Cancel,
    /// Удалить скачанный набор.
    RemovePack(String),
    /// Включать вместе с программой.
    WithApp(bool),
}

/// Язык речи из каталога моделей.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Language {
    pub code: String,
    /// Название на самом языке.
    pub name: String,
    /// Набор, который его распознаёт: общий у нескольких языков.
    pub pack: String,
    /// Размер набора в байтах.
    pub bytes: u64,
    pub installed: bool,
}

/// Загрузка набора речи.
#[derive(Clone, Debug)]
pub struct SpeechDownload {
    pub code: String,
    pub view: View,
    /// Загрузка окончена, программа проверяет файл.
    pub checking: bool,
}

/// Что мешает модулю; тексты — в файлах языков.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Problem {
    OldProgram,
    NoModel,
    ModelBroken,
    Download,
    Microphone,
    Silent,
    Hotkeys,
    Elevated,
    /// У запущенной игры нет аддона модуля или он старый.
    NoAddon,
    Settings,
    StartFailed,
    Crashed,
    Recognition,
    Delivery,
    Unsupported,
}

#[derive(Debug)]
pub enum ModuleEvent {
    State(ModuleState),
    Speech {
        active: String,
        languages: Vec<Language>,
    },
    /// `None` — загрузки нет.
    Download(Option<SpeechDownload>),
    /// Набор не скачался или не открылся: прежний язык работает.
    SpeechFailed {
        code: String,
        case: Case,
    },
    Problem(Problem),
    Solved(Problem),
}

#[derive(Debug)]
pub enum Command {
    /// Составить список удаляемого.
    PlanRemoval {
        /// Номер запроса: события прежних отбрасываются.
        seq: u32,
        scope: Scope,
        at: Installation,
        settings: bool,
    },
    /// Удалить по списку; повторный вызов составляет его заново.
    Remove {
        seq: u32,
        scope: Scope,
        at: Installation,
        settings: bool,
    },
    /// Действует, пока ждём игру.
    CancelRemoval,
    /// Восстановить прерванные замены во всех известных играх.
    Recover,
    Search,
    /// Проверить выбранную игроком папку.
    Select(String),
    /// Системное окно выбора папки.
    Browse,
    /// Только что установлено (без сети).
    Local(Installation),
    Check(Installation),
    Install(Plan),
    CancelInstall,
    WaitGame(Installation),
    CancelWait,
    /// Запустить игру; ответ — `Running` или `PlayFailed`.
    Play(Installation),
    /// Открыта ли игра; если да — сообщить, когда закроется.
    Probe(Installation),
    /// Пока игра не выбрана: ждать, что её запустят.
    WatchGames(bool),
    /// Своё имя игры; пустое — убрать.
    Rename {
        path: String,
        name: String,
    },
    /// Убрать игру из списка. Файлы игры не трогаются.
    Forget(String),
    Module {
        id: &'static str,
        command: ModuleCommand,
    },
    SetAutostart(Autostart),
    /// Спросить только о программе: игра ещё не выбрана.
    CheckProgram,
    /// Обновить программу; остальное сохраняется на диске и делается после перезапуска.
    UpdateProgram {
        game: Option<String>,
        ids: Vec<&'static str>,
        modules: Vec<&'static str>,
    },
    CancelProgram,
    /// Забрать сохранённое перед перезапуском; ответ — `ProgramEvent::Resume`.
    TakeQueue,
    /// Отложенная установка должна пережить закрытие программы.
    SaveQueue {
        path: String,
        ids: Vec<&'static str>,
    },
    /// Вход по профилю; команды по одной, ответ — `Event::Login`.
    Login(kikita_login::Command),
}

#[derive(Debug)]
pub enum RunEvent {
    /// Установка не началась.
    Refused {
        case: Case,
        missing_mb: usize,
    },
    Start(&'static str),
    Stage {
        id: &'static str,
        stage: Stage,
    },
    /// `own` — идущая загрузка этого аддона; пока она есть, установку можно отменить.
    Progress {
        own: Option<View>,
        overall: View,
    },
    Retry(&'static str),
    Rollback {
        id: &'static str,
        stage: Stage,
    },
    Warning {
        id: &'static str,
        case: Case,
    },
    Done {
        id: &'static str,
        version: String,
        replaced: bool,
    },
    Failed {
        id: &'static str,
        case: Case,
        detail: Option<Msg>,
    },
    /// Игра открыта: остальное — после закрытия.
    Waiting {
        rest: Vec<&'static str>,
    },
    Finished,
}

#[derive(Debug)]
pub enum Event {
    Found(Installation),
    SearchDone,
    Selected(Installation),
    /// В выбранной папке несколько игр.
    Several(Vec<Installation>),
    Rejected {
        path: String,
        case: Case,
    },
    Local {
        path: String,
        rows: Vec<AddonRow>,
    },
    Checked {
        path: String,
        rows: Vec<AddonRow>,
        network: Network,
        problem: Option<Case>,
        running: bool,
    },
    Recovered(Case),
    GameClosed,
    Browsed(String),
    Running {
        path: String,
        running: bool,
    },
    PlayFailed {
        path: String,
        reason: Arg,
    },
    /// Замечена запущенная игра.
    Detected(Installation),
    Run {
        run: u32,
        event: RunEvent,
    },
    /// Техническая строка для журнала.
    Log(String),
    Module {
        id: &'static str,
        event: ModuleEvent,
    },
    /// Что на самом деле записано в системе после изменения.
    Autostart(Option<Autostart>),
    Login(kikita_login::Event),
    /// Рабочий поток упал.
    Crashed,
    /// Упал побочный поток (поиск, ожидание игры): установка идёт дальше.
    SideCrashed,
    Program(ProgramEvent),
    Removal {
        seq: u32,
        event: RemovalEvent,
    },
}

pub trait Environment {
    fn launch(&mut self) -> Launch;
    /// Не блокирует: ответ приходит событиями.
    fn send(&mut self, command: Command);
    /// Прошло `ms`; вернуть накопившиеся события.
    fn poll(&mut self, ms: u64) -> Vec<Event>;
    /// Через сколько мс снова вызвать `poll`; `None` — событий не ждать.
    fn next_due(&self) -> Option<u64>;
    /// Программа закрывается: загрузку приостановить, начатую замену довести.
    fn shutdown(&mut self) {}
    /// Папки для окна выбора: путь, ключ пояснения, годится ли. Пустой путь — «выбрать другую».
    fn folder_choices(&self) -> Vec<(String, &'static str, bool)>;

    /// Подсказка для нового профиля: папка аккаунта и адрес сервера из файлов игры.
    fn login_hints(&self, _at: &Installation) -> (String, String) {
        Default::default()
    }
    /// Язык речи, который просит игра (имитация).
    fn requested_speech(&self) -> Option<&'static str> {
        None
    }
    /// Язык системы — подсказка для первого языка речи (имитация; настоящий модуль знает сам).
    fn default_speech(&mut self, _system: &str) {}
    /// Для тестов: игра открылась или закрылась.
    #[cfg(test)]
    fn set_running(&mut self, _running: bool) {}
}
