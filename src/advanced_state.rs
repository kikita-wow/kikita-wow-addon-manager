//! Данные Advanced Login. SavedVariables разбираются как ограниченный формат данных.
use super::login::LoginProfile;
use crate::{Res, has_link};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preferences {
    pub remember: bool,
    pub automatic: bool,
    pub revision: u64,
    pub forget_revision: u64,
}

struct Parser<'a> {
    input: &'a [u8],
    at: usize,
    nodes: usize,
    invalid_comment: bool,
}
#[derive(Debug)]
enum Value {
    Bool(bool),
    Number(u64),
    Table(std::collections::BTreeMap<String, Value>),
    Other,
}
impl Parser<'_> {
    fn skip(&mut self) {
        loop {
            while self.input.get(self.at).is_some_and(u8::is_ascii_whitespace) {
                self.at += 1;
            }
            if self.input.get(self.at..self.at + 2) != Some(b"--") {
                break;
            }
            if self.input.get(self.at + 2) == Some(&b'[') {
                let mut i = self.at + 3;
                while self.input.get(i) == Some(&b'=') {
                    i += 1;
                }
                if self.input.get(i) == Some(&b'[') {
                    self.invalid_comment = true;
                }
            }
            while self
                .input
                .get(self.at)
                .is_some_and(|c| *c != b'\n' && *c != b'\r')
            {
                self.at += 1;
            }
        }
    }
    fn take(&mut self, c: u8) -> bool {
        self.skip();
        if self.input.get(self.at) == Some(&c) {
            self.at += 1;
            true
        } else {
            false
        }
    }
    fn word(&mut self) -> Res<String> {
        self.skip();
        let start = self.at;
        while self
            .input
            .get(self.at)
            .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
        {
            self.at += 1;
        }
        if self.at == start {
            return Err("Некорректные SavedVariables".into());
        }
        Ok(String::from_utf8_lossy(&self.input[start..self.at]).into_owned())
    }
    fn string(&mut self) -> Res<String> {
        self.skip();
        let quote = *self.input.get(self.at).ok_or("Ожидается строка")?;
        if quote != b'"' && quote != b'\'' {
            return Err("Ожидается строка".into());
        }
        self.at += 1;
        let mut out = Vec::new();
        while let Some(&c) = self.input.get(self.at) {
            self.at += 1;
            if c == quote {
                return String::from_utf8(out).map_err(|_| "Некорректная строка".into());
            }
            if c == b'\n' || c == b'\r' {
                return Err("Некорректная строка".into());
            }
            if c == b'\\' {
                let e = *self.input.get(self.at).ok_or("Незавершённая строка")?;
                self.at += 1;
                if e.is_ascii_digit() {
                    let mut n = (e - b'0') as u16;
                    for _ in 0..2 {
                        if let Some(d) = self.input.get(self.at).filter(|d| d.is_ascii_digit()) {
                            n = n * 10 + (*d - b'0') as u16;
                            self.at += 1;
                        } else {
                            break;
                        }
                    }
                    if n > 255 {
                        return Err("Некорректное экранирование".into());
                    }
                    out.push(n as u8);
                } else {
                    out.push(match e {
                        b'n' => b'\n',
                        b'r' => b'\r',
                        b't' => b'\t',
                        b'\\' | b'"' | b'\'' => e,
                        _ => return Err("Некорректное экранирование".into()),
                    });
                }
            } else {
                out.push(c);
            }
            if out.len() > 4096 {
                return Err("Слишком длинная строка".into());
            }
        }
        Err("Незавершённая строка".into())
    }
    fn value(&mut self, depth: usize) -> Res<Value> {
        self.skip();
        self.nodes += 1;
        if depth > 16 || self.nodes > 2048 {
            return Err("Слишком сложные SavedVariables".into());
        }
        if self.take(b'{') {
            let mut table = std::collections::BTreeMap::new();
            let mut index = 1;
            while !self.take(b'}') {
                self.skip();
                let key;
                if self.take(b'[') {
                    self.skip();
                    key = if matches!(self.input.get(self.at), Some(b'"' | b'\'')) {
                        self.string()?
                    } else {
                        let n = self.word()?;
                        if !n.bytes().all(|b| b.is_ascii_digit()) {
                            return Err("Вычисляемый ключ запрещён".into());
                        }
                        format!("#{n}")
                    };
                    if !self.take(b']') || !self.take(b'=') {
                        return Err("Некорректный ключ".into());
                    }
                } else {
                    let start = self.at;
                    if self
                        .input
                        .get(self.at)
                        .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
                    {
                        let candidate = self.word()?;
                        if self.take(b'=') {
                            key = candidate;
                        } else {
                            self.at = start;
                            key = format!("#{index}");
                            index += 1;
                        }
                    } else {
                        key = format!("#{index}");
                        index += 1;
                    }
                }
                let value = self.value(depth + 1)?;
                if table.insert(key, value).is_some() {
                    return Err("Повторный ключ".into());
                }
                if !self.take(b',') && !self.take(b';') {
                    if !self.take(b'}') {
                        return Err("Некорректная таблица".into());
                    }
                    break;
                }
            }
            return Ok(Value::Table(table));
        }
        self.skip();
        if matches!(self.input.get(self.at), Some(b'"' | b'\'')) {
            self.string()?;
            return Ok(Value::Other);
        }
        let start = self.at;
        while self
            .input
            .get(self.at)
            .is_some_and(|c| c.is_ascii_alphanumeric() || b"._+-".contains(c))
        {
            self.at += 1;
        }
        if self.at == start {
            return Err("Некорректное значение".into());
        }
        let token = std::str::from_utf8(&self.input[start..self.at])
            .map_err(|_| "Некорректное значение")?;
        match token {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            "nil" => Ok(Value::Other),
            _ if token.parse::<f64>().is_ok_and(f64::is_finite) => Ok(token
                .parse::<u64>()
                .map(Value::Number)
                .unwrap_or(Value::Other)),
            _ => Err("Недопустимое выражение в SavedVariables".into()),
        }
    }
}

pub fn parse_preferences(bytes: &[u8]) -> Res<Preferences> {
    if bytes.len() > 65536 {
        return Err("SavedVariables слишком велики".into());
    }
    let mut p = Parser {
        input: bytes,
        at: 0,
        nodes: 0,
        invalid_comment: false,
    };
    if p.word()? != "KikitaWoWAdvancedLoginDB" || !p.take(b'=') {
        return Err("Не найдено описание Advanced Login".into());
    }
    let Value::Table(table) = p.value(0)? else {
        return Err("Ожидается таблица настроек".into());
    };
    p.take(b';');
    p.skip();
    if p.at != bytes.len() || p.invalid_comment {
        return Err("Лишние данные в SavedVariables".into());
    }
    if !matches!(table.get("settingsVersion"), Some(Value::Number(1))) {
        return Err("Неподдерживаемая версия настроек".into());
    }
    let (Some(Value::Bool(remember)), Some(Value::Bool(automatic))) =
        (table.get("rememberPassword"), table.get("autoLogin"))
    else {
        return Err("Настройки Advanced Login повреждены".into());
    };
    if *automatic && !*remember {
        return Err("Автовход требует запоминания".into());
    }
    let revision = match table.get("revision") {
        Some(Value::Number(n)) if *n <= 9007199254740990 => *n,
        None => 0,
        _ => return Err("Некорректная ревизия настроек".into()),
    };
    let forget_revision = match table.get("forgetRevision") {
        Some(Value::Number(n)) if *n <= revision => *n,
        None => 0,
        _ => return Err("Некорректная ревизия отзыва".into()),
    };
    Ok(Preferences {
        remember: *remember,
        automatic: *automatic,
        revision,
        forget_revision,
    })
}

pub fn account_name_valid(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name != "."
        && name != ".."
        && !name.ends_with(['.', ' '])
        && !name
            .chars()
            .any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
}

pub fn read_preferences(game: &Path, account: &str) -> Res<Option<Preferences>> {
    if !account_name_valid(account) {
        return Err("Недопустимая папка аккаунта WoW".into());
    }
    let path = game
        .join("WTF")
        .join("Account")
        .join(account)
        .join("SavedVariables/KikitaWoWAdvancedLogin.lua");
    if has_link(&path) {
        return Err("SavedVariables содержат ссылку или junction".into());
    }
    let file = match fs::File::open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Не удалось открыть SavedVariables: {e}")),
    };
    let before = file.metadata().map_err(|e| e.to_string())?;
    if !before.is_file() || before.len() > 65536 {
        return Err("Недопустимый файл SavedVariables".into());
    }
    let mut bytes = Vec::new();
    (&file)
        .take(65537)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let after = fs::metadata(&path).map_err(|e| e.to_string())?;
    if before.len() != after.len()
        || before.modified().ok() != after.modified().ok()
        || bytes.len() as u64 != after.len()
    {
        return Err("SavedVariables изменились во время чтения. Повторите проверку.".into());
    }
    parse_preferences(&bytes).map(Some)
}

/// Remove only the selected game's addon. SavedVariables remain in WTF.
pub fn remove_game_addon(game: &Path) -> Res<()> {
    crate::validate_game(game)?;
    if crate::game_running() {
        return Err("Закройте WoW перед удалением аддона.".into());
    }
    let target = game.join("Interface/AddOns/KikitaWoWAdvancedLogin");
    let backups = game.join("Interface/.KikitaBackups");
    if has_link(&target) || has_link(&backups) {
        return Err("Недопустимая ссылка в папке игры.".into());
    }
    if !target.exists() {
        return Ok(());
    }
    fs::create_dir_all(&backups).map_err(|e| e.to_string())?;
    let destination = backups.join(format!(
        "KikitaWoWAdvancedLogin-removed-{}-{}",
        std::process::id(),
        crate::stamp()
    ));
    if destination.exists() {
        return Err("Папка резервной копии уже существует.".into());
    }
    fs::rename(target, destination).map_err(|e| format!("Не удалось удалить игровой аддон: {e}"))
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub game: PathBuf,
    pub wtf_account: String,
    pub server: String,
    pub account: String,
    pub calibration: Option<LoginProfile>,
    pub password_saved: bool,
    #[serde(default)]
    pub credential_pending: bool,
    #[serde(default)]
    pub consent_epoch: u64,
    #[serde(default)]
    pub last_preferences: Option<Preferences>,
}

/// A stale file or a revoked consent can never authorize a stored credential.
pub fn validate_preferences(p: &Profile, current: Preferences) -> Res<()> {
    if p.credential_pending
        || !p.password_saved
        || !current.remember
        || current.forget_revision != p.consent_epoch
    {
        return Err("Разрешение на пароль отсутствует. Настройте профиль заново.".into());
    }
    if let Some(previous) = p.last_preferences {
        if current.revision < previous.revision
            || (current.revision == previous.revision && current != previous)
        {
            return Err(
                "Обнаружены устаревшие настройки. Перезагрузите UI и проверьте профиль.".into(),
            );
        }
    }
    Ok(())
}

/// Persist the disabled state before touching the vault. A failed deletion stays
/// pending on disk and is retried without ever authorizing the old password.
pub fn reconcile_with(
    profiles: &mut [Profile],
    read: impl Fn(&Profile) -> Res<Option<Preferences>>,
    delete: impl Fn(&Profile) -> Res<()>,
    persist: impl Fn(&[Profile]) -> Res<()>,
) -> Vec<String> {
    let mut errors = Vec::new();
    for i in 0..profiles.len() {
        let result = (|| -> Res<()> {
            if !profiles[i].credential_pending {
                let Some(current) = read(&profiles[i])? else {
                    return Ok(());
                };
                if let Some(previous) = profiles[i].last_preferences {
                    if current.revision < previous.revision
                        || (current.revision == previous.revision && current != previous)
                    {
                        return Err("Обнаружены устаревшие настройки Advanced Login.".into());
                    }
                }
                let revoked =
                    !current.remember || current.forget_revision != profiles[i].consent_epoch;
                if revoked && profiles[i].password_saved {
                    let old = profiles[i].clone();
                    profiles[i].password_saved = false;
                    profiles[i].credential_pending = true;
                    profiles[i].last_preferences = Some(current);
                    if let Err(e) = persist(profiles) {
                        profiles[i] = old;
                        return Err(e);
                    }
                } else if profiles[i].last_preferences != Some(current) {
                    let old = profiles[i].clone();
                    profiles[i].last_preferences = Some(current);
                    if let Err(e) = persist(profiles) {
                        profiles[i] = old;
                        return Err(e);
                    }
                }
            }
            if profiles[i].credential_pending {
                delete(&profiles[i])?;
                profiles[i].credential_pending = false;
                if let Err(e) = persist(profiles) {
                    profiles[i].credential_pending = true;
                    return Err(e);
                }
            }
            Ok(())
        })();
        if let Err(e) = result {
            errors.push(e);
        }
    }
    errors
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Store {
    version: u32,
    profiles: Vec<Profile>,
}
fn store_path() -> Res<PathBuf> {
    Ok(crate::modules::root()?.join("advanced-login-profiles.json"))
}
pub fn load_profiles() -> Res<Vec<Profile>> {
    let path = store_path()?;
    if has_link(&path) {
        return Err("Недопустимая ссылка на профили".into());
    }
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    if bytes.len() > 1024 * 1024 {
        return Err("Файл профилей слишком большой".into());
    }
    let store: Store = serde_json::from_slice(&bytes)
        .map_err(|_| "Не удалось прочитать профили Advanced Login")?;
    if store.version != 1 || store.profiles.len() > 100 {
        return Err("Неизвестная версия профилей".into());
    }
    Ok(store.profiles)
}
pub fn save_profiles(profiles: &[Profile]) -> Res<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    if profiles.len() > 100 {
        return Err("Слишком много профилей".into());
    }
    let path = store_path()?;
    if has_link(&path) {
        return Err("Недопустимая ссылка на профили".into());
    }
    let parent = path.parent().ok_or("Нет папки профилей")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let suffix = format!(
        "{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let tmp = parent.join(format!(".advanced-{suffix}.tmp"));
    let backup = parent.join(format!(".advanced-{suffix}.bak"));
    let bytes = serde_json::to_vec_pretty(&serde_json::json!({"version":1,"profiles":profiles}))
        .map_err(|e| e.to_string())?;
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    use std::io::Write;
    out.write_all(&bytes)
        .and_then(|_| out.sync_all())
        .map_err(|e| e.to_string())?;
    drop(out);
    let existed = path.exists();
    if existed {
        fs::rename(&path, &backup).map_err(|e| e.to_string())?;
    }
    if let Err(e) = fs::rename(&tmp, &path) {
        if existed {
            fs::rename(&backup, &path).map_err(|r| format!("Ошибка записи {e}, откат {r}"))?;
        }
        return Err(e.to_string());
    }
    if existed {
        let _ = fs::remove_file(backup);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn profile() -> Profile {
        Profile {
            game: PathBuf::from("test-game"),
            wtf_account: "TEST".into(),
            server: "example.invalid".into(),
            account: "test".into(),
            calibration: None,
            password_saved: true,
            credential_pending: false,
            consent_epoch: 0,
            last_preferences: Some(Preferences {
                remember: true,
                automatic: false,
                revision: 1,
                forget_revision: 0,
            }),
        }
    }
    #[test]
    fn parses_only_data_and_rejects_partial_or_future_versions() {
        let good = br#"KikitaWoWAdvancedLoginDB = { ["settingsVersion"] = 1, ["rememberPassword"] = true, ["autoLogin"] = false, ["revision"] = 4, ["__kikitaView"] = { version = 1, states = {} } }"#;
        assert_eq!(
            parse_preferences(good).unwrap(),
            Preferences {
                remember: true,
                automatic: false,
                revision: 4,
                forget_revision: 0
            }
        );
        for bad in [
            &good[..good.len()-1],
            b"KikitaWoWAdvancedLoginDB = {settingsVersion=2,rememberPassword=true,autoLogin=false}",
            b"KikitaWoWAdvancedLoginDB = {settingsVersion=1,rememberPassword=false,autoLogin=true}",
            b"KikitaWoWAdvancedLoginDB = {settingsVersion=1,rememberPassword=true,autoLogin=false}; os.execute('x')",
            b"KikitaWoWAdvancedLoginDB = {settingsVersion=1,rememberPassword=true,rememberPassword=false,autoLogin=false}",
            b"KikitaWoWAdvancedLoginDB = {settingsVersion=1,rememberPassword=true,autoLogin=false,evil=function() end}",
            b"KikitaWoWAdvancedLoginDB = {settingsVersion=1,rememberPassword=true,[autoLogin]=true}",
            b"KikitaWoWAdvancedLoginDB = {settingsVersion=1,rememberPassword=true,--[[\nautoLogin=true\n--]]\n}",
            b"KikitaWoWAdvancedLoginDB = {settingsVersion=1,rememberPassword=true,autoLogin=false,revision=9007199254740991}",
        ] { assert!(parse_preferences(bad).is_err()); }
        assert!(!account_name_valid("../x"));
        assert!(!account_name_valid("C:\\x"));
    }
    #[test]
    fn revoked_consent_cannot_restore_a_password_after_host_restart() {
        let mut profiles = vec![profile()];
        let later = Preferences {
            remember: true,
            automatic: true,
            revision: 3,
            forget_revision: 1,
        };
        assert!(validate_preferences(&profiles[0], later).is_err());
        let writes = std::cell::RefCell::new(Vec::new());
        let errors = reconcile_with(
            &mut profiles,
            |_| Ok(Some(later)),
            |p| {
                assert!(p.credential_pending && !p.password_saved);
                Err("fake vault unavailable".into())
            },
            |ps| {
                writes.borrow_mut().push(ps[0].credential_pending);
                Ok(())
            },
        );
        assert_eq!(errors.len(), 1);
        assert_eq!(*writes.borrow(), vec![true]);
        assert!(profiles[0].credential_pending && !profiles[0].password_saved);
        assert!(validate_preferences(&profiles[0], later).is_err());
        let errors = reconcile_with(
            &mut profiles,
            |_| panic!("pending deletion needs no game"),
            |_| Ok(()),
            |_| Ok(()),
        );
        assert!(errors.is_empty());
        assert!(!profiles[0].credential_pending && !profiles[0].password_saved);
    }
    #[test]
    fn failed_persistence_never_deletes_and_stale_settings_never_authorize() {
        let mut profiles = vec![profile()];
        let stale = Preferences {
            remember: true,
            automatic: true,
            revision: 1,
            forget_revision: 0,
        };
        assert!(validate_preferences(&profiles[0], stale).is_err());
        let errors = reconcile_with(
            &mut profiles,
            |_| Ok(Some(stale)),
            |_| panic!("stale"),
            |_| Ok(()),
        );
        assert_eq!(errors.len(), 1);
        let revoke = Preferences {
            remember: false,
            automatic: false,
            revision: 2,
            forget_revision: 1,
        };
        let errors = reconcile_with(
            &mut profiles,
            |_| Ok(Some(revoke)),
            |_| panic!("not persisted"),
            |_| Err("disk".into()),
        );
        assert_eq!(errors.len(), 1);
        assert!(profiles[0].password_saved && !profiles[0].credential_pending);
    }
}
