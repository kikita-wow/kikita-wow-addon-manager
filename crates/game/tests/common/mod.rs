//! Временные папки, подставная система и вымышленная игра.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use kikita_game::client::{RegistryHint, Version};
use kikita_game::platform::{Platform, PlatformError, PlatformResult, Process};
use kikita_game::{AddonSpec, CLIENTS, Check, Client, Installer, Preserved, Request, Retry};

pub struct Temp(pub PathBuf);

impl Temp {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "kikita-game-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(kikita_game::platform::canonical(&path).unwrap())
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Версия «EXE» — его содержимое вида `VER 3.3.5`.
pub struct Fake {
    pub processes: Mutex<PlatformResult<Vec<Process>>>,
    pub registry: Vec<PathBuf>,
    pub shortcuts: Vec<PathBuf>,
    pub drives: Vec<PathBuf>,
    pub free: Mutex<PlatformResult<u64>>,
    pub offline: Vec<PathBuf>,
}

impl Default for Fake {
    fn default() -> Self {
        Self {
            processes: Mutex::new(Ok(Vec::new())),
            registry: Vec::new(),
            shortcuts: Vec::new(),
            drives: Vec::new(),
            free: Mutex::new(Ok(u64::MAX)),
            offline: Vec::new(),
        }
    }
}

impl Fake {
    pub fn run(&self, name: &str, exe: Option<PathBuf>) {
        *self.processes.lock().unwrap() = Ok(vec![Process {
            pid: 7,
            name: name.into(),
            exe,
        }]);
    }
    pub fn close(&self) {
        *self.processes.lock().unwrap() = Ok(Vec::new());
    }
}

impl Platform for Fake {
    fn file_version(&self, exe: &Path) -> PlatformResult<Option<Version>> {
        let text = fs::read_to_string(exe).map_err(|_| PlatformError::Failed)?;
        Ok(text.strip_prefix("VER ").and_then(|v| {
            let mut n = v.trim().split('.').map(|p| p.parse().ok());
            Some((n.next()??, n.next()??, n.next()??))
        }))
    }
    fn processes(&self) -> PlatformResult<Vec<Process>> {
        self.processes.lock().unwrap().clone()
    }
    fn registry_paths(&self, _: &[RegistryHint]) -> PlatformResult<Vec<PathBuf>> {
        Ok(self.registry.clone())
    }
    fn shortcut_targets(&self) -> PlatformResult<Vec<PathBuf>> {
        Ok(self.shortcuts.clone())
    }
    fn fixed_drives(&self) -> PlatformResult<Vec<PathBuf>> {
        Ok(self.drives.clone())
    }
    fn skip_dirs(&self) -> &[&str] {
        &["windows"]
    }
    fn free_space(&self, _: &Path) -> PlatformResult<u64> {
        *self.free.lock().unwrap()
    }
    fn volume_present(&self, path: &Path) -> bool {
        !self.offline.iter().any(|o| path.starts_with(o))
    }
    fn user_data_dir(&self) -> PlatformResult<PathBuf> {
        Err(PlatformError::Unsupported)
    }
}

pub fn write(path: &Path, data: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

pub fn wotlk() -> Client {
    CLIENTS[0]
}

pub fn make_game_for(dir: &Path, client: &Client, exe: &str, version: &str) -> PathBuf {
    for marker in client.markers {
        write(
            &marker.iter().fold(dir.to_path_buf(), |p, s| p.join(s)),
            "x",
        );
    }
    write(&dir.join(exe), version);
    write(
        &client
            .settings
            .iter()
            .fold(dir.to_path_buf(), |p, s| p.join(s))
            .join("Account/me/SavedVariables/a.lua"),
        "settings",
    );
    dir.to_path_buf()
}

pub fn make_game(dir: &Path) -> PathBuf {
    make_game_for(dir, &wotlk(), "Wow.exe", "VER 3.3.5")
}

pub const FOLDER: &str = "KikitaTest";
pub const STATE: &str = "State = { stamp = 5 }";

pub fn spec() -> AddonSpec {
    AddonSpec {
        preserve: vec![Preserved {
            path: "State.lua".into(),
            check: Check::LuaTable {
                variable: "State".into(),
                fields: vec!["stamp".into()],
                max_len: 1024,
            },
        }],
        ..AddonSpec::new(FOLDER, "KikitaTest.toc")
    }
}

pub struct Package {
    pub path: PathBuf,
    pub sha: String,
    pub version: String,
}

pub fn zip_of(path: &Path, files: &[(&str, &[u8])]) -> String {
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    for (name, data) in files {
        zip.start_file(*name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
    sha_of(path)
}

pub fn sha_of(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(fs::read(path).unwrap())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn package_for(dir: &Path, client: &Client, version: &str) -> Package {
    let toc = format!(
        "## Interface: {}\n## Version: {version}\nCore.lua\nLib\\Util.lua\n",
        client.interfaces[0]
    );
    let core = format!("-- core {version}");
    let path = dir.join(format!("{}-{version}.zip", client.id));
    let sha = zip_of(
        &path,
        &[
            ("KikitaTest/KikitaTest.toc", toc.as_bytes()),
            ("KikitaTest/Core.lua", core.as_bytes()),
            ("KikitaTest/Lib/Util.lua", b"-- util"),
            ("KikitaTest/State.lua", b"State = nil"),
        ],
    );
    Package {
        path,
        sha,
        version: version.into(),
    }
}

pub fn package(dir: &Path, version: &str) -> Package {
    package_for(dir, &wotlk(), version)
}

pub fn request<'a>(game: &'a Path, addon: &'a AddonSpec, p: &'a Package) -> Request<'a> {
    Request {
        game,
        addon,
        archive: &p.path,
        sha256: &p.sha,
        version: &p.version,
    }
}

pub fn installer<'a>(client: &'a Client, platform: &'a Fake) -> Installer<'a> {
    let mut installer = Installer::new(client, platform);
    installer.retry = Retry {
        attempts: 3,
        delay: std::time::Duration::ZERO,
    };
    installer
}

pub fn no_cancel() -> AtomicBool {
    AtomicBool::new(false)
}

/// Все файлы папки: путь → содержимое. Отсутствующая папка — пусто.
pub fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                walk(root, &path, out);
            } else {
                let name = path.strip_prefix(root).unwrap();
                out.insert(
                    name.to_string_lossy().replace('\\', "/"),
                    fs::read(&path).unwrap(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// Ссылка на папку без особых прав: junction в Windows, symlink в остальных.
pub fn link_dir(link: &Path, target: &Path) {
    // `mklink` не понимает прямые слеши.
    let link: PathBuf = link.components().collect();
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
}
