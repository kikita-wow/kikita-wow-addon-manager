//! Что сама игра пишет на диск об экране входа. Файлы клиента только читаются.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::client::LoginClient;
use crate::error::{ErrorCode as E, Res};
use crate::flow::Answer;

const MAX: u64 = 4 * 1024 * 1024;

fn join(game: &Path, parts: &[&str]) -> PathBuf {
    parts.iter().fold(game.to_path_buf(), |p, s| p.join(s))
}

/// Чужие кодировки и обрывки строк входу не мешают.
fn text(path: &Path) -> io::Result<String> {
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(MAX).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Настройки клиента, от которых зависит вид экрана входа.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Config {
    /// Имя, которое игра подставит сама; тогда курсор уже стоит в поле пароля.
    pub account: Option<String>,
    /// Приняты ли соглашения: до этого вместо входа показан их текст.
    pub agreed: bool,
}

impl Config {
    /// До первого запуска файла нет. Сбой чтения — не то же самое: имя в поле неизвестно.
    pub fn read(client: &LoginClient, game: &Path) -> Res<Self> {
        match text(&join(game, client.config)) {
            Ok(text) => Ok(Self::parse(client, &text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(_) => Err(E::ConfigUnreadable),
        }
    }
    fn parse(client: &LoginClient, text: &str) -> Self {
        let value = |name: &str| {
            text.lines().rev().find_map(|line| {
                let line = line.trim_start_matches('\u{feff}').trim();
                let (set, rest) = line.split_once(char::is_whitespace)?;
                let (key, value) = rest.trim_start().split_once(char::is_whitespace)?;
                (set.eq_ignore_ascii_case("set") && key.eq_ignore_ascii_case(name))
                    .then(|| value.trim().trim_matches('"').to_owned())
            })
        };
        Self {
            account: value(client.account_setting).filter(|v| !v.is_empty()),
            agreed: client
                .agreements
                .iter()
                .all(|name| value(name).as_deref() == Some("1")),
        }
    }
}

/// Журнал игры до запуска: новое отличается от старого.
pub(crate) struct Log {
    path: PathBuf,
    written: Option<SystemTime>,
    before: String,
}

impl Log {
    pub fn watch(game: &Path, parts: &[&str]) -> Self {
        let path = join(game, parts);
        Self {
            written: modified(&path),
            before: text(&path).unwrap_or_default(),
            path,
        }
    }
    pub fn changed(&self) -> bool {
        let now = modified(&self.path);
        now.is_some() && now != self.written
    }
    /// Дописанное после `watch`; переписанный заново журнал новый весь.
    fn fresh(&self) -> String {
        if !self.changed() {
            return String::new();
        }
        let now = text(&self.path).unwrap_or_default();
        match now.strip_prefix(self.before.as_str()) {
            Some(rest) => rest.to_owned(),
            None => now,
        }
    }
    /// Ответ сервера на вход; `None` — ещё не пришёл.
    pub fn answer(&self, rejections: &[&str]) -> Option<Answer> {
        answer(&self.fresh(), rejections)
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn answer(log: &str, rejections: &[&str]) -> Option<Answer> {
    // Недописанная строка ещё не ответ.
    let whole = &log[..log.rfind('\n')?];
    whole.lines().find_map(|line| {
        let (_, rest) = line.split_once("GRUNT: state:")?;
        let (state, result) = rest.split_once("result:")?;
        let result = result.split_whitespace().next()?;
        if state.trim() == "LOGIN_STATE_AUTHENTICATED" {
            return Some(Answer::Accepted);
        }
        if !result.starts_with("LOGIN_") || result == "LOGIN_OK" {
            return None;
        }
        let rejected = rejections.iter().any(|r| result.starts_with(r));
        Some(if rejected {
            Answer::Rejected
        } else {
            Answer::Refused
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::rules;

    fn answer(log: &str) -> Option<Answer> {
        let client = rules(kikita_game::LEGACY_ID).unwrap().1;
        super::answer(log, client.rejections)
    }

    fn parse(text: &str) -> Config {
        Config::parse(rules(kikita_game::LEGACY_ID).unwrap().1, text)
    }

    #[test]
    fn config_tells_the_account_and_the_agreements() {
        let all = "SET readTOS \"1\"\r\nSET readEULA \"1\"\r\nSET accountName \"Tester\"\r\n";
        let config = parse(all);
        assert_eq!(config.account.as_deref(), Some("Tester"));
        assert!(config.agreed);
        assert_eq!(parse("SET accountName \"\"").account, None);
        assert!(!parse("SET readTOS \"1\"\nSET readEULA \"0\"").agreed);
        assert_eq!(parse(""), Config::default());
        assert_eq!(parse("SET\nSET accountName\n\u{fffd}"), Config::default());
    }

    #[test]
    fn unreadable_config_is_not_an_empty_name() {
        let client = rules(kikita_game::LEGACY_ID).unwrap().1;
        let dir = std::env::temp_dir().join(format!("kikita-login-cfg-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(Config::read(client, &dir), Ok(Config::default()));
        // Папка вместо файла не читается.
        fs::create_dir_all(dir.join("WTF").join("Config.wtf")).unwrap();
        assert_eq!(Config::read(client, &dir), Err(E::ConfigUnreadable));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn server_answer_comes_from_the_connection_log() {
        let line = |s: &str, r: &str| format!("1/2 00:31:30.414  GRUNT: state: {s} result: {r} \n");
        let start = line("LOGIN_STATE_CONNECTING", "LOGIN_OK")
            + &line("RESPONSE_CONNECTED", "LOGIN_OK 127.0.0.1:3724");
        assert_eq!(answer(&start), None);
        assert_eq!(
            answer(&(start.clone() + "1/2 GRUNT: state: LOGIN_STATE_X result: LOGIN_UNKNOWN_ACC")),
            None,
            "недописанная строка"
        );
        let good = start.clone()
            + &line("LOGIN_STATE_AUTHENTICATED", "LOGIN_OK")
            + &line("LOGIN_STATE_DISCONNECTED", "LOGIN_OK");
        assert_eq!(answer(&good), Some(Answer::Accepted));
        let bad = start.clone() + &line("LOGIN_STATE_FAILED", "LOGIN_UNKNOWN_ACCOUNT");
        assert_eq!(answer(&bad), Some(Answer::Rejected));
        let busy = start + &line("LOGIN_STATE_FAILED", "LOGIN_SERVER_DOWN");
        assert_eq!(answer(&busy), Some(Answer::Refused));
    }

    #[test]
    fn only_new_lines_of_the_log_count() {
        let dir = std::env::temp_dir().join(format!("kikita-login-log-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("c.log");
        let good = "GRUNT: state: LOGIN_STATE_AUTHENTICATED result: LOGIN_OK\n";
        let bad = "GRUNT: state: LOGIN_STATE_FAILED result: LOGIN_FAILED\n";
        fs::write(&file, good).unwrap();
        let log = Log::watch(&dir, &["c.log"]);
        assert_eq!((log.changed(), log.answer(&[])), (false, None));
        std::thread::sleep(std::time::Duration::from_millis(30));
        fs::write(&file, format!("{good}{bad}")).unwrap();
        assert_eq!(log.answer(&[]), Some(Answer::Refused));
        fs::write(&file, bad).unwrap();
        assert_eq!(log.answer(&[]), Some(Answer::Refused));
        fs::remove_dir_all(&dir).unwrap();
    }
}
