//! Фоновые модули: запуск и остановка, язык речи, помехи. Окно не знает, какой это модуль:
//! всё приходит из описания аддона и событий окружения.

use std::collections::BTreeSet;

use super::super::autostart::Autostart;
use super::super::cases::Case;
use super::super::data::{Panel, msg};
use super::super::env::{Command, ModuleCommand, ModuleEvent, ModuleState, Problem};
use super::super::i18n::{Arg, Msg};
use super::super::speech::Speech;
use super::{Busy, Can, Level, Store};

pub struct Module {
    pub id: &'static str,
    /// Имя для игрока.
    pub name: &'static str,
    pub state: ModuleState,
    /// Включать вместе с программой.
    pub with_app: bool,
    pub problems: BTreeSet<Problem>,
    pub speech: Speech,
    /// Ждём, пока станет известно, что аддон установлен.
    pub(super) start_pending: bool,
}

/// Модуль занят игрой: крестик прячет окно, обновление его останавливает.
pub fn active(state: ModuleState) -> bool {
    matches!(
        state,
        ModuleState::Preparing | ModuleState::Starting | ModuleState::Running
    )
}

impl Module {
    pub fn active(&self) -> bool {
        active(self.state)
    }

    /// Занят переходом, прервать который нельзя.
    fn switching(&self) -> bool {
        matches!(self.state, ModuleState::Starting | ModuleState::Stopping)
    }
}

pub fn problem_key(problem: Problem) -> &'static str {
    match problem {
        Problem::OldProgram => "module.old-program",
        Problem::NoModel => "module.no-model",
        Problem::ModelBroken => "module.model-broken",
        Problem::Download => "module.download",
        Problem::Microphone => "module.microphone",
        Problem::Silent => "module.silent",
        Problem::Hotkeys => "module.hotkeys",
        Problem::Elevated => "module.elevated",
        Problem::NoAddon => "module.no-addon",
        Problem::Settings => "module.settings",
        Problem::StartFailed => "module.start-failed",
        Problem::Crashed => "module.crashed",
        Problem::Recognition => "module.recognition",
        Problem::Delivery => "module.delivery",
        Problem::Unsupported => "module.unsupported",
    }
}

impl Store {
    pub fn module(&self, id: &str) -> Option<&Module> {
        self.modules.iter().find(|m| m.id == id)
    }

    pub(super) fn module_mut(&mut self, id: &str) -> Option<&mut Module> {
        self.modules.iter_mut().find(|m| m.id == id)
    }

    /// Есть ли модуль, ради которого программа должна жить без окна.
    pub fn background_active(&self) -> bool {
        self.modules.iter().any(Module::active)
    }

    pub(super) fn switching(&self) -> bool {
        self.modules.iter().any(Module::switching)
    }

    /// Программе есть ради чего жить без окна: модуль работает или скоро включится снова.
    pub fn keeps_alive(&self) -> bool {
        self.background_active() || !self.restart.is_empty()
    }

    /// Язык речи где-то скачивается.
    pub(super) fn speech_downloading(&self) -> bool {
        self.modules.iter().any(|m| m.speech.download.is_some())
    }

    fn send_module(&mut self, id: &'static str, command: ModuleCommand) {
        self.env.send(Command::Module { id, command });
        self.drain(0);
    }

    fn id_of(&self, id: &str) -> Option<&'static str> {
        self.module(id).map(|m| m.id)
    }

    /// Сообщение про модуль: `{0}` — клиент, `{1}` — имя модуля.
    pub fn module_msg(&self, key: &'static str, id: &str) -> Msg {
        let name = self.module(id).map_or("", |m| m.name);
        Msg::with(key, [Arg::from(self.game.client.short), Arg::from(name)])
    }

    pub(super) fn module_can(&self, what: Can) -> Result<(), &'static str> {
        match what {
            Can::StartModule(id) => {
                let m = self.module(id).ok_or("err.module-missing")?;
                if m.active() || m.state == ModuleState::Stopping {
                    Err("err.module-running")
                } else if m.state == ModuleState::Unsupported {
                    Err("module.unsupported")
                } else if self.busy == Some(Busy::Installing) {
                    Err(msg::BUSY)
                } else if self.installed(id).is_none() {
                    Err("err.module-missing")
                } else if m.speech.download.is_some() {
                    Err("speech.busy")
                } else {
                    Ok(())
                }
            }
            Can::StopModule(id) => {
                if self.module(id).is_some_and(Module::active) {
                    Ok(())
                } else {
                    Err("err.module-not-running")
                }
            }
            Can::Speech(id) => {
                let m = self.module(id).ok_or("err.module-missing")?;
                if self.installed(id).is_none() {
                    Err("err.module-missing")
                } else if self.busy == Some(Busy::Installing) || m.switching() {
                    Err(msg::BUSY)
                } else {
                    Ok(())
                }
            }
            _ => Ok(()),
        }
    }

    /// Версия установленного аддона модуля.
    pub(super) fn installed(&self, id: &str) -> Option<&str> {
        self.addons
            .iter()
            .find(|a| a.id == id)
            .and_then(|a| a.installed.as_deref())
    }

    pub fn start_module(&mut self, id: &str) -> Result<(), &'static str> {
        let id = self.id_of(id).ok_or("err.module-missing")?;
        self.check_can(Can::StartModule(id))?;
        /* игра просит язык, набора которого нет: сначала предложить скачать */
        if let Some(code) = self.env.requested_speech()
            && let Some(m) = self.module(id)
            && code != m.speech.active
            && let Some(l) = m.speech.find(code)
            && !l.installed
        {
            let args = vec![
                Arg::from(l.name.as_str()),
                Arg::Num((l.bytes / 1_000_000) as usize),
            ];
            self.report_with(Case::M7, args);
            return Err(Case::M7.key());
        }
        if let Some(m) = self.module_mut(id) {
            m.problems.clear();
        }
        let line = self.module_msg(msg::MODULE_STARTING, id);
        self.say(Level::Info, line);
        self.send_module(id, ModuleCommand::Start);
        Ok(())
    }

    pub fn stop_module(&mut self, id: &str) -> Result<(), &'static str> {
        let id = self.id_of(id).ok_or("err.module-missing")?;
        self.check_can(Can::StopModule(id))?;
        /* остановленное игроком не включается снова после обновления */
        self.restart.remove(id);
        self.halt(id);
        Ok(())
    }

    fn halt(&mut self, id: &'static str) {
        /* настоящий модуль ответит из своего потока, а обновление должно ждать уже сейчас */
        if let Some(m) = self.module_mut(id) {
            m.state = ModuleState::Stopping;
        }
        let line = self.module_msg(msg::MODULE_STOPPING, id);
        self.say(Level::Info, line);
        self.send_module(id, ModuleCommand::Stop);
    }

    /// Остановить ради обновления и потом включить снова.
    pub(super) fn stop_for_update(&mut self) {
        let active: Vec<_> = self
            .modules
            .iter()
            .filter(|m| m.active())
            .map(|m| m.id)
            .collect();
        for id in active {
            self.restart.insert(id);
            self.halt(id);
        }
    }

    /// Обновление кончилось, отменено или ждёт игру: вернуть остановленное.
    pub(super) fn restart_modules(&mut self) {
        for id in std::mem::take(&mut self.restart) {
            /* ещё останавливается: включится, когда остановка закончится */
            if self
                .module(id)
                .is_some_and(|m| m.state == ModuleState::Stopping)
            {
                self.restart.insert(id);
            } else {
                let _ = self.start_module(id);
            }
        }
    }

    /// То же, если обновление остановки уже не требует.
    pub(super) fn return_modules(&mut self) {
        let updating =
            self.busy == Some(Busy::Installing) || (self.pending.is_some() && !self.game.running);
        if !updating {
            self.restart_modules();
        }
    }

    pub fn set_with_app(&mut self, id: &str, on: bool) {
        let Some(id) = self.id_of(id) else { return };
        if let Some(m) = self.module_mut(id) {
            m.with_app = on;
            /* передумал до того, как аддон нашёлся */
            m.start_pending &= on;
        }
        self.send_module(id, ModuleCommand::WithApp(on));
    }

    /// «Включать вместе с программой»: один раз, когда известно, что аддон стоит.
    pub(super) fn start_with_app(&mut self, checked: bool) {
        let pending: Vec<_> = self
            .modules
            .iter()
            .filter(|m| m.start_pending)
            .map(|m| m.id)
            .collect();
        for id in pending {
            let installed = self.installed(id).is_some();
            if !installed && !checked {
                continue;
            }
            if let Some(m) = self.module_mut(id) {
                m.start_pending = false;
            }
            if installed {
                self.restart.insert(id);
            }
        }
        self.return_modules();
    }

    /// Выбор языка: скачанный включается сразу, остальной сначала скачивается без вопросов.
    pub fn choose_speech(&mut self, id: &str, code: &str) -> Result<(), &'static str> {
        let id = self.id_of(id).ok_or("err.module-missing")?;
        let Some(m) = self.module(id) else {
            return Ok(());
        };
        let Some(language) = m.speech.find(code) else {
            return Ok(());
        };
        let (code, installed, name) = (
            language.code.clone(),
            language.installed,
            language.name.clone(),
        );
        if code == m.speech.active && m.speech.download.is_none() && installed {
            return Ok(());
        }
        self.check_can(Can::Speech(id))?;
        if !installed && self.offline() {
            return self.deny("speech.offline");
        }
        if let Some(m) = self.module_mut(id) {
            m.speech.failed = None;
        }
        self.incident = None;
        let key = if installed {
            "speech.selected"
        } else {
            "speech.downloading"
        };
        let level = if installed { Level::Ok } else { Level::Info };
        self.say(level, Msg::with(key, [Arg::Text(name)]));
        self.send_module(id, ModuleCommand::SetLanguage(code));
        Ok(())
    }

    pub fn cancel_speech(&mut self, id: &str) {
        let Some(id) = self.id_of(id) else { return };
        if self.module(id).is_some_and(|m| m.speech.download.is_some()) {
            if let Some(m) = self.module_mut(id) {
                m.speech.download = None;
            }
            self.say(Level::Info, "speech.cancelled");
            self.send_module(id, ModuleCommand::Cancel);
        }
    }

    /// Можно ли удалить набор: действующий нельзя.
    pub fn can_remove_pack(&self, id: &str, pack: &str) -> Result<(), &'static str> {
        self.can(Can::Speech(self.id_of(id).ok_or("err.module-missing")?))?;
        let Some(m) = self.module(id) else {
            return Ok(());
        };
        if m.speech.download.is_some() {
            return Err("speech.busy");
        }
        if m.speech.current().is_some_and(|l| l.pack == pack) {
            return Err("speech.active");
        }
        Ok(())
    }

    pub fn remove_pack(&mut self, id: &str, pack: &str) -> Result<(), &'static str> {
        if let Err(reason) = self.can_remove_pack(id, pack) {
            return self.deny(reason);
        }
        let Some(id) = self.id_of(id) else {
            return Ok(());
        };
        let names = self.module(id).and_then(|m| {
            m.speech
                .packs()
                .into_iter()
                .find(|p| p.key == pack)
                .map(|p| p.names)
        });
        if let Some(names) = names {
            self.say(Level::Ok, Msg::with("speech.removed", [Arg::Text(names)]));
            self.send_module(id, ModuleCommand::RemovePack(pack.into()));
        }
        Ok(())
    }

    /// Сообщить о помехе: в карточке, журнале и, если окна не видно, у часов.
    fn problem(&mut self, id: &'static str, problem: Problem) {
        let new = self
            .module_mut(id)
            .is_some_and(|m| m.problems.insert(problem));
        if new {
            let line = self.module_msg(problem_key(problem), id);
            self.log(Level::Warn, line.clone());
            self.alert = Some(line);
        }
    }

    pub(super) fn module_event(&mut self, id: &'static str, event: ModuleEvent) {
        match event {
            ModuleEvent::State(state) => {
                let Some(m) = self.module_mut(id) else { return };
                let was = std::mem::replace(&mut m.state, state);
                if matches!(state, ModuleState::Stopped | ModuleState::Starting) {
                    m.problems.remove(&Problem::Elevated);
                    m.problems.remove(&Problem::NoAddon);
                }
                if state != ModuleState::OldProgram {
                    m.problems.remove(&Problem::OldProgram);
                }
                if state == ModuleState::OldProgram {
                    self.problem(id, Problem::OldProgram);
                }
                if was != state {
                    let said = match state {
                        ModuleState::Running => Some((Level::Ok, msg::MODULE_STARTED)),
                        ModuleState::Stopped if was != ModuleState::Unsupported => {
                            Some((Level::Info, msg::MODULE_STOPPED))
                        }
                        _ => None,
                    };
                    if let Some((level, key)) = said {
                        let line = self.module_msg(key, id);
                        self.say(level, line);
                    }
                }
                self.resume();
                self.return_modules();
            }
            ModuleEvent::Speech { active, languages } => {
                if let Some(m) = self.module_mut(id) {
                    m.speech.active = active;
                    m.speech.languages = languages;
                }
                self.refresh_rows();
            }
            ModuleEvent::Download(download) => {
                let done = download.is_none();
                if let Some(m) = self.module_mut(id) {
                    m.speech.download = download;
                    if done {
                        m.problems.remove(&Problem::NoModel);
                    }
                }
            }
            ModuleEvent::SpeechFailed { code, case } => {
                if let Some(m) = self.module_mut(id) {
                    m.speech.download = None;
                    m.speech.failed = Some(code);
                }
                self.report(case);
            }
            ModuleEvent::Problem(problem) => self.problem(id, problem),
            ModuleEvent::Solved(problem) => {
                if let Some(m) = self.module_mut(id) {
                    m.problems.remove(&problem);
                }
            }
        }
    }

    /* ---------- Запуск вместе с системой ---------- */
    pub fn set_autostart(&mut self, on: bool) {
        self.write_autostart(Autostart::turned(on));
    }

    pub fn set_minimized(&mut self, minimized: bool) {
        if self.autostart.is_some_and(|a| a.on) {
            self.write_autostart(Autostart {
                on: true,
                minimized,
            });
        }
    }

    fn write_autostart(&mut self, value: Autostart) {
        if self.autostart.is_some() {
            self.env.send(Command::SetAutostart(value));
            self.drain(0);
        }
    }

    /// Аддоны с фоновым модулем из каталога.
    pub(super) fn modules_of(
        catalog: &'static super::Catalog,
        with_app: &BTreeSet<String>,
    ) -> Vec<Module> {
        catalog
            .addons
            .iter()
            .filter(|a| a.panel == Panel::Background)
            .filter_map(|a| {
                let with_app = with_app.contains(a.id);
                Some(Module {
                    id: a.id,
                    name: a.module.as_ref()?.name,
                    state: ModuleState::Stopped,
                    with_app,
                    problems: BTreeSet::new(),
                    speech: Speech::default(),
                    start_pending: with_app,
                })
            })
            .collect()
    }
}
