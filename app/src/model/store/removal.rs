//! Удаление: всего или одного аддона. Сами файлы удаляет окружение.

use kikita_game::uninstall::{self, Reason, Step};

use super::*;
use crate::model::data;
use crate::model::env::{RemovalEvent, RemovalPlan, RemovalRow, Scope};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    /// Составляется список.
    Planning,
    Confirm,
    /// Открыта игра.
    Waiting,
    Running,
    /// Удалено всё, что было в списке.
    Done,
    /// Что-то осталось.
    Partial,
}

#[derive(Debug)]
pub struct Removal {
    pub scope: Scope,
    /// Удалить и настройки (для одного аддона).
    pub settings: bool,
    pub phase: Phase,
    pub plan: RemovalPlan,
    pub current: Option<Step>,
    pub left: Vec<(Step, String, Reason)>,
    /// Всё удалено: программе остаётся закрыться.
    pub wiped: bool,
    /// Список пересчитывается из-за флажка: окно показывает прежний, удалять ещё нельзя.
    pub refreshing: bool,
    /// Удаление уже шло: список аддонов пора перечитать.
    executed: bool,
}

impl Store {
    /// Кому ещё нужен этот аддон (названия).
    pub fn removal_blockers(&self, id: &str) -> Vec<&'static str> {
        let products = data::products();
        let installed: Vec<&str> = self
            .addons
            .iter()
            .filter(|a| a.installed.is_some())
            .map(|a| a.id)
            .collect();
        uninstall::removal_set(&products, &installed, id)
            .err()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|id| data::ADDONS.iter().find(|a| a.id == id))
            .map(|a| a.short)
            .collect()
    }

    /// Можно ли сейчас начинать удаление.
    pub fn can_remove(&self, scope: Scope) -> Result<(), &'static str> {
        if self.busy.is_some() || self.pending.is_some() || self.program_busy() {
            return Err(msg::BUSY);
        }
        if self.login.busy() {
            return Err(msg::BUSY);
        }
        if self.switching() {
            return Err(msg::STOP_VOICE);
        }
        match scope {
            /* полное удаление останавливает модуль само, один аддон — только остановленный */
            Scope::Addon(id) if self.module(id).is_some_and(|m| m.active()) => Err(msg::STOP_FIRST),
            Scope::All => Ok(()),
            Scope::Addon(_) if !self.game.valid => Err(msg::INVALID_GAME),
            Scope::Addon(id) if !self.removal_blockers(id).is_empty() => Err("err.needed"),
            Scope::Addon(_) => Ok(()),
        }
    }

    pub fn open_removal(&mut self, scope: Scope) -> Result<(), &'static str> {
        if self.removal.is_some() {
            return Ok(());
        }
        self.can_remove(scope)?;
        self.removal = Some(Removal {
            scope,
            settings: false,
            phase: Phase::Planning,
            plan: RemovalPlan::default(),
            current: None,
            left: Vec::new(),
            wiped: false,
            refreshing: false,
            executed: false,
        });
        self.plan_removal();
        Ok(())
    }

    fn plan_removal(&mut self) {
        let Some(removal) = &mut self.removal else {
            return;
        };
        removal.phase = Phase::Planning;
        let (scope, settings) = (removal.scope, removal.settings);
        let at = self.installation();
        self.removal_seq += 1;
        self.env.send(Command::PlanRemoval {
            seq: self.removal_seq,
            scope,
            at,
            settings,
        });
        self.drain(0);
    }

    /// Флажок «Удалить и настройки»: список меняется вместе с ним.
    pub fn toggle_removal_settings(&mut self) {
        if let Some(r) = &mut self.removal
            && r.phase == Phase::Confirm
        {
            r.settings ^= true;
            r.refreshing = true;
            self.plan_removal();
        }
    }

    /// «Удалить» и «Повторить». Повтор сначала показывает новый список.
    pub fn run_removal(&mut self) {
        let at = self.installation();
        let Some(r) = &mut self.removal else {
            return;
        };
        if r.wiped {
            return;
        }
        match r.phase {
            Phase::Confirm if !r.plan.rows.is_empty() => {}
            Phase::Confirm | Phase::Partial => return self.plan_removal(),
            _ => return,
        }
        r.phase = Phase::Running;
        r.current = None;
        r.left.clear();
        self.removal_seq += 1;
        let command = Command::Remove {
            seq: self.removal_seq,
            scope: r.scope,
            at,
            settings: r.settings,
        };
        self.env.send(command);
        self.drain(0);
    }

    /// «Отмена», «Закрыть», Escape. Во время самого удаления окно не закрывается.
    /// `true` — программа удалена и должна закрыться.
    pub fn close_removal(&mut self) -> bool {
        let Some(r) = &self.removal else {
            return false;
        };
        match r.phase {
            Phase::Running => return false,
            Phase::Waiting => {
                self.env.send(Command::CancelRemoval);
            }
            _ if r.wiped => return true,
            _ => {}
        }
        let reread = r.executed && self.game.valid;
        self.removal = None;
        if reread {
            self.run_check();
        }
        self.drain(0);
        false
    }

    /// Аддон входа удалён, а пароль нет: «Готово» было бы неправдой.
    pub(super) fn password_stays(&mut self, code: kikita_login::ErrorCode) {
        if let Some(r) = &mut self.removal
            && r.phase == Phase::Done
            && code != kikita_login::ErrorCode::ProfileMissing
        {
            r.phase = Phase::Partial;
            r.left.push((Step::Passwords, String::new(), Reason::Io));
        }
    }

    pub(super) fn removal_event(&mut self, event: RemovalEvent) {
        let password = self
            .login
            .profile
            .as_ref()
            .map_or_else(|| self.profile_left(), |p| p.password_saved);
        let Some(r) = &mut self.removal else {
            return;
        };
        match event {
            RemovalEvent::Planned(mut plan) => {
                /* список изменился до начала удаления: игрок подтверждает новый */
                if matches!(r.phase, Phase::Planning | Phase::Running) {
                    /* вместе с одним аддоном входа уходит пароль этой игры */
                    if r.scope == Scope::Addon("login") && password {
                        plan.rows.push(RemovalRow {
                            step: Step::Passwords,
                            paths: Vec::new(),
                            files: 1,
                            bytes: 0,
                        });
                        plan.rows.sort_by_key(|row| row.step);
                    }
                    r.plan = plan;
                    r.phase = Phase::Confirm;
                    r.refreshing = false;
                }
            }
            RemovalEvent::Waiting => r.phase = Phase::Waiting,
            RemovalEvent::Step(step) => {
                r.phase = Phase::Running;
                r.current = Some(step);
            }
            RemovalEvent::Done {
                left,
                untouched,
                wiped,
            } => {
                if untouched {
                    self.removal = None;
                    return;
                }
                r.executed = true;
                r.wiped = wiped;
                r.phase = if left.is_empty() {
                    Phase::Done
                } else {
                    Phase::Partial
                };
                r.left = left;
                let (clean, ids) = (r.left.is_empty(), r.plan.addons.clone());
                let scope = r.scope;
                /* при повторе самого аддона в списке уже нет, а пароль мог остаться */
                let gone = self.addons.iter().any(|a| {
                    a.info.panel == Panel::Login
                        && (ids.contains(&a.id) || scope == Scope::Addon(a.id))
                });
                if gone && clean {
                    match scope {
                        Scope::All => self.login_reset(),
                        Scope::Addon(_) => self.drop_profile(),
                    }
                }
                if clean {
                    self.say(Level::Ok, "log.removed");
                } else {
                    self.say(Level::Warn, "log.removed-partly");
                }
            }
        }
    }
}
