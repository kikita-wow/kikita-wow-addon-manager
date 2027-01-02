//! Имитация фонового модуля: запуск, остановка и загрузка набора речи с теми же
//! событиями, что и у настоящего. Наборы и размеры выдуманы здесь.

use super::*;
use crate::model::env::{
    Language, ModuleCommand, ModuleEvent, ModuleState, Problem, SpeechDownload,
};

/// `(ключ набора, МБ, языки первой очереди)`.
type Pack = (&'static str, u32, &'static [(&'static str, &'static str)]);

const PACKS: [Pack; 12] = [
    (
        "en-ru-uk",
        33,
        &[("en", "English"), ("ru", "Русский"), ("uk", "Українська")],
    ),
    (
        "es-it-pt",
        32,
        &[("es", "Español"), ("it", "Italiano"), ("pt", "Português")],
    ),
    ("fr-de", 32, &[("fr", "Français"), ("de", "Deutsch")]),
    (
        "pl-cs-sk",
        32,
        &[("pl", "Polski"), ("cs", "Čeština"), ("sk", "Slovenčina")],
    ),
    (
        "nl-sv-no-da-is",
        38,
        &[
            ("nl", "Nederlands"),
            ("sv", "Svenska"),
            ("no", "Norsk"),
            ("da", "Dansk"),
            ("is", "Íslenska"),
        ],
    ),
    (
        "hu-fi-et",
        38,
        &[("hu", "Magyar"), ("fi", "Suomi"), ("et", "Eesti")],
    ),
    ("el", 36, &[("el", "Ελληνικά")]),
    (
        "bg-sr-hr",
        37,
        &[
            ("bg", "Български"),
            ("sr", "Српски"),
            ("hr", "Hrvatski"),
            ("bs", "Bosanski"),
            ("sl", "Slovenščina"),
            ("mk", "Македонски"),
        ],
    ),
    ("be", 37, &[("be", "Беларуская")]),
    ("lt-lv", 37, &[("lt", "Lietuvių"), ("lv", "Latviešu")]),
    ("tr", 31, &[("tr", "Türkçe")]),
    ("ro", 37, &[("ro", "Română")]),
];

pub(super) struct Module {
    pub id: &'static str,
    pub state: ModuleState,
    installed: [bool; PACKS.len()],
    active: &'static str,
    download: Option<(usize, &'static str, Transfer, bool)>,
    /// Растёт при отмене: старые шаги игнорируются.
    run: u32,
    load: u32,
}

pub(super) enum Step {
    Running(u32),
    Stopped(u32),
    Load(u32),
}

fn find(code: &str) -> Option<(usize, &'static str)> {
    PACKS
        .iter()
        .enumerate()
        .find_map(|(i, p)| p.2.iter().find(|l| l.0 == code).map(|l| (i, l.0)))
}

impl Module {
    pub fn new(id: &'static str, model: bool) -> Module {
        let mut installed = [false; PACKS.len()];
        installed[0] = model;
        Module {
            id,
            state: ModuleState::Stopped,
            installed,
            active: "ru",
            download: None,
            run: 0,
            load: 0,
        }
    }

    pub fn has_model(&self) -> bool {
        self.installed.contains(&true)
    }

    fn catalog(&self) -> ModuleEvent {
        let languages = PACKS
            .iter()
            .enumerate()
            .flat_map(|(i, (key, mb, langs))| {
                let installed = self.installed[i];
                langs.iter().map(move |(code, name)| Language {
                    code: (*code).into(),
                    name: (*name).into(),
                    pack: (*key).into(),
                    bytes: u64::from(*mb) * 1_000_000,
                    installed,
                })
            })
            .collect();
        ModuleEvent::Speech {
            active: self.active.into(),
            languages,
        }
    }

    /// Набор действующего языка скачан установкой.
    pub fn model_installed(&mut self) -> ModuleEvent {
        let pack = find(self.active).map_or(0, |f| f.0);
        self.installed[pack] = true;
        self.catalog()
    }
}

impl Sim {
    fn module_emit(&mut self, event: ModuleEvent) {
        let id = self.module.id;
        self.emit(Event::Module { id, event });
    }

    pub(super) fn publish_speech(&mut self) {
        let event = self.module.catalog();
        self.module_emit(event);
    }

    pub(super) fn set_state(&mut self, state: ModuleState) {
        self.module.state = state;
        self.module_emit(ModuleEvent::State(state));
    }

    pub(super) fn system_speech(&mut self, system: &str) {
        self.module.active = match find(system) {
            Some((pack, code)) if self.module.installed[pack] => code,
            _ => "en",
        };
        self.publish_speech();
    }

    pub(super) fn module_command(&mut self, command: ModuleCommand) {
        match command {
            ModuleCommand::Start => {
                self.module.run += 1;
                self.set_state(ModuleState::Starting);
                self.after(1000, Task::Module(Step::Running(self.module.run)));
            }
            ModuleCommand::Stop => {
                self.module.run += 1;
                self.set_state(ModuleState::Stopping);
                self.after(600, Task::Module(Step::Stopped(self.module.run)));
            }
            ModuleCommand::SetLanguage(code) => self.set_language(&code),
            ModuleCommand::Cancel => {
                self.module.load += 1;
                self.module.download = None;
                self.module_emit(ModuleEvent::Download(None));
            }
            ModuleCommand::RemovePack(key) => {
                if let Some(i) = PACKS.iter().position(|p| p.0 == key) {
                    self.module.installed[i] = false;
                    self.publish_speech();
                }
            }
            ModuleCommand::WithApp(_) => {}
        }
    }

    fn set_language(&mut self, code: &str) {
        let Some((pack, code)) = find(code) else {
            return;
        };
        /* выбор другого языка отменяет прежнюю загрузку */
        self.module.load += 1;
        if self.module.download.take().is_some() {
            self.module_emit(ModuleEvent::Download(None));
        }
        if self.module.installed[pack] {
            self.module.active = code;
            self.publish_speech();
            return;
        }
        let bytes = u64::from(PACKS[pack].1) * 1_000_000;
        let transfer = Transfer::new(bytes, self.size_known());
        self.module.download = Some((pack, code, transfer, false));
        self.publish_download();
        self.after(500, Task::Module(Step::Load(self.module.load)));
    }

    fn publish_download(&mut self) {
        let download = self
            .module
            .download
            .as_ref()
            .map(|(_, code, transfer, checking)| SpeechDownload {
                code: (*code).into(),
                view: transfer.view(),
                checking: *checking,
            });
        self.module_emit(ModuleEvent::Download(download));
    }

    fn speech_failed(&mut self, code: &str, case: Case) {
        self.module.download = None;
        self.module_emit(ModuleEvent::SpeechFailed {
            code: code.into(),
            case,
        });
    }

    fn load_step(&mut self) {
        let Some((pack, code, transfer, checking)) = &self.module.download else {
            return;
        };
        let (pack, code, checking, left) = (*pack, *code, *checking, transfer.left());
        if checking {
            if self.model_check_fails() {
                self.speech_failed(code, Case::M3);
                return;
            }
            self.module.download = None;
            self.module.installed[pack] = true;
            self.module.active = code;
            self.publish_speech();
            self.module_emit(ModuleEvent::Download(None));
            return;
        }
        let chunk = self.receive(code, left);
        let Some((_, _, transfer, checking)) = &mut self.module.download else {
            return;
        };
        match transfer.tick(500, chunk) {
            Tick::Done => {
                *checking = true;
                self.publish_download();
                self.after(600, Task::Module(Step::Load(self.module.load)));
            }
            Tick::More | Tick::Retry => {
                self.publish_download();
                self.after(500, Task::Module(Step::Load(self.module.load)));
            }
            Tick::Failed { .. } | Tick::DiskFull => self.speech_failed(code, Case::M2),
        }
    }

    pub(super) fn module_step(&mut self, step: Step) {
        match step {
            Step::Running(run) if run == self.module.run => self.set_state(ModuleState::Running),
            Step::Stopped(run) if run == self.module.run => self.set_state(ModuleState::Stopped),
            Step::Load(load) if load == self.module.load => self.load_step(),
            _ => {}
        }
    }

    /// Помеха в сценарии: показать, как выглядит карточка.
    pub(super) fn module_trouble(&mut self, problem: Problem) {
        self.module_emit(ModuleEvent::Problem(problem));
    }
}
