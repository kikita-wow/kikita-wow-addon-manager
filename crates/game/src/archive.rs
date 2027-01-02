//! Описание аддона и проверка сборки до записи на диск.
//! `safe_relative`, `toc_version` и проверки ZIP — из `kikita-wow-addon-manager/src/lib.rs`.

use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::client::{Client, LEGACY_ID};
use crate::error::{ArchiveError, Error};
use crate::preserve::Preserved;

/// Описание аддона из каталога.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AddonSpec {
    /// Единственная папка в корне архива и в папке аддонов.
    pub folder: String,
    pub toc: String,
    /// Клиенты сборки; запись без поля относится к прежнему клиенту.
    #[serde(default = "legacy_clients")]
    pub clients: Vec<String>,
    #[serde(default)]
    pub preserve: Vec<Preserved>,
}

fn legacy_clients() -> Vec<String> {
    vec![LEGACY_ID.into()]
}

impl AddonSpec {
    pub fn new(folder: &str, toc: &str) -> Self {
        Self {
            folder: folder.into(),
            toc: toc.into(),
            clients: legacy_clients(),
            preserve: Vec::new(),
        }
    }

    pub(crate) fn validate(&self) -> Result<(), Error> {
        let name = |s: &str| safe_component(s);
        let preserved = self.preserve.iter().all(|p| p.path.split('/').all(name));
        if name(&self.folder) && name(&self.toc) && preserved {
            Ok(())
        } else {
            Err(Error::BadSpec)
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub archive: u64,
    pub unpacked: u64,
    pub files: usize,
    /// Запас сверх размера распакованного при проверке свободного места.
    pub reserve: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            archive: 128 * 1024 * 1024,
            unpacked: 32 * 1024 * 1024,
            files: 2048,
            reserve: 1024 * 1024,
        }
    }
}

/// Одно имя без разделителей и подвохов Windows (проверяется на любой системе).
pub(crate) fn safe_component(name: &str) -> bool {
    // Windows отбрасывает пробелы перед точкой: `NUL .txt` — тоже устройство.
    let base = name.split('.').next().unwrap_or("").trim_end();
    let base = base.to_ascii_uppercase();
    let numbered = base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
        .is_some_and(|n| {
            let mut n = n.chars();
            matches!(n.next(), Some('0'..='9' | '¹' | '²' | '³')) && n.next().is_none()
        });
    !(name.is_empty()
        || name.len() > 255
        || name.ends_with(['.', ' '])
        || name.chars().any(|c| c < ' ' || "<>:\"/\\|?*".contains(c))
        || matches!(
            base.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        || numbered)
}

/// Вложенность папок в сборке.
const MAX_DEPTH: usize = 32;

/// Части пути внутри архива; первая обязана быть папкой аддона.
fn safe_relative<'a>(name: &'a str, folder: &str) -> Result<Vec<&'a str>, ArchiveError> {
    let parts: Vec<&str> = name.split('/').collect();
    if parts.len() > MAX_DEPTH || !parts.iter().all(|p| safe_component(p)) || parts[0] != folder {
        return Err(ArchiveError::Path(name.into()));
    }
    Ok(parts)
}

fn toc_field<'a>(text: &'a str, field: &str) -> Option<&'a str> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .find_map(|line| {
            let line = line.trim().strip_prefix("##")?.trim();
            let (key, value) = line.split_once(':')?;
            key.trim().eq_ignore_ascii_case(field).then(|| value.trim())
        })
}

pub fn toc_version(text: &str) -> Option<String> {
    toc_field(text, "Version").map(String::from)
}

pub(crate) fn toc_interfaces(text: &str) -> Vec<u32> {
    toc_field(text, "Interface")
        .into_iter()
        .flat_map(|v| v.split(','))
        .filter_map(|v| v.trim().parse().ok())
        .collect()
}

/// Обязательные зависимости: клиент понимает `RequiredDeps` и любой ключ на `Dep`.
pub(crate) fn toc_dependencies(text: &str) -> Vec<String> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|line| line.trim().strip_prefix("##")?.split_once(':'))
        .filter(|(key, _)| {
            let key = key.trim().to_ascii_lowercase();
            key == "requireddeps" || key.starts_with("dep")
        })
        .flat_map(|(_, value)| value.split(','))
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect()
}

/// Файлы, перечисленные в TOC (ссылки за пределы папки не считаются).
pub(crate) fn toc_files(text: &str) -> impl Iterator<Item = Vec<&str>> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.split(['\\', '/']).collect::<Vec<_>>())
        .filter(|parts| parts.iter().all(|p| safe_component(p)))
}

pub(crate) struct File {
    /// Части пути внутри папки аддона.
    pub path: Vec<String>,
    pub data: Vec<u8>,
}

/// Проверенная сборка, целиком в памяти.
pub(crate) struct Package {
    pub dirs: Vec<Vec<String>>,
    pub files: Vec<File>,
    pub size: u64,
}

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn read_package(
    archive: &Path,
    sha256: &str,
    version: &str,
    spec: &AddonSpec,
    client: &Client,
    limits: &Limits,
) -> Result<Package, Error> {
    if !spec.clients.iter().any(|c| c == client.id) {
        return Err(ArchiveError::Client {
            client: client.id.into(),
        }
        .into());
    }
    let io = |e: std::io::Error| Error::Io {
        path: archive.to_path_buf(),
        kind: e.kind(),
        code: e.raw_os_error(),
    };
    // Читаем один раз: проверенные байты и распакованные — одни и те же.
    let mut bytes = Vec::new();
    std::fs::File::open(archive)
        .map_err(io)?
        .take(limits.archive + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() as u64 > limits.archive {
        return Err(ArchiveError::TooLarge.into());
    }
    if !sha256_hex(&bytes).eq_ignore_ascii_case(sha256) {
        return Err(ArchiveError::Checksum.into());
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| ArchiveError::Broken)?;
    if zip.len() > limits.files {
        return Err(ArchiveError::TooManyFiles.into());
    }
    let mut package = Package {
        dirs: Vec::new(),
        files: Vec::new(),
        size: 0,
    };
    // Путь в нижнем регистре → (как записан, папка ли).
    let mut names: HashMap<String, (String, bool)> = HashMap::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|_| ArchiveError::Broken)?;
        let name = entry.name().to_string();
        let parts = safe_relative(name.strip_suffix('/').unwrap_or(&name), &spec.folder)?;
        // `Lib/a` и `lib/b` в Windows — одна папка, в Linux — две.
        for n in 1..=parts.len() {
            let path = parts[..n].join("/");
            let dir = n < parts.len() || entry.is_dir();
            if let Some(old) = names.insert(path.to_lowercase(), (path.clone(), dir))
                && (!dir || old != (path, dir))
            {
                return Err(ArchiveError::Duplicate(name).into());
            }
        }
        let kind = entry.unix_mode().map_or(0, |m| m & 0o170000);
        if entry.is_symlink() || !matches!(kind, 0 | 0o100000 | 0o040000) {
            return Err(ArchiveError::Link(name).into());
        }
        let path: Vec<String> = parts[1..].iter().map(|p| p.to_string()).collect();
        if entry.is_dir() {
            package.dirs.push(path);
            continue;
        }
        if path.is_empty() {
            return Err(ArchiveError::Path(name).into());
        }
        let declared = entry.size();
        package.size = package.size.saturating_add(declared);
        if package.size > limits.unpacked {
            return Err(ArchiveError::TooLarge.into());
        }
        let mut data = Vec::new();
        entry
            .by_ref()
            .take(declared + 1)
            .read_to_end(&mut data)
            .map_err(|_| ArchiveError::Broken)?;
        if data.len() as u64 != declared {
            return Err(ArchiveError::Broken.into());
        }
        package.files.push(File { path, data });
    }
    check_toc(&package, spec, version, client)?;
    Ok(package)
}

fn check_toc(
    package: &Package,
    spec: &AddonSpec,
    version: &str,
    client: &Client,
) -> Result<(), ArchiveError> {
    let lower: HashSet<String> = package
        .files
        .iter()
        .map(|f| f.path.join("/").to_lowercase())
        .collect();
    let toc = package
        .files
        .iter()
        .find(|f| f.path.len() == 1 && f.path[0] == spec.toc)
        .ok_or(ArchiveError::MissingToc)?;
    let toc = String::from_utf8_lossy(&toc.data);
    let found = toc_version(&toc);
    if found.as_deref() != Some(version) {
        return Err(ArchiveError::Version {
            expected: version.into(),
            found,
        });
    }
    let interfaces = toc_interfaces(&toc);
    if !interfaces.iter().any(|i| client.interfaces.contains(i)) {
        return Err(ArchiveError::Interface { found: interfaces });
    }
    for file in toc_files(&toc) {
        let file = file.join("/");
        if !lower.contains(&file.to_lowercase()) {
            return Err(ArchiveError::MissingFile(file));
        }
    }
    Ok(())
}
