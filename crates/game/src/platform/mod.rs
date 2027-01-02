//! Всё обращение к операционной системе. Остальной код `cfg(windows)` не использует.

use std::io;
use std::path::{Path, PathBuf};

use crate::client::{RegistryHint, Version};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use self::windows as os;

#[cfg(target_os = "linux")]
mod procfs;
#[cfg(not(windows))]
mod unsupported;
#[cfg(not(windows))]
use self::unsupported as os;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlatformError {
    Unsupported,
    /// Вызов системы не удался.
    Failed,
}

pub type PlatformResult<T> = Result<T, PlatformError>;

#[derive(Clone, Debug)]
pub struct Process {
    pub pid: u32,
    /// Имя файла процесса.
    pub name: String,
    /// Полный путь; `None` — система не отдала.
    pub exe: Option<PathBuf>,
}

/// Сведения системы. В тестах подменяется.
pub trait Platform: Send + Sync {
    /// `Ok(None)` — в файле нет сведений о версии.
    fn file_version(&self, exe: &Path) -> PlatformResult<Option<Version>>;
    fn processes(&self) -> PlatformResult<Vec<Process>>;
    fn registry_paths(&self, hints: &[RegistryHint]) -> PlatformResult<Vec<PathBuf>>;
    /// Цели ярлыков рабочего стола и меню «Пуск».
    fn shortcut_targets(&self) -> PlatformResult<Vec<PathBuf>>;
    /// Корни постоянных дисков (без съёмных и сетевых).
    fn fixed_drives(&self) -> PlatformResult<Vec<PathBuf>>;
    /// Имена папок (в нижнем регистре), которые обход пропускает.
    fn skip_dirs(&self) -> &[&str];
    fn free_space(&self, dir: &Path) -> PlatformResult<u64>;
    /// Доступен ли диск (том), на котором лежит путь.
    fn volume_present(&self, path: &Path) -> bool;
    fn user_data_dir(&self) -> PlatformResult<PathBuf>;
}

/// Настоящая система.
pub use self::os::System;

/// Настоящий путь без ссылок (и без служебного префикса Windows).
pub fn canonical(path: &Path) -> io::Result<PathBuf> {
    os::canonical(path)
}

/// Ключ для сравнения путей с учётом правил регистра системы.
pub fn path_key(path: &Path) -> String {
    os::path_key(path)
}

/// Переименование на одном томе, по возможности сразу записанное на диск.
pub(crate) fn durable_rename(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    os::durable_rename(from, to, replace)
}

/// Записывает на диск появление файла в папке (где это делается отдельно от файла).
pub(crate) fn sync_parent(path: &Path) {
    os::sync_parent(path);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IoClass {
    Busy,
    Denied,
    NoSpace,
    Other,
}

pub(crate) fn classify(e: &io::Error) -> IoClass {
    if os::is_busy(e) {
        return IoClass::Busy;
    }
    match e.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => IoClass::Denied,
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => IoClass::NoSpace,
        _ => IoClass::Other,
    }
}
