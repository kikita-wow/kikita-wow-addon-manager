//! Порядок шагов входа: один ввод и не более одной отправки, без повторов.
//!
//! Ввод идёт сообщениями прямо в окно запущенной нами игры: другое окно его не получит.
//! До входа в игре нет чата, поэтому пароль может попасть только на экран входа.

use std::time::{Duration, Instant};

use crate::error::{ErrorCode as E, Res};
use crate::secret::Secret;

const SCREEN: Duration = Duration::from_secs(120);
const ANSWER: Duration = Duration::from_secs(20);
const STEP: Duration = Duration::from_millis(50);
/// Экран показан: игре нужно несколько кадров, чтобы поставить курсор.
const SETTLE: Duration = Duration::from_millis(700);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginOutcome {
    /// Пароль введён, вход не отправлен.
    Filled,
    /// Вход отправлен, ответа сервера игра пока не записала.
    Submitted,
    /// Сервер принял имя и пароль.
    Accepted,
    /// Сервер не принял имя или пароль. Повторять нельзя: аккаунт могут заблокировать.
    Rejected,
    /// Сервер отказал по другой причине; её показывает сама игра.
    Refused,
    Cancelled,
}

/// Ответ сервера на вход.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Accepted,
    Rejected,
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    Tab,
    Home,
    Delete,
    Enter,
}

pub(crate) trait Window {
    /// Загружен ли экран входа. Закрытая игра — ошибка.
    fn ready(&mut self) -> Res<bool>;
    /// Игрок щёлкнул или печатал в игре: курсор и поля уже не те.
    fn disturbed(&mut self) -> bool;
    /// Окно, процесс и адрес сервера всё ещё те же.
    fn verify(&mut self) -> Res<()>;
    fn key(&mut self, key: Key) -> Res<()>;
    fn text(&mut self, units: &[u16]) -> Res<()>;
    fn answer(&mut self) -> Option<Answer>;
    fn wait(&mut self, duration: Duration);
}

/// `shown` — имя, которое игра подставила сама.
pub(crate) fn execute(
    w: &mut impl Window,
    account: &str,
    shown: Option<&str>,
    submit: bool,
    allowed: &dyn Fn() -> bool,
    entering: &dyn Fn(),
    read: impl FnOnce() -> Res<Secret>,
) -> Res<LoginOutcome> {
    let deadline = Instant::now() + SCREEN;
    let mut disturbed = false;
    loop {
        if !allowed() {
            return Ok(LoginOutcome::Cancelled);
        }
        disturbed |= w.disturbed();
        if w.ready()? {
            break;
        }
        if Instant::now() >= deadline {
            return Err(E::LoginTimeout);
        }
        w.wait(STEP);
    }
    entering();
    let mut left = SETTLE;
    while !left.is_zero() {
        w.wait(STEP);
        left = left.saturating_sub(STEP);
        disturbed |= w.disturbed();
    }
    if !allowed() {
        return Ok(LoginOutcome::Cancelled);
    }
    let secret = read()?;
    w.verify()?;
    if !allowed() {
        return Ok(LoginOutcome::Cancelled);
    }
    // Последней: после неё до ввода ничего не читается с диска.
    if w.disturbed() || disturbed {
        return Err(E::Disturbed);
    }
    // Всё одной очередью: между именем, паролем и отправкой игрок не успевает вмешаться.
    if !shown.is_some_and(|s| s.eq_ignore_ascii_case(account)) {
        let account: Vec<u16> = account.encode_utf16().collect();
        if let Some(shown) = shown {
            // При смене имени игра сама снимает свою галочку «Запомнить», как и при ручном вводе.
            w.key(Key::Tab)?;
            w.key(Key::Home)?;
            w.text(&account)?;
            for _ in shown.chars() {
                w.key(Key::Delete)?;
            }
        } else {
            w.text(&account)?;
        }
        w.key(Key::Tab)?;
    }
    w.text(secret.expose())?;
    if !submit {
        return Ok(LoginOutcome::Filled);
    }
    w.key(Key::Enter)?;
    drop(secret);
    let until = Instant::now() + ANSWER;
    while allowed() && Instant::now() < until {
        match w.answer() {
            Some(Answer::Accepted) => return Ok(LoginOutcome::Accepted),
            Some(Answer::Rejected) => return Ok(LoginOutcome::Rejected),
            Some(Answer::Refused) => return Ok(LoginOutcome::Refused),
            None => w.wait(STEP),
        }
        // Игрок сам закрыл игру: ждать больше нечего.
        if w.ready() == Err(E::GameClosed) {
            break;
        }
    }
    Ok(LoginOutcome::Submitted)
}

#[cfg(test)]
#[path = "flow_tests.rs"]
mod tests;
