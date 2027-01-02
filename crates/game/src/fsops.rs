//! Все изменения на диске идут через [`FsOps`]: так тест может оборвать любой шаг.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::platform;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    CreateDir,
    Write,
    Rename,
    RemoveFile,
    RemoveDir,
}

/// Подменённый исход операции.
pub enum Fault {
    Pass,
    /// Операция не выполняется.
    Fail(io::Error),
    /// Запись обрывается на середине (для остальных операций — как `Fail`).
    Torn(io::Error),
}

pub type Hook = Arc<dyn Fn(Op, &Path) -> Fault + Send + Sync>;

#[derive(Clone, Default)]
pub struct FsOps {
    hook: Option<Hook>,
}

impl FsOps {
    pub fn with_hook(hook: Hook) -> Self {
        Self { hook: Some(hook) }
    }

    fn check(&self, op: Op, path: &Path) -> io::Result<()> {
        match self.hook.as_ref().map(|h| h(op, path)) {
            Some(Fault::Fail(e) | Fault::Torn(e)) => Err(e),
            Some(Fault::Pass) | None => Ok(()),
        }
    }

    pub fn create_dir_all(&self, dir: &Path) -> io::Result<()> {
        if dir.is_dir() {
            return Ok(());
        }
        if let Some(parent) = dir.parent() {
            self.create_dir_all(parent)?;
        }
        self.check(Op::CreateDir, dir)?;
        match fs::create_dir(dir) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => Ok(()),
            Ok(()) => {
                platform::sync_parent(dir);
                Ok(())
            }
            other => other,
        }
    }

    /// Новый файл со сбросом на диск.
    pub fn write_new(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        let mut data = data;
        let mut torn = None;
        match self.hook.as_ref().map(|h| h(Op::Write, path)) {
            Some(Fault::Fail(e)) => return Err(e),
            Some(Fault::Torn(e)) => {
                data = &data[..data.len() / 2];
                torn = Some(e);
            }
            Some(Fault::Pass) | None => {}
        }
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?;
        file.write_all(data)?;
        file.sync_all()?;
        platform::sync_parent(path);
        torn.map_or(Ok(()), Err)
    }

    /// Атомарная замена содержимого: временный файл, fsync, rename.
    pub fn write_atomic(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        let temp = temp_of(path);
        if fs::symlink_metadata(&temp).is_ok() {
            self.remove_file(&temp)?;
        }
        self.write_new(&temp, data)?;
        self.check(Op::Rename, path)?;
        platform::durable_rename(&temp, path, true)
    }

    /// Переименование без замены существующего.
    pub fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.check(Op::Rename, from)?;
        platform::durable_rename(from, to, false)
    }

    pub fn remove_file(&self, path: &Path) -> io::Result<()> {
        self.check(Op::RemoveFile, path)?;
        match fs::remove_file(path) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                // Файл «только для чтения»: снимаем признак и пробуем ещё раз.
                let meta = fs::symlink_metadata(path)?;
                let mut perms = meta.permissions();
                if meta.file_type().is_symlink() || !perms.readonly() {
                    return Err(e);
                }
                #[allow(clippy::permissions_set_readonly_false)]
                perms.set_readonly(false);
                fs::set_permissions(path, perms)?;
                fs::remove_file(path)
            }
            other => other,
        }
    }

    pub fn remove_dir(&self, path: &Path) -> io::Result<()> {
        self.check(Op::RemoveDir, path)?;
        match fs::remove_dir(path) {
            /* папку с признаком «только чтение» (свой значок) Windows не удаляет */
            Err(e) if cfg!(windows) && e.kind() == io::ErrorKind::PermissionDenied => {
                let meta = fs::symlink_metadata(path)?;
                let old = meta.permissions();
                if meta.file_type().is_symlink() || !meta.is_dir() || !old.readonly() {
                    return Err(e);
                }
                let mut perms = old.clone();
                #[allow(clippy::permissions_set_readonly_false)]
                perms.set_readonly(false);
                fs::set_permissions(path, perms)?;
                fs::remove_dir(path).inspect_err(|_| {
                    let _ = fs::set_permissions(path, old);
                })
            }
            other => other,
        }
    }

    /// Удаляет дерево. Ссылки удаляются сами, по ним не ходим. Отсутствие — не ошибка.
    pub fn remove_tree(&self, path: &Path) -> io::Result<()> {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if meta.file_type().is_symlink() {
            // Ссылка на папку в Windows удаляется как папка.
            return self.remove_file(path).or_else(|_| self.remove_dir(path));
        }
        if !meta.is_dir() {
            return self.remove_file(path);
        }
        match self.hook.as_ref().map(|h| h(Op::RemoveDir, path)) {
            Some(Fault::Fail(e)) => return Err(e),
            Some(Fault::Torn(e)) => {
                tear(path)?;
                return Err(e);
            }
            Some(Fault::Pass) | None => {}
        }
        // Обход по открытым дескрипторам: папку нельзя подменить ссылкой на ходу.
        fs::remove_dir_all(path)
    }
}

/// Удаление, прерванное на середине: остаётся только последняя ветка.
fn tear(dir: &Path) -> io::Result<()> {
    let mut entries = fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?;
    let last = entries.pop();
    for entry in entries {
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())?;
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    match last {
        Some(last) if last.file_type()?.is_dir() => tear(&last.path()),
        _ => Ok(()),
    }
}

/// Временный файл рядом с целью.
pub(crate) fn temp_of(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".tmp");
    PathBuf::from(name)
}
