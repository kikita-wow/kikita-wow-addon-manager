//! Файлы данных, которые переживают обновление аддона.
//! Разбор Lua-таблицы — из `kikita-wow-addon-manager/src/voice_state.rs`,
//! но имя переменной и поля теперь берутся из описания аддона.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

/// Описание сохраняемого файла (часть описания аддона).
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Preserved {
    /// Путь внутри папки аддона, разделитель `/`.
    pub path: String,
    pub check: Check,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    /// Любые данные не больше указанного размера (игра их не исполняет).
    Any { max_len: u64 },
    /// Одно присваивание `variable = { литералы }` с разрешёнными полями.
    LuaTable {
        variable: String,
        fields: Vec<String>,
        max_len: u64,
    },
}

impl Check {
    pub(crate) fn max_len(&self) -> u64 {
        match self {
            Self::Any { max_len } | Self::LuaTable { max_len, .. } => *max_len,
        }
    }

    /// Что записать в новую версию; `None` — файл не прошёл проверку.
    pub(crate) fn accept(&self, data: &[u8]) -> Option<Vec<u8>> {
        if data.len() as u64 > self.max_len() {
            return None;
        }
        match self {
            Self::Any { .. } => Some(data.to_vec()),
            Self::LuaTable {
                variable, fields, ..
            } => {
                let text = std::str::from_utf8(data).ok()?;
                // Комментарии старого файла не переносятся.
                let literal = validate(text, variable, fields)?;
                Some(format!("-- Данные сохранены при обновлении\n{literal}\n").into_bytes())
            }
        }
    }
}

fn validate<'a>(text: &'a str, variable: &str, fields: &[String]) -> Option<&'a str> {
    let mut text = text.trim_start_matches('\u{feff}').trim_start();
    while text.starts_with("--") {
        // Блочный комментарий не разбираем.
        if text.starts_with("--[") {
            return None;
        }
        text = text.split_once('\n')?.1.trim_start();
    }
    let mut p = Parser {
        bytes: text.as_bytes(),
        at: 0,
        fields,
    };
    p.word(variable)?;
    p.token(b'=')?;
    if p.word("nil").is_none() {
        p.table(0)?;
    }
    p.space();
    (p.at == p.bytes.len()).then_some(text.trim())
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
    fields: &'a [String],
}

impl Parser<'_> {
    fn space(&mut self) {
        while self.bytes.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
    }
    fn token(&mut self, c: u8) -> Option<()> {
        self.space();
        if self.bytes.get(self.at) != Some(&c) {
            return None;
        }
        self.at += 1;
        Some(())
    }
    fn ident(&mut self) -> Option<&str> {
        self.space();
        let start = self.at;
        while self
            .bytes
            .get(self.at)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            self.at += 1;
        }
        if self.at == start {
            return None;
        }
        std::str::from_utf8(&self.bytes[start..self.at]).ok()
    }
    fn word(&mut self, word: &str) -> Option<()> {
        let before = self.at;
        if self.ident() == Some(word) {
            Some(())
        } else {
            self.at = before;
            None
        }
    }
    fn string(&mut self) -> Option<()> {
        self.token(b'"')?;
        loop {
            let b = *self.bytes.get(self.at)?;
            self.at += 1;
            match b {
                b'"' => return Some(()),
                b'\\' => {
                    let next = *self.bytes.get(self.at)?;
                    self.at += 1;
                    if next != b'\\' && next != b'"' {
                        return None;
                    }
                }
                0..=31 | 127 => return None,
                _ => {}
            }
        }
    }
    fn value(&mut self, depth: usize) -> Option<()> {
        self.space();
        match self.bytes.get(self.at)? {
            b'{' => self.table(depth + 1),
            b'"' => self.string(),
            b'-' | b'0'..=b'9' => {
                let start = self.at;
                if self.bytes[self.at] == b'-' {
                    self.at += 1;
                }
                while self.bytes.get(self.at).is_some_and(u8::is_ascii_digit) {
                    self.at += 1;
                }
                std::str::from_utf8(&self.bytes[start..self.at])
                    .ok()?
                    .parse::<i64>()
                    .ok()?;
                Some(())
            }
            _ => self.word("true").or_else(|| self.word("false")),
        }
    }
    fn table(&mut self, depth: usize) -> Option<()> {
        if depth > 4 {
            return None;
        }
        self.token(b'{')?;
        let mut seen = HashSet::new();
        loop {
            if self.token(b'}').is_some() {
                return Some(());
            }
            let start = self.at;
            if let Some(name) = self.ident().map(str::to_owned) {
                // `true`/`false` — значение, а не имя поля.
                if self.token(b'=').is_none() {
                    self.at = start;
                } else if !self.fields.contains(&name) || !seen.insert(name) {
                    return None;
                }
            }
            self.value(depth)?;
            if self.token(b',').is_none() {
                self.token(b'}')?;
                return Some(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_literal_state_is_accepted() {
        let fields: Vec<String> = ["stamp", "key", "mics", "id", "name"]
            .map(String::from)
            .to_vec();
        let ok = |t| validate(t, "State", &fields).is_some();
        assert!(ok(
            "-- старый\nState = { stamp = 12, key = \"F5\", mics = {{id = \"a\", name = \"b\"}}, }"
        ));
        assert!(ok("State = nil"));
        for bad in [
            "State = {}; os.execute(\"x\")",
            "State = { key = f() }",
            "State = { key = [[x]] }",
            "State = { stamp = 1, stamp = 2 }",
            "State = { other = 1 }",
            "State = { key = \"x\\n\" }",
            "Other = {}",
            "--[[\nState = {}",
        ] {
            assert!(!ok(bad), "{bad}");
        }
    }
}
