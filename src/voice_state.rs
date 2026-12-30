//! Проверка данных State.lua перед переносом при обновлении Voice.

use crate::Res;
use std::{fs, path::Path};

const LIMIT: u64 = 64 * 1024;
const FIELDS: &[&str] = &[
    "written",
    "stamp",
    "key",
    "mic",
    "lang",
    "words",
    "overlay",
    "mode",
    "bindings",
    "whisperTarget",
    "autoSend",
    "sounds",
    "mics",
    "id",
    "name",
];

pub fn preserve(old: &Path, staged: &Path) -> Res<()> {
    if !old.exists() {
        return Ok(());
    }
    if crate::has_link(old) {
        return Err("State.lua содержит ссылку".into());
    }
    let metadata = fs::metadata(old).map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > LIMIT {
        return Err("Недопустимый State.lua".into());
    }
    let text = fs::read_to_string(old).map_err(|e| e.to_string())?;
    let literal =
        validate(&text).ok_or("State.lua содержит неизвестные данные. Прежний аддон сохранён.")?;
    // Комментарии из старого файла не переносятся.
    fs::write(staged, format!("-- Данные Voice Input\n{literal}\n")).map_err(|e| e.to_string())
}

fn validate(text: &str) -> Option<&str> {
    if text.len() > LIMIT as usize {
        return None;
    }
    let text = text.trim_start_matches('\u{feff}').trim_start();
    let text = if text.starts_with("--") {
        text.split_once('\n')?.1.trim_start()
    } else {
        text
    };
    let mut p = Parser {
        bytes: text.as_bytes(),
        at: 0,
    };
    p.word("KikitaWoWVoice_State")?;
    p.token(b'=')?;
    if !p.word("nil").is_some() {
        p.table(0)?;
    }
    p.space();
    (p.at == p.bytes.len()).then_some(text.trim())
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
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
        let mut fields = std::collections::HashSet::new();
        loop {
            if self.token(b'}').is_some() {
                return Some(());
            }
            let start = self.at;
            if let Some(name) = self.ident().map(str::to_owned) {
                if !FIELDS.contains(&name.as_str()) || !fields.insert(name) {
                    return None;
                }
                self.token(b'=')?;
            } else {
                self.at = start;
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
        assert!(validate("-- старый файл\nKikitaWoWVoice_State = { stamp = 12, key = \"F5\", mics = {{id = \"a\", name = \"b\"}}, }").is_some());
        assert!(validate("KikitaWoWVoice_State = nil").is_some());
        for bad in [
            "KikitaWoWVoice_State = {}; os.execute(\"x\")",
            "KikitaWoWVoice_State = { key = f() }",
            "KikitaWoWVoice_State = { key = [[x]] }",
            "KikitaWoWVoice_State = { stamp = 1, stamp = 2 }",
            "KikitaWoWVoice_State = { key = \"x\\n\" }",
        ] {
            assert!(validate(bad).is_none(), "{bad}");
        }
    }
}
