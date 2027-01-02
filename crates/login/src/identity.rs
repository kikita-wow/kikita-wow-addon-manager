//! Личность профиля: EXE игры, сервер входа и аккаунт.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::{ErrorCode as E, Res};
use crate::secret::VAULT_PREFIX;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CredentialKey {
    pub(crate) game: PathBuf,
    pub(crate) exe: String,
    pub(crate) server: String,
    pub(crate) account: String,
}

impl CredentialKey {
    /// `exe` — файл игры, найденный по таблице клиентов. Путь приводится к
    /// `std::fs::canonicalize`, чтобы имя записи совпадало с программой 0.4.2.
    pub fn new(exe: &Path, server: &str, account: &str) -> Res<Self> {
        let exe = exe.canonicalize().map_err(|_| E::GameNotFound)?;
        if !exe.is_file() {
            return Err(E::GameNotFound);
        }
        let game = exe.parent().ok_or(E::GameNotFound)?.to_path_buf();
        let name = exe.file_name().and_then(|n| n.to_str());
        Self::stored(&game, name.ok_or(E::GameNotFound)?, server, account)
    }
    /// Личность, сохранённая ранее: для удаления, когда игры уже нет.
    pub fn stored(game: &Path, exe: &str, server: &str, account: &str) -> Res<Self> {
        use std::path::Component;
        if !game.is_absolute()
            || game
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
            || exe.is_empty()
            || exe.contains(['/', '\\'])
        {
            return Err(E::ProfileUnreadable);
        }
        Ok(Self {
            game: game.to_path_buf(),
            exe: exe.to_owned(),
            server: normalize_server(server)?,
            account: normalize_account(account)?,
        })
    }
    pub fn game(&self) -> &Path {
        &self.game
    }
    pub fn exe(&self) -> &str {
        &self.exe
    }
    pub fn exe_path(&self) -> PathBuf {
        self.game.join(&self.exe)
    }
    pub fn server(&self) -> &str {
        &self.server
    }
    pub fn account(&self) -> &str {
        &self.account
    }
    pub fn validate(&self) -> Res<()> {
        if Self::new(&self.exe_path(), &self.server, &self.account)? != *self {
            return Err(E::ProfileDamaged);
        }
        Ok(())
    }
    /// Тот же профиль. Регистр пути не важен: в записях 0.4.2 имя EXE взято из таблицы,
    /// а на диске может быть `wow.exe`.
    pub fn same(&self, other: &Self) -> bool {
        self.server == other.server
            && self.account == other.account
            && self.target() == other.target()
    }
    /// Имя записи хранилища.
    pub fn target(&self) -> String {
        let path = self.exe_path().to_string_lossy().to_lowercase();
        let account = self.account.to_lowercase();
        let mut hash = Sha256::new();
        for part in [path.as_str(), &self.server, &account] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part.as_bytes());
        }
        format!("{VAULT_PREFIX}{:x}", hash.finalize())
    }
}

pub(crate) fn normalize_server(s: &str) -> Res<String> {
    let s = s.trim().to_ascii_lowercase();
    if s.is_empty()
        || s.len() > 253
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
        || s.starts_with(['.', '-', ':'])
        || s.ends_with(['.', '-', ':'])
    {
        return Err(E::BadServer);
    }
    Ok(s)
}

pub(crate) fn normalize_account(s: &str) -> Res<String> {
    let s = s.trim().to_owned();
    if s.is_empty() || s.len() > 128 || s.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(E::BadAccount);
    }
    Ok(s)
}
