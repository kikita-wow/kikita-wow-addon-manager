//! Имитация ядра входа: те же команды и события. Пароль отбрасывается сразу.

use kikita_login::{
    Command as Ask, Done, ErrorCode, Event as Answer, LoginOutcome, Preferences, ProfileInfo,
    Stage as Step, Status,
};

use super::*;

pub(super) use kikita_login::Event as Reply;

const STEP_MS: u64 = 1200;

#[derive(Default)]
pub(super) struct State {
    number: u32,
}

impl Sim {
    fn folder_mut(&mut self, dir: &std::path::Path) -> Option<&mut super::State> {
        self.folders
            .iter_mut()
            .find(|f| std::path::Path::new(f.path) == dir)
    }

    fn answer(&mut self, ms: u64, answer: Answer) {
        let task = Task::Login(self.login.number, Box::new(answer));
        self.after(ms, task);
    }

    fn done(&mut self, ms: u64, done: Done) {
        self.answer(ms, Answer::Done(done));
    }

    pub(super) fn login_reply(&mut self, number: u32, reply: Answer) {
        if number == self.login.number {
            self.out.push(Event::Login(reply));
        }
    }

    pub(super) fn login_command(&mut self, command: Ask) {
        match command {
            Ask::Refresh { game } => {
                let folder = self.folder_mut(&game.dir);
                let profile = folder.as_ref().and_then(|f| f.profile.clone());
                let consent = folder.filter(|f| f.profile.is_some()).map(|f| Preferences {
                    remember: f.consent,
                    automatic: true,
                    revision: 1,
                    forget_revision: 0,
                });
                self.done(
                    0,
                    Done::Status(Status {
                        profile,
                        error: None,
                        consent,
                        profiles: Vec::new(),
                    }),
                );
            }
            Ask::SaveProfile {
                game,
                wtf_account,
                server,
                account,
                password,
            } => {
                let broken = password.is_some() && self.script.password_store_broken;
                let has_password = password.is_some();
                drop(password);
                let error = match self.folder_mut(&game.dir) {
                    None => Some(ErrorCode::GameNotFound),
                    Some(_) if broken => Some(ErrorCode::VaultSave),
                    Some(f) => {
                        let old = f.profile.as_ref();
                        if old.is_some_and(|o| o.server != server || o.account != account) {
                            Some(ErrorCode::ProfileMismatch)
                        } else if !has_password && old.is_none() {
                            Some(ErrorCode::PasswordRequired)
                        } else {
                            f.profile = Some(ProfileInfo {
                                wtf_account,
                                server,
                                account,
                                password_saved: true,
                            });
                            f.consent = true;
                            None
                        }
                    }
                };
                match error {
                    Some(code) => self.answer(200, Answer::Error(code)),
                    None => self.done(200, Done::ProfileSaved),
                }
            }
            Ask::DeleteProfile { game } => {
                if let Some(f) = self.folder_mut(&game.dir) {
                    f.profile = None;
                }
                self.done(0, Done::ProfileDeleted);
            }
            Ask::LaunchAndLogin { game } => {
                let ready = self
                    .folder_mut(&game.dir)
                    .is_some_and(|f| f.installed.iter().any(|a| a.0 == "login"));
                self.running = true;
                self.playing = Some(game.dir.to_string_lossy().into_owned());
                self.answer(0, Answer::Stage(Step::Launching));
                self.answer(STEP_MS / 3, Answer::Stage(Step::WaitingLoginScreen));
                if ready {
                    self.answer(STEP_MS * 2 / 3, Answer::Stage(Step::Entering));
                }
                let done = if ready {
                    Done::Login(LoginOutcome::Accepted)
                } else {
                    Done::LaunchedWithoutLogin(ErrorCode::AddonMissing)
                };
                self.done(STEP_MS, done);
                self.after(8000, Task::PlayedClosed);
            }
            Ask::Migrate { .. } => self.done(0, Done::Migrated(0)),
            Ask::Cancel => {
                /* ответы идущей команды больше не придут, вместо них — отмена */
                self.login.number += 1;
                self.done(0, Done::Cancelled);
            }
        }
    }
}
