//! Обновление самой программы и отозванные версии. Замену делает окружение.

use super::*;
use crate::model::env::{Offer, ProgramEvent};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProgramPhase {
    Available,
    Downloading,
    /// Замена начата: окно сейчас закроется.
    Restarting,
    Failed,
}

#[derive(Debug)]
pub struct Program {
    pub offer: Offer,
    pub phase: ProgramPhase,
    pub view: View,
    /// Что пошло не так (ключ текста).
    pub error: &'static str,
    /// Почему отозвана нынешняя версия.
    pub revoked: Option<Reasons>,
}

impl Program {
    pub fn busy(&self) -> bool {
        matches!(
            self.phase,
            ProgramPhase::Downloading | ProgramPhase::Restarting
        )
    }
}

impl Store {
    pub fn program_busy(&self) -> bool {
        self.program.as_ref().is_some_and(Program::busy)
    }

    /// Входит ли программа в «Обновить всё»: не вставшую версию само не повторяет.
    pub fn program_in_all(&self) -> bool {
        self.program
            .as_ref()
            .is_some_and(|p| !p.offer.failed && !p.offer.too_old && !p.busy())
    }

    /// Очередь после обновления программы: и то, что станет доступно только с ней.
    fn program_queue(&self) -> Vec<&'static str> {
        let mut ids = self.bulk_ids();
        for a in &self.addons {
            if a.blocked == Some(Case::O13.key()) && a.installed.is_some() && !ids.contains(&a.id) {
                ids.push(a.id);
            }
        }
        ids
    }

    /// «Обновить всё»: сначала программа, остальное — после перезапуска.
    pub fn update_all(&mut self) -> Result<(), &'static str> {
        if self.program_in_all() {
            let ids = if self.game.valid {
                self.program_queue()
            } else {
                Vec::new()
            };
            return self.update_program(ids);
        }
        let ids = self.bulk_ids();
        self.install(&ids)
    }

    pub fn can_update_program(&self) -> Result<(), &'static str> {
        if self.busy.is_some() || self.program_busy() || self.removal.is_some() {
            return Err(msg::BUSY);
        }
        if self.login.busy() || self.login.launching() {
            return Err("err.login-running");
        }
        if self.speech_downloading() {
            return Err("speech.busy");
        }
        match &self.program {
            Some(p) if !p.offer.too_old => Ok(()),
            Some(_) => Err("program.err.too-old"),
            None => Err("err.nothing"),
        }
    }

    /// `ids` — что поставить следом; при неудаче ставится сразу.
    pub fn update_program(&mut self, ids: Vec<&'static str>) -> Result<(), &'static str> {
        if let Err(e) = self.can_update_program() {
            return self.deny(e);
        }
        /* отложенное переезжает в общую очередь */
        let mut ids = ids;
        for id in self.pending.clone().unwrap_or_default() {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        self.cancel_wait();
        let modules: Vec<&'static str> = self
            .modules
            .iter()
            .filter(|m| m.active() || self.restart.contains(m.id))
            .map(|m| m.id)
            .collect();
        let Some(p) = &mut self.program else {
            return Ok(());
        };
        p.phase = ProgramPhase::Downloading;
        p.view = View::default();
        p.error = "";
        let line = Msg::with("program.log.start", [Arg::from(p.offer.to.as_str())]);
        self.after_program.clone_from(&ids);
        self.say(Level::Info, line);
        let game = self.game.valid.then(|| self.game.path.clone());
        self.env.send(Command::UpdateProgram { game, ids, modules });
        self.drain(0);
        Ok(())
    }

    pub fn cancel_program(&mut self) {
        if self
            .program
            .as_ref()
            .is_some_and(|p| p.phase == ProgramPhase::Downloading)
        {
            self.env.send(Command::CancelProgram);
            self.drain(0);
        }
    }

    /// После показа окна: доделать начатое до перезапуска.
    pub fn resume_update(&mut self) {
        self.env.send(Command::TakeQueue);
        self.drain(0);
    }

    pub(crate) fn program_event(&mut self, event: ProgramEvent) {
        match event {
            ProgramEvent::Offer { offer, revoked } => self.program_offer(offer, revoked),
            ProgramEvent::Progress(view) => {
                if let Some(p) = &mut self.program
                    && p.phase == ProgramPhase::Downloading
                {
                    p.view = view;
                }
            }
            ProgramEvent::Failed { key, detail } => {
                if let Some(p) = &mut self.program {
                    p.phase = ProgramPhase::Failed;
                    p.error = key;
                }
                if !detail.is_empty() {
                    self.log(Level::Warn, Msg::with("raw", [Arg::Text(detail)]));
                }
                self.say(Level::Error, key);
                /* аддоны, которым новая программа не нужна, ставятся всё равно */
                let ids = std::mem::take(&mut self.after_program);
                if self.game.valid && !ids.is_empty() && self.install(&ids).is_ok() {
                    self.notice = Some(("program.failed-continue".into(), Level::Warn));
                } else {
                    self.notice = Some((key.into(), Level::Error));
                }
            }
            ProgramEvent::Cancelled => {
                if let Some(p) = &mut self.program {
                    p.phase = ProgramPhase::Available;
                }
                self.after_program.clear();
                self.say(Level::Info, "program.cancelled");
            }
            ProgramEvent::Restarting => {
                if let Some(p) = &mut self.program {
                    p.phase = ProgramPhase::Restarting;
                }
                self.say(Level::Info, "program.restarting");
            }
            ProgramEvent::Updated(version) => {
                let line = Msg::with("program.updated", [Arg::Text(version)]);
                self.notice = Some((line.clone(), Level::Ok));
                self.log(Level::Ok, line);
            }
            ProgramEvent::RolledBack => self.report(Case::P2),
            ProgramEvent::Resume { game, ids, modules } => {
                self.restart.extend(modules);
                let here = game.is_some_and(|g| g == self.game.path) && self.game.valid;
                let ids = if here { ids } else { Vec::new() };
                /* записанное для прежней игры в нынешнюю не переходит */
                if self.resume_at != self.game.path {
                    self.resume_ids.clear();
                }
                if self.busy == Some(Busy::Checking) {
                    /* до конца проверки неизвестно, что ставить */
                    for id in ids {
                        if !self.resume_ids.contains(&id) {
                            self.resume_ids.push(id);
                        }
                    }
                    self.resume_at.clone_from(&self.game.path);
                } else {
                    if !ids.is_empty() {
                        let _ = self.install(&ids);
                    }
                    /* ставить оказалось нечего: модуль всё равно вернуть */
                    if self.busy.is_none() && self.pending.is_none() && self.checked {
                        self.restart_modules();
                    }
                }
            }
        }
    }

    fn program_offer(&mut self, offer: Option<Offer>, revoked: Option<Reasons>) {
        /* повторная проверка не сбивает идущее обновление */
        if self.program_busy() {
            return;
        }
        if revoked.is_some() && offer.is_none() {
            self.notice = Some(("program.revoked-no-fix".into(), Level::Warn));
            self.log(Level::Warn, "program.revoked-no-fix");
        }
        let old = self.program.take();
        self.program = offer.map(|offer| {
            let failed = old
                .as_ref()
                .filter(|p| p.phase == ProgramPhase::Failed && p.offer.to == offer.to);
            if revoked.is_some() && old.is_none() {
                self.notice = Some(("program.revoked".into(), Level::Warn));
            }
            let (phase, error) = match failed {
                Some(p) => (ProgramPhase::Failed, p.error),
                None if offer.too_old => (ProgramPhase::Failed, "program.err.too-old"),
                None if offer.failed => (ProgramPhase::Failed, "program.err.generic"),
                None => (ProgramPhase::Available, ""),
            };
            Program {
                phase,
                error,
                view: View::default(),
                offer,
                revoked,
            }
        });
    }

    /// Установленную версию отозвали: сказать и предложить обновление.
    pub(super) fn warn_revoked(&mut self) {
        let Some(a) = self.addons.iter().find(|a| a.revoked.is_some()) else {
            return;
        };
        let key = if a.action.actionable() {
            "revoked.toast"
        } else {
            "revoked.toast-no-fix"
        };
        let line = Msg::with(key, [Arg::from(a.info.short)]);
        self.log(Level::Warn, line.clone());
        self.notice = Some((line, Level::Warn));
    }
}
