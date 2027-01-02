//! Процессы Linux. Игра под Wine — обычный процесс: имя EXE видно в `cmdline`,
//! настоящий путь — в `maps`, куда Wine отображает заголовок EXE.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use super::{PlatformError, PlatformResult, Process};

pub fn processes() -> PlatformResult<Vec<Process>> {
    // Из песочницы Flatpak чужих процессов не видно: «не запущена» было бы неправдой.
    if Path::new("/.flatpak-info").exists() {
        return Err(PlatformError::Unsupported);
    }
    let entries = fs::read_dir("/proc").map_err(|_| PlatformError::Failed)?;
    let out: Vec<Process> = entries
        .flatten()
        .filter_map(|e| {
            let pid = e.file_name().to_str()?.parse().ok()?;
            inspect(&e.path(), pid)
        })
        .collect();
    if out.is_empty() {
        return Err(PlatformError::Failed);
    }
    Ok(out)
}

/// `None` — процесс уже закончился.
fn inspect(dir: &Path, pid: u32) -> Option<Process> {
    if finished(&fs::read(dir.join("stat")).ok()?) {
        return None;
    }
    let cmdline = fs::read(dir.join("cmdline")).ok()?;
    let named = cmdline
        .split(|b| *b == 0)
        .map(|arg| file_name(&String::from_utf8_lossy(arg)))
        .find(|name| is_exe(name));
    let mut mapped = fs::read(dir.join("maps"))
        .map(|maps| mapped_exes(&maps))
        .unwrap_or_default();
    let same = mapped.iter().position(|p| {
        let name = p.file_name().map(|n| n.to_string_lossy());
        name.zip(named.as_deref())
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
    });
    let exe = if mapped.is_empty() {
        // Путь загрузчика Wine вместо пути игры обманул бы проверку.
        fs::read_link(dir.join("exe"))
            .ok()
            .filter(|_| named.is_none())
    } else {
        Some(mapped.swap_remove(same.unwrap_or(0)))
    };
    let name = named
        .or_else(|| Some(exe.as_ref()?.file_name()?.to_string_lossy().into_owned()))
        .or_else(|| Some(fs::read_to_string(dir.join("comm")).ok()?.trim().into()))?;
    Some(Process { pid, name, exe })
}

/// Процесс закончился и ждёт, пока его заметит родитель: файлы он уже не держит.
/// Имя в скобках может содержать что угодно, поэтому состояние ищется после последней.
fn finished(stat: &[u8]) -> bool {
    let after = stat.iter().rposition(|b| *b == b')').map_or(0, |i| i + 1);
    matches!(stat[after..].trim_ascii_start().first(), Some(b'Z' | b'X'))
}

/// Имя из пути Linux или Windows.
fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).into()
}

fn is_exe(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".exe")
}

fn mapped_exes(maps: &[u8]) -> Vec<PathBuf> {
    maps.split(|b| *b == b'\n')
        .filter_map(|line| {
            // Перед путём только числа, права и устройство: косой черты там нет.
            let path = &line[line.iter().position(|b| *b == b'/')?..];
            let path = path.strip_suffix(b" (deleted)").unwrap_or(path);
            is_exe(&String::from_utf8_lossy(path)).then(|| PathBuf::from(OsStr::from_bytes(path)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_processes_are_told_by_their_state() {
        assert!(finished(b"7 (Wow.exe) Z 1 7 7"));
        assert!(!finished(b"7 (Wow.exe) S 1 7 7"));
        assert!(!finished(b"7 (a) Z b) R 1 7 7"));
        assert!(!finished(b""));
    }

    #[test]
    fn exe_paths_from_maps() {
        let maps = "00400000-00401000 r--p 00000000 08:01 42   /home/Игрок/My Games/Wow.exe\n\
                    7f0000000000-7f0000001000 r-xp 00000000 08:01 43   /usr/lib/wine/ntdll.so\n\
                    7f0000002000-7f0000003000 rw-p 00000000 00:00 0    [heap]\n\
                    7f0000004000-7f0000005000 r--p 00000000 08:01 44   /g/Play.EXE (deleted)\n";
        assert_eq!(
            mapped_exes(maps.as_bytes()),
            [
                PathBuf::from("/home/Игрок/My Games/Wow.exe"),
                PathBuf::from("/g/Play.EXE")
            ]
        );
        assert_eq!(file_name(r"Z:\g\Wow.exe"), "Wow.exe");
    }
}
