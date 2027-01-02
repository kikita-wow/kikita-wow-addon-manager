//! Разрешения из SavedVariables игрового аддона: читаются как данные, код не исполняется.

use std::{fs, io::Read};

use serde::{Deserialize, Serialize};

use crate::client::{Game, has_link, rules};
use crate::error::{ErrorCode as E, Res};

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
            return Err(E::ConsentUnreadable);
        }
        Ok(String::from_utf8_lossy(&self.input[start..self.at]).into_owned())
    }
    fn string(&mut self) -> Res<String> {
        self.skip();
        let quote = *self.input.get(self.at).ok_or(E::ConsentUnreadable)?;
        if quote != b'"' && quote != b'\'' {
            return Err(E::ConsentUnreadable);
        }
        self.at += 1;
        let mut out = Vec::new();
        while let Some(&c) = self.input.get(self.at) {
            self.at += 1;
            if c == quote {
                return String::from_utf8(out).map_err(|_| E::ConsentUnreadable);
            }
            if c == b'\n' || c == b'\r' {
                return Err(E::ConsentUnreadable);
            }
            if c == b'\\' {
                let e = *self.input.get(self.at).ok_or(E::ConsentUnreadable)?;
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
                        return Err(E::ConsentUnreadable);
                    }
                    out.push(n as u8);
                } else {
                    out.push(match e {
                        b'n' => b'\n',
                        b'r' => b'\r',
                        b't' => b'\t',
                        b'\\' | b'"' | b'\'' => e,
                        _ => return Err(E::ConsentUnreadable),
                    });
                }
            } else {
                out.push(c);
            }
            if out.len() > 4096 {
                return Err(E::ConsentUnreadable);
            }
        }
        Err(E::ConsentUnreadable)
    }
    fn value(&mut self, depth: usize) -> Res<Value> {
        self.skip();
        self.nodes += 1;
        if depth > 16 || self.nodes > 2048 {
            return Err(E::ConsentUnreadable);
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
                            return Err(E::ConsentUnreadable);
                        }
                        format!("#{n}")
                    };
                    if !self.take(b']') || !self.take(b'=') {
                        return Err(E::ConsentUnreadable);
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
                    return Err(E::ConsentUnreadable);
                }
                if !self.take(b',') && !self.take(b';') {
                    if !self.take(b'}') {
                        return Err(E::ConsentUnreadable);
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
            return Err(E::ConsentUnreadable);
        }
        let token =
            std::str::from_utf8(&self.input[start..self.at]).map_err(|_| E::ConsentUnreadable)?;
        match token {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            "nil" => Ok(Value::Other),
            _ if token.parse::<f64>().is_ok_and(f64::is_finite) => Ok(token
                .parse::<u64>()
                .map(Value::Number)
                .unwrap_or(Value::Other)),
            _ => Err(E::ConsentUnreadable),
        }
    }
}

pub(crate) fn parse_preferences(bytes: &[u8], variable: &str) -> Res<Preferences> {
    if bytes.len() > 65536 {
        return Err(E::ConsentUnreadable);
    }
    let mut p = Parser {
        input: bytes,
        at: 0,
        nodes: 0,
        invalid_comment: false,
    };
    if p.word()? != variable || !p.take(b'=') {
        return Err(E::ConsentUnreadable);
    }
    let Value::Table(table) = p.value(0)? else {
        return Err(E::ConsentUnreadable);
    };
    p.take(b';');
    p.skip();
    if p.at != bytes.len() || p.invalid_comment {
        return Err(E::ConsentUnreadable);
    }
    if !matches!(table.get("settingsVersion"), Some(Value::Number(1))) {
        return Err(E::ConsentUnreadable);
    }
    let (Some(Value::Bool(remember)), Some(Value::Bool(automatic))) =
        (table.get("rememberPassword"), table.get("autoLogin"))
    else {
        return Err(E::ConsentUnreadable);
    };
    if *automatic && !*remember {
        return Err(E::ConsentUnreadable);
    }
    let revision = match table.get("revision") {
        Some(Value::Number(n)) if *n <= 9007199254740990 => *n,
        None => 0,
        _ => return Err(E::ConsentUnreadable),
    };
    let forget_revision = match table.get("forgetRevision") {
        Some(Value::Number(n)) if *n <= revision => *n,
        None => 0,
        _ => return Err(E::ConsentUnreadable),
    };
    Ok(Preferences {
        remember: *remember,
        automatic: *automatic,
        revision,
        forget_revision,
    })
}

pub(crate) fn account_name_valid(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name != "."
        && name != ".."
        && !name.ends_with(['.', ' '])
        && !name
            .chars()
            .any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
}

/// `None` — файла ещё нет (интерфейс игры не перезагружался).
pub(crate) fn read_preferences(game: &Game, account: &str) -> Res<Option<Preferences>> {
    if !account_name_valid(account) {
        return Err(E::BadWtfAccount);
    }
    let (client, login) = rules(&game.client)?;
    let mut path = game.dir.clone();
    path.extend(client.settings);
    path.push("Account");
    path.push(account);
    path.extend(login.consent);
    if has_link(&path) {
        return Err(E::ConsentUnreadable);
    }
    let file = match fs::File::open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(E::ConsentUnreadable),
    };
    let before = file.metadata().map_err(|_| E::ConsentUnreadable)?;
    if !before.is_file() || before.len() > 65536 {
        return Err(E::ConsentUnreadable);
    }
    let mut bytes = Vec::new();
    (&file)
        .take(65537)
        .read_to_end(&mut bytes)
        .map_err(|_| E::ConsentUnreadable)?;
    let after = fs::metadata(&path).map_err(|_| E::ConsentUnreadable)?;
    if before.len() != after.len()
        || before.modified().ok() != after.modified().ok()
        || bytes.len() as u64 != after.len()
    {
        return Err(E::ConsentUnreadable);
    }
    parse_preferences(&bytes, login.consent_variable).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_only_data_and_rejects_partial_or_future_versions() {
        let parse = |b: &[u8]| parse_preferences(b, "KikitaWoWAdvancedLoginDB");
        let good = br#"KikitaWoWAdvancedLoginDB = { ["settingsVersion"] = 1, ["rememberPassword"] = true, ["autoLogin"] = false, ["revision"] = 4, ["__kikitaView"] = { version = 1, states = {} } }"#;
        assert_eq!(
            parse(good).unwrap(),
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
        ] { assert!(parse(bad).is_err()); }
        assert!(!account_name_valid("../x"));
        assert!(!account_name_valid("C:\\x"));
    }
}
