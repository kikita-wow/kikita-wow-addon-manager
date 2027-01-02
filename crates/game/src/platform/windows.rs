//! Windows: версия файла, процессы, реестр, ярлыки, диски.
//! Перенесено из `kikita-wow-voice-input/src/platform/windows/system.rs`.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf, Prefix};

use windows::Win32::Foundation::{CloseHandle, ERROR_NO_MORE_FILES, HANDLE};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::*;
use windows::core::{GUID, HSTRING, Interface, PCWSTR, PWSTR};

use super::{Platform, PlatformError, PlatformResult, Process};
use crate::client::{RegistryHint, Version};

pub struct System;

struct Owned(HANDLE);
impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: дескриптор получен от системы и закрывается ровно один раз.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// COM на время обхода ярлыков; закрывается, только если открывали сами.
struct Com(bool);
impl Com {
    fn new() -> Self {
        // SAFETY: парный CoUninitialize вызывается в Drop в том же потоке.
        Com(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: CoInitializeEx в этом потоке был успешным.
            unsafe { CoUninitialize() };
        }
    }
}

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

fn from_wide(buf: &[u16]) -> PathBuf {
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    PathBuf::from(OsString::from_wide(&buf[..end]))
}

/// Путь с префиксом `\\?\`: прямые вызовы системы иначе не берут длинные пути.
fn verbatim(path: &Path) -> Vec<u16> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return wide(path);
    };
    // `components` заодно заменяет прямые слеши.
    let clean: PathBuf = path.components().collect();
    let text = clean.as_os_str().encode_wide();
    let (head, skip) = match prefix.kind() {
        Prefix::Disk(_) => (r"\\?\", 0),
        // `\\server\share` → `\\?\UNC\server\share`.
        Prefix::UNC(..) => (r"\\?\UNC\", 2),
        _ => return wide(path),
    };
    OsStr::new(head)
        .encode_wide()
        .chain(text.skip(skip))
        .chain([0])
        .collect()
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: строку выделяет система, освобождаем её CoTaskMemFree.
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = PathBuf::from(OsString::from_wide(raw.as_wide()));
        CoTaskMemFree(Some(raw.0 as _));
        Some(path)
    }
}

fn registry_string(root: HKEY, key: &str, name: &str) -> Option<PathBuf> {
    let (key, name) = (wide(key), wide(name));
    let mut buf = vec![0u16; 4096];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: буфер и его длина в байтах согласованы, строки с нулём на конце.
    unsafe {
        RegGetValueW(
            root,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as _),
            Some(&mut len),
        )
        .ok()
        .ok()?;
    }
    let path = from_wide(&buf);
    (!path.as_os_str().is_empty()).then_some(path)
}

fn image_path(pid: u32) -> Option<PathBuf> {
    // SAFETY: дескриптор закрывает Owned; длина буфера передаётся вместе с ним.
    unsafe {
        let process = Owned(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        QueryFullProcessImageNameW(
            process.0,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .ok()?;
        Some(PathBuf::from(OsString::from_wide(&buf[..len as usize])))
    }
}

/// Итог `Process32NextW`: `false` — список кончился. Любая другая ошибка —
/// отказ: неполный список нельзя выдавать за «игра закрыта».
fn has_next(result: windows::core::Result<()>) -> PlatformResult<bool> {
    match result {
        Ok(()) => Ok(true),
        Err(e) if e.code() == ERROR_NO_MORE_FILES.to_hresult() => Ok(false),
        Err(_) => Err(PlatformError::Failed),
    }
}

fn collect_links(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            if depth > 0 {
                collect_links(&path, depth - 1, out);
            }
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
        {
            out.push(path);
        }
    }
}

fn link_target(link: &Path) -> Option<PathBuf> {
    // SAFETY: COM открыт вызывающим; буфер передаётся срезом известной длины.
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        shell
            .cast::<IPersistFile>()
            .ok()?
            .Load(&HSTRING::from(link.as_os_str()), STGM_READ)
            .ok()?;
        let mut buf = [0u16; 1024];
        shell.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let path = from_wide(&buf);
        (!path.as_os_str().is_empty()).then_some(path)
    }
}

impl Platform for System {
    fn file_version(&self, exe: &Path) -> PlatformResult<Option<Version>> {
        // Файл должен читаться, иначе «нет версии» было бы неправдой.
        std::fs::File::open(exe).map_err(|_| PlatformError::Failed)?;
        let name = verbatim(exe);
        // SAFETY: буфер имеет запрошенный системой размер; указатель из
        // VerQueryValueW смотрит внутрь него, длина проверяется до чтения.
        unsafe {
            let size = GetFileVersionInfoSizeW(PCWSTR(name.as_ptr()), None);
            if size == 0 {
                return Ok(None);
            }
            let mut data = vec![0u8; size as usize];
            GetFileVersionInfoW(PCWSTR(name.as_ptr()), None, size, data.as_mut_ptr() as _)
                .map_err(|_| PlatformError::Failed)?;
            let (mut info, mut len) = (std::ptr::null_mut(), 0u32);
            let ok = VerQueryValueW(
                data.as_ptr() as _,
                windows::core::w!("\\"),
                &mut info,
                &mut len,
            );
            if !ok.as_bool() || info.is_null() || (len as usize) < size_of::<VS_FIXEDFILEINFO>() {
                return Ok(None);
            }
            let v = std::ptr::read_unaligned(info as *const VS_FIXEDFILEINFO);
            Ok(Some((
                (v.dwFileVersionMS >> 16) as u16,
                v.dwFileVersionMS as u16,
                (v.dwFileVersionLS >> 16) as u16,
            )))
        }
    }

    fn processes(&self) -> PlatformResult<Vec<Process>> {
        let mut out = Vec::new();
        // SAFETY: dwSize задан, szExeFile читается в пределах массива.
        unsafe {
            let snapshot = Owned(
                CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
                    .map_err(|_| PlatformError::Failed)?,
            );
            let mut e = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            Process32FirstW(snapshot.0, &mut e).map_err(|_| PlatformError::Failed)?;
            loop {
                let len = e
                    .szExeFile
                    .iter()
                    .position(|c| *c == 0)
                    .unwrap_or(e.szExeFile.len());
                out.push(Process {
                    pid: e.th32ProcessID,
                    name: String::from_utf16_lossy(&e.szExeFile[..len]),
                    exe: image_path(e.th32ProcessID),
                });
                if !has_next(Process32NextW(snapshot.0, &mut e))? {
                    break;
                }
            }
        }
        Ok(out)
    }

    fn registry_paths(&self, hints: &[RegistryHint]) -> PlatformResult<Vec<PathBuf>> {
        let mut out = Vec::new();
        for hint in hints {
            for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
                // Две ветви реестра: для 64- и 32-разрядных программ.
                for branch in [r"SOFTWARE\WOW6432Node", "SOFTWARE"] {
                    let key = format!(r"{branch}\{}", hint.key);
                    out.extend(registry_string(root, &key, hint.value));
                }
            }
        }
        Ok(out)
    }

    fn shortcut_targets(&self) -> PlatformResult<Vec<PathBuf>> {
        let mut links = Vec::new();
        for place in [
            &FOLDERID_Desktop,
            &FOLDERID_PublicDesktop,
            &FOLDERID_Programs,
            &FOLDERID_CommonPrograms,
        ] {
            if let Some(dir) = known_folder(place) {
                collect_links(&dir, 3, &mut links);
            }
        }
        let _com = Com::new();
        Ok(links.iter().filter_map(|l| link_target(l)).collect())
    }

    fn fixed_drives(&self) -> PlatformResult<Vec<PathBuf>> {
        const DRIVE_FIXED: u32 = 3;
        // SAFETY: без аргументов.
        let mask = unsafe { GetLogicalDrives() };
        if mask == 0 {
            return Err(PlatformError::Failed);
        }
        Ok((0..26u8)
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| format!("{}:\\", char::from(b'A' + i)))
            .filter(|d| {
                let d = wide(d);
                // SAFETY: строка с нулём на конце живёт до конца вызова.
                unsafe { GetDriveTypeW(PCWSTR(d.as_ptr())) == DRIVE_FIXED }
            })
            .map(PathBuf::from)
            .collect())
    }

    fn skip_dirs(&self) -> &[&str] {
        &[
            "windows",
            "$recycle.bin",
            "system volume information",
            "programdata",
            "node_modules",
            "winsxs",
            "appdata",
            "windows.old",
            "recovery",
        ]
    }

    fn free_space(&self, dir: &Path) -> PlatformResult<u64> {
        let dir = verbatim(dir);
        let mut free = 0u64;
        // SAFETY: указатель на u64 действителен на время вызова.
        unsafe { GetDiskFreeSpaceExW(PCWSTR(dir.as_ptr()), Some(&mut free), None, None) }
            .map_err(|_| PlatformError::Failed)?;
        Ok(free)
    }

    fn volume_present(&self, path: &Path) -> bool {
        match path.components().next() {
            Some(Component::Prefix(p)) => {
                let mut root = PathBuf::from(p.as_os_str());
                root.push(std::path::MAIN_SEPARATOR_STR);
                root.is_dir()
            }
            _ => true,
        }
    }

    fn user_data_dir(&self) -> PlatformResult<PathBuf> {
        known_folder(&FOLDERID_LocalAppData).ok_or(PlatformError::Failed)
    }
}

pub fn canonical(path: &Path) -> io::Result<PathBuf> {
    let real = std::fs::canonicalize(path)?;
    let mut parts = real.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Ok(real);
    };
    let head = match prefix.kind() {
        Prefix::VerbatimDisk(d) => OsString::from(format!("{}:", char::from(d))),
        Prefix::VerbatimUNC(server, share) => {
            let mut s = OsString::from(r"\\");
            s.push(server);
            s.push(r"\");
            s.push(share);
            s
        }
        _ => return Ok(real),
    };
    let mut out = head;
    out.push(parts.as_path().as_os_str());
    Ok(PathBuf::from(out))
}

pub fn path_key(path: &Path) -> String {
    let clean: PathBuf = path.components().collect();
    clean.to_string_lossy().to_lowercase()
}

pub fn durable_rename(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    let (from, to) = (verbatim(from), verbatim(to));
    let mut flags = MOVEFILE_WRITE_THROUGH;
    if replace {
        flags |= MOVEFILE_REPLACE_EXISTING;
    }
    // SAFETY: обе строки с нулём на конце живут до конца вызова.
    unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), flags) }.map_err(|e| {
        // HRESULT из кода Win32: младшее слово — сам код.
        io::Error::from_raw_os_error(e.code().0 & 0xffff)
    })
}

/// NTFS сохраняет запись о файле вместе с самим файлом.
pub fn sync_parent(_path: &Path) {}

/// ERROR_SHARING_VIOLATION и ERROR_LOCK_VIOLATION.
pub fn is_busy(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(32 | 33))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_process_enumeration_is_not_a_short_list() {
        use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
        assert_eq!(has_next(Ok(())), Ok(true));
        assert_eq!(has_next(Err(ERROR_NO_MORE_FILES.into())), Ok(false));
        assert_eq!(
            has_next(Err(ERROR_ACCESS_DENIED.into())),
            Err(PlatformError::Failed)
        );
    }
}
