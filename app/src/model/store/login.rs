//! Вход по профилю. Команды идут в ядро по одной (`kikita_login` принимает одну
//! за раз), лишние ждут в очереди. Пароль здесь не хранится: он уходит в команду.

use std::collections::VecDeque;

use kikita_login::{
    Command as Ask, Done, ErrorCode, Event as Reply, Game, LoginOutcome, Preferences, ProfileInfo,
    Secret, Stage,
};

use super::super::data::{Installation, Panel, msg};
use super::super::env::Command;
use super::super::i18n::{Arg, Msg};
use super::super::login::error_key;
use super::{Can, FieldError, Level, Store};

#[derive(Clone, Debug, PartialEq)]
enum Flight {
    Migrate,
    Refresh(String),
    Save,
    Delete,
    Launch(Installation),
}

/// Что окну надо сделать с открытым диалогом.
#[derive(Debug)]
pub enum Note {
    Saved,
    SaveFailed(ErrorCode),
    /// Выбрана другая игра: открытый диалог входа относился к прежней.
    GameChanged,
}

#[derive(Default)]
pub struct Login {
    /// Профиль выбранной игры.
    pub profile: Option<ProfileInfo>,
    /// Почему он не читается.
    pub error: Option<ErrorCode>,
    /// Разрешения из игры; `None` — ещё не известны.
    pub consent: Option<Preferences>,
    pub stage: Option<Stage>,
    /// Ключ текста: почему последний вход не состоялся или прервался.
    pub problem: Option<&'static str>,
    flight: Option<Flight>,
    queue: VecDeque<(Flight, Ask)>,
    pub notes: Vec<Note>,
}

impl Login {
    /// Идёт вход: от нажатия до ответа ядра.
    pub fn launching(&self) -> bool {
        matches!(self.flight, Some(Flight::Launch(_)))
            || self.queue.iter().any(|q| matches!(q.0, Flight::Launch(_)))
    }

    /// Идёт действие, которое нельзя перебить.
    pub fn busy(&self) -> bool {
        self.launching() || matches!(self.flight, Some(Flight::Save | Flight::Delete))
    }

    pub fn saving(&self) -> bool {
        self.flight == Some(Flight::Save) || self.queue.iter().any(|q| q.0 == Flight::Save)
    }
}

impl Store {
    pub fn login_installed(&self) -> bool {
        self.addons
            .iter()
            .any(|a| a.info.panel == Panel::Login && a.installed.is_some())
    }

    /// Вход настроен: «Играть» запускает с ним.
    pub fn login_configured(&self) -> bool {
        self.login
            .profile
            .as_ref()
            .is_some_and(|p| p.password_saved)
    }

    fn login_game(&self, at: &Installation) -> Game {
        Game {
            dir: at.path.clone().into(),
            client: at.client.into(),
        }
    }

    /// Есть что удалять вместе с аддоном входа. Из повреждённого профиля ядро берёт
    /// только запись пароля.
    pub(super) fn profile_left(&self) -> bool {
        self.login.profile.is_some() || self.login.error == Some(ErrorCode::ProfileDamaged)
    }

    fn here(&self) -> Game {
        self.login_game(&self.installation())
    }

    /// Другая игра: прежнее состояние к ней не относится.
    pub(super) fn login_reset(&mut self) {
        self.login.profile = None;
        self.login.error = None;
        self.login.consent = None;
        self.login.problem = None;
    }

    pub(super) fn login_migrate(&mut self, program_dir: std::path::PathBuf) {
        self.login_ask(Flight::Migrate, Ask::Migrate { program_dir });
    }

    /// Перечитать профиль и разрешения: отзыв разрешения удаляет пароль.
    pub fn refresh_login(&mut self) {
        if !self.game.valid || self.removal.is_some() {
            return;
        }
        let game = self.here();
        self.login
            .queue
            .retain(|q| !matches!(q.0, Flight::Refresh(_)));
        let flight = Flight::Refresh(self.game.path.clone());
        self.login_ask(flight, Ask::Refresh { game });
    }

    fn login_ask(&mut self, flight: Flight, command: Ask) {
        self.login.queue.push_back((flight, command));
        self.login_pump();
    }

    fn login_pump(&mut self) {
        if self.login.flight.is_some() {
            return;
        }
        if let Some((flight, command)) = self.login.queue.pop_front() {
            self.login.flight = Some(flight);
            self.env.send(Command::Login(command));
            self.drain(0);
        }
    }

    pub(super) fn login_reply(&mut self, reply: Reply) {
        let result = match reply {
            Reply::Stage(stage) => {
                self.login.stage = Some(stage);
                return;
            }
            Reply::Done(done) => Ok(done),
            Reply::Error(code) => Err(code),
        };
        let Some(flight) = self.login.flight.take() else {
            return;
        };
        self.login.stage = None;
        if let Err(code) = result {
            /* только коды: ни имён, ни паролей */
            self.log(
                Level::Warn,
                Msg::with("raw", [Arg::Text(format!("login: {code}"))]),
            );
        }
        match flight {
            Flight::Migrate => {}
            Flight::Refresh(path) => {
                if path == self.game.path {
                    self.refreshed(result);
                }
            }
            Flight::Save => match result {
                Ok(_) => {
                    self.login.problem = None;
                    self.say(Level::Ok, msg::PROFILE_SAVED);
                    self.login.notes.push(Note::Saved);
                    self.refresh_login();
                }
                Err(code) => {
                    self.login.notes.push(Note::SaveFailed(code));
                    self.refresh_login();
                }
            },
            Flight::Delete => {
                match result {
                    Ok(_) => {
                        self.login.profile = None;
                        self.login.problem = None;
                        self.say(Level::Ok, msg::FORGOTTEN);
                        self.notice = Some((self.msg(msg::FORGOTTEN), Level::Ok));
                    }
                    Err(code) => {
                        self.login.problem = Some(error_key(code));
                        self.notice = Some((Msg::from(error_key(code)), Level::Warn));
                        self.password_stays(code);
                    }
                }
                self.refresh_login();
            }
            Flight::Launch(at) => self.launched(at, result),
        }
        self.login_pump();
    }

    fn refreshed(&mut self, result: Result<Done, ErrorCode>) {
        match result {
            Ok(Done::Status(status)) => {
                self.login.profile = status.profile;
                self.login.error = status.error;
                self.login.consent = status.consent;
            }
            Ok(_) => {}
            /* где входа нет, сообщать не о чем */
            Err(ErrorCode::Unavailable | ErrorCode::Busy) => {}
            Err(code) => self.login.error = Some(code),
        }
    }

    /// Проверка полей до ядра; пароль сразу уходит в команду и здесь не остаётся.
    pub fn save_profile(
        &mut self,
        folder: &str,
        server: &str,
        account: &str,
        password: Option<Secret>,
    ) -> Result<(), FieldError> {
        if let Err(text) = self.check_can(Can::SaveProfile) {
            return Err(FieldError { field: "", text });
        }
        let (folder, server, account) = (folder.trim(), server.trim(), account.trim());
        let saved = self
            .login
            .profile
            .as_ref()
            .is_some_and(|p| p.password_saved);
        let error = if folder.is_empty()
            || folder.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        {
            Some(("folder", msg::NEED_FOLDER_NAME))
        } else if server.is_empty() {
            Some(("server", msg::NEED_SERVER))
        } else if account.is_empty() {
            Some(("account", msg::NEED_ACCOUNT))
        } else if password.is_none() && !saved && self.login.error.is_none() {
            Some(("password", msg::NEED_PASSWORD))
        } else {
            None
        };
        if let Some((field, text)) = error {
            self.say(Level::Warn, text);
            return Err(FieldError { field, text });
        }
        let game = self.here();
        self.login_ask(
            Flight::Save,
            Ask::SaveProfile {
                game,
                wtf_account: folder.into(),
                server: server.into(),
                account: account.into(),
                password,
            },
        );
        Ok(())
    }

    pub fn delete_profile(&mut self) -> Result<(), &'static str> {
        self.check_can(Can::DeleteProfile)?;
        let game = self.here();
        self.login_ask(Flight::Delete, Ask::DeleteProfile { game });
        Ok(())
    }

    /// Профиль удалённого аддона входа: без разрешения пароль не нужен.
    pub(super) fn drop_profile(&mut self) {
        if self.profile_left() {
            let game = self.here();
            self.login_ask(Flight::Delete, Ask::DeleteProfile { game });
        }
    }

    /// «Играть» при настроенном входе.
    pub(super) fn launch_login(&mut self, at: Installation) {
        self.login.problem = None;
        self.game.running = true;
        self.say(Level::Info, msg::LAUNCHING);
        let game = self.login_game(&at);
        self.login_ask(Flight::Launch(at), Ask::LaunchAndLogin { game });
    }

    pub fn launch_with_login(&mut self) -> Result<(), &'static str> {
        self.check_can(Can::LaunchGame)?;
        let at = self.installation();
        self.launch_login(at);
        Ok(())
    }

    /// Запуск по ярлыку: `None` — ещё не готово, `Some(false)` — не запускать. Открытую
    /// игру не ждём: после её закрытия она открылась бы снова сама.
    pub fn launch_by_link(&self) -> Option<bool> {
        if self.game.running {
            return Some(false);
        }
        self.can(Can::LaunchGame).is_ok().then_some(true)
    }

    pub fn cancel_login(&mut self) {
        /* вход ещё в очереди: `Cancel` остановил бы чужую команду */
        let queued = self
            .login
            .queue
            .iter()
            .position(|q| matches!(q.0, Flight::Launch(_)));
        if let Some((Flight::Launch(at), _)) = queued.and_then(|i| self.login.queue.remove(i)) {
            self.launched(at, Ok(Done::Cancelled));
            return;
        }
        /* ответ придёт обычным событием */
        if self.login.launching() {
            self.env.send(Command::Login(Ask::Cancel));
            self.drain(0);
        }
    }

    fn launched(&mut self, at: Installation, result: Result<Done, ErrorCode>) {
        /* игра открыта только для этой папки: другую не трогаем */
        let here = at.path == self.game.path;
        let mut play = false;
        match result {
            Ok(Done::Login(LoginOutcome::Accepted)) => self.say(Level::Ok, msg::SIGNED_IN),
            /* игра уже открыта, а повторять вход нельзя */
            Ok(Done::Login(LoginOutcome::Rejected)) => {
                self.login_warn("login.rejected".into(), "login.rejected", here);
            }
            Ok(Done::Login(LoginOutcome::Refused)) => {
                self.login_warn("login.refused".into(), "login.refused", here);
            }
            Ok(Done::Login(LoginOutcome::Submitted)) => self.say(Level::Ok, msg::SUBMITTED),
            Ok(Done::Login(LoginOutcome::Filled)) => self.say(Level::Ok, msg::FILLED),
            Ok(Done::LaunchedWithoutLogin(code)) => self.login_failed(code, "login.without", here),
            Ok(_) => self.say(Level::Info, "log.cancelled"),
            Err(code) => {
                self.login_failed(code, "login.stopped", here);
                /* сбой входа не мешает просто открыть игру; закрытую игроком не открываем,
                а при вмешательстве в ввод она уже открыта */
                play = !matches!(code, ErrorCode::GameClosed | ErrorCode::Disturbed);
            }
        }
        if here {
            /* открыта ли она на самом деле, скажет проверка ниже */
            self.game.running = true;
        }
        if !here {
            return;
        }
        if play {
            self.env.send(Command::Play(at));
        } else {
            self.env.send(Command::Probe(at));
        }
        self.drain(0);
        self.refresh_login();
    }

    fn login_failed(&mut self, code: ErrorCode, key: &'static str, here: bool) {
        let text = Msg::with(key, [Arg::Key(error_key(code))]);
        self.login_warn(text, error_key(code), here);
    }

    /// Спокойное предупреждение: строка в журнале, уведомление и причина в карточке.
    fn login_warn(&mut self, text: Msg, problem: &'static str, here: bool) {
        /* в карточке другой игры эта причина была бы неправдой */
        if here {
            self.login.problem = Some(problem);
        }
        self.say(Level::Info, text.clone());
        self.notice = Some((text, Level::Warn));
    }
}
