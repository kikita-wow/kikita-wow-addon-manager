//! Системы, где сведения о клиенте пока не реализованы (Linux/Wine — цель 1.0).
//! На Linux есть только список процессов.

use std::io;
use std::path::{Path, PathBuf};

use super::{Platform, PlatformError, PlatformResult, Process};
use crate::client::{RegistryHint, Version};

pub struct System;

impl Platform for System {
    fn file_version(&self, _exe: &Path) -> PlatformResult<Option<Version>> {
        Err(PlatformError::Unsupported)
    }
    fn processes(&self) -> PlatformResult<Vec<Process>> {
        #[cfg(target_os = "linux")]
        return super::procfs::processes();
        #[cfg(not(target_os = "linux"))]
        Err(PlatformError::Unsupported)
    }
    fn registry_paths(&self, _hints: &[RegistryHint]) -> PlatformResult<Vec<PathBuf>> {
        Err(PlatformError::Unsupported)
    }
    fn shortcut_targets(&self) -> PlatformResult<Vec<PathBuf>> {
        Err(PlatformError::Unsupported)
    }
    fn fixed_drives(&self) -> PlatformResult<Vec<PathBuf>> {
        Err(PlatformError::Unsupported)
    }
    fn skip_dirs(&self) -> &[&str] {
        &[]
    }
    fn free_space(&self, _dir: &Path) -> PlatformResult<u64> {
        Err(PlatformError::Unsupported)
    }
    fn volume_present(&self, _path: &Path) -> bool {
        true
    }
    fn user_data_dir(&self) -> PlatformResult<PathBuf> {
        Err(PlatformError::Unsupported)
    }
}

pub fn canonical(path: &Path) -> io::Result<PathBuf> {
    std::fs::canonicalize(path)
}

pub fn path_key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub fn durable_rename(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    if !replace && std::fs::symlink_metadata(to).is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    std::fs::rename(from, to)?;
    sync_parent(to);
    sync_parent(from);
    Ok(())
}

/// Ошибку не сообщаем: действие уже выполнено, а сетевые и FUSE-тома могут
/// не поддерживать сброс папки. Ошибка означала бы «ничего не изменилось».
pub fn sync_parent(path: &Path) {
    if let Some(dir) = path.parent().and_then(|d| std::fs::File::open(d).ok()) {
        let _ = dir.sync_all();
    }
}

pub fn is_busy(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::ResourceBusy | io::ErrorKind::ExecutableFileBusy
    )
}
