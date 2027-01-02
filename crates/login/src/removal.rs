//! Полное удаление своих данных: сначала план, потом исполнение.
//! Удаляются только записи хранилища с нашим префиксом и свои файлы профилей.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kikita_game::uninstall::{Outside, Reason, Step};

use crate::client::has_link;
use crate::error::{ErrorCode as E, Res};
use crate::secret::{VAULT_PREFIX, Vault};
use crate::store::Store;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Имена записей хранилища.
    pub credentials: Vec<String>,
    pub files: Vec<PathBuf>,
    /// Папка профилей: убирается, только если опустела.
    folder: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub credentials_left: Vec<String>,
    pub files_left: Vec<PathBuf>,
}

fn own_credentials(vault: &dyn Vault) -> Res<Vec<String>> {
    match vault.list() {
        Ok(mut list) => {
            list.retain(|t| t.starts_with(VAULT_PREFIX));
            Ok(list)
        }
        // Где хранилища нет, записывать пароли было некуда.
        Err(E::Unavailable) => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// Ничего не меняет. `program_dir` — папка EXE, рядом с которым мог остаться старый файл.
pub fn plan(data_dir: &Path, program_dir: Option<&Path>, vault: &dyn Vault) -> Res<Plan> {
    let store = Store::new(data_dir);
    let mut credentials = own_credentials(vault)?;
    let identities = store.files();
    let identities = identities.iter().filter_map(|f| store.identity_beside(f));
    for profile in store.all().into_iter().flatten().chain(identities) {
        if (profile.password_saved || profile.credential_pending)
            && let Ok(key) = profile.stored_key()
            && !credentials.contains(&key.target())
        {
            credentials.push(key.target());
        }
    }
    let mut files = store.own_files();
    if let Some(old) = program_dir.map(Store::legacy_file)
        && old.is_file()
    {
        files.push(old);
    }
    Ok(Plan {
        credentials,
        files,
        folder: store.folder().to_path_buf(),
    })
}

/// Файлы остаются, пока не удалены все пароли: иначе удаление не повторить.
pub fn execute(plan: &Plan, vault: &dyn Vault) -> Report {
    let mut report = Report::default();
    for target in &plan.credentials {
        if target.starts_with(VAULT_PREFIX) && vault.delete(target).is_err() {
            report.credentials_left.push(target.clone());
        }
    }
    if !report.credentials_left.is_empty() {
        report.files_left = plan.files.clone();
        return report;
    }
    for file in &plan.files {
        let removed = !has_link(file)
            && match fs::remove_file(file) {
                Ok(()) => true,
                Err(e) => e.kind() == std::io::ErrorKind::NotFound,
            };
        if !removed {
            report.files_left.push(file.clone());
        }
    }
    if !has_link(&plan.folder) {
        let _ = fs::remove_dir(&plan.folder);
    }
    report
}

/// Этап «Пароли» общего удаления `kikita_game::uninstall`.
pub struct Passwords(pub Arc<dyn Vault>);

impl Outside for Passwords {
    fn step(&self) -> Step {
        Step::Passwords
    }
    fn found(&self) -> Vec<String> {
        // Пустой ответ пропустил бы этап: при сбое хранилища пароли остались бы молча.
        own_credentials(self.0.as_ref()).unwrap_or_else(|_| vec![VAULT_PREFIX.into()])
    }
    fn remove(&self) -> Result<(), Reason> {
        let list = own_credentials(self.0.as_ref()).map_err(|_| Reason::Io)?;
        let mut result = Ok(());
        for target in list {
            if self.0.delete(&target).is_err() {
                result = Err(Reason::Io);
            }
        }
        result
    }
}
