use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
pub type Res<T> = Result<T, String>;
mod bundled;
const MAX_DOWNLOAD: u64 = 128 * 1024 * 1024;
const MAX_UNPACKED: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Addon {
    pub name: String,
    pub repo: String,
    pub folder: String,
    pub toc: String,
    pub kind: String,
    pub asset: String,
}
#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub url: String,
    pub digest: String,
    pub bundled: Option<&'static [u8]>,
}
#[derive(Clone, Debug)]
pub struct Row {
    pub addon: Addon,
    pub installed: Option<String>,
    pub release: Option<Release>,
    pub error: Option<String>,
    pub network_note: Option<String>,
}
pub fn catalog() -> Vec<Addon> {
    serde_json::from_str(include_str!("../addons.json")).expect("catalog")
}
pub fn version(text: &str) -> Option<Vec<u32>> {
    let text = text.trim().trim_start_matches('v');
    let parts: Option<Vec<_>> = text.split('.').map(|p| p.parse::<u32>().ok()).collect();
    parts.filter(|p| p.len() == 3)
}
pub fn toc_version(text: &str) -> Option<String> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .find_map(|line| {
            let line = line.trim().strip_prefix("##")?.trim();
            let (key, value) = line.split_once(':')?;
            (key.trim().eq_ignore_ascii_case("Version")).then(|| value.trim().to_string())
        })
}
pub fn installed(game: &Path, addon: &Addon) -> Option<String> {
    let folder = game.join("Interface/AddOns").join(&addon.folder);
    if !folder.exists() {
        return None;
    }
    Some(
        fs::read_to_string(folder.join(&addon.toc))
            .ok()
            .and_then(|text| toc_version(&text))
            .unwrap_or_else(|| "неизвестна".into()),
    )
}
impl Row {
    pub fn available(&self) -> bool {
        self.release
            .as_ref()
            .is_some_and(|r| match self.installed.as_deref() {
                None => true,
                Some(old) => match (version(old), version(&r.version)) {
                    (Some(a), Some(b)) => b > a,
                    _ => false,
                },
            })
    }
    pub fn status(&self) -> String {
        if let Some(e) = &self.error {
            return e.clone();
        }
        let state = match (&self.installed, &self.release) {
            (Some(old), Some(r)) if self.available() => {
                format!("Установлена {old} → доступна {}", r.version)
            }
            (Some(old), Some(_)) if version(old).is_none() => {
                "Версия неизвестна: переустановите аддон вручную".into()
            }
            (Some(old), Some(_)) if self.network_note.is_some() => {
                format!("Установлена {old} · проверка новых релизов не удалась")
            }
            (Some(old), Some(_)) => format!("Установлена {old} · обновлений нет"),
            (None, Some(r)) => format!("Не установлен · доступна {}", r.version),
            _ => "Релиз пока не опубликован".into(),
        };
        if self.release.as_ref().is_some_and(|r| r.bundled.is_some()) {
            format!(
                "{state} · встроенная сборка{}",
                self.network_note
                    .as_ref()
                    .map(|note| format!("; {note}"))
                    .unwrap_or_default()
            )
        } else {
            state
        }
    }
}
fn agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(90)))
        .timeout_connect(Some(Duration::from_secs(15)))
        .user_agent("KikitaWoWAddons/0.1.0")
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}
pub fn latest(addon: &Addon) -> Res<Release> {
    let mut response = agent()
        .get(format!(
            "https://api.github.com/repos/{}/releases?per_page=20",
            addon.repo
        ))
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| match e {
            ureq::Error::StatusCode(404) => "Репозиторий не найден или недоступен".to_string(),
            ureq::Error::StatusCode(403 | 429) => {
                "Лимит GitHub API. Повторите проверку позже".to_string()
            }
            _ => format!("Релиз недоступен: {e}"),
        })?;
    let mut text = String::new();
    response
        .body_mut()
        .as_reader()
        .take(2 * 1024 * 1024)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    let json: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    release_from_list(addon, &json)
}
fn release_from_list(addon: &Addon, json: &serde_json::Value) -> Res<Release> {
    // This beta manager intentionally includes published prereleases. Drafts
    // never participate, regardless of the token/account used for the request.
    let json = json
        .as_array()
        .ok_or("Неверный список релизов GitHub")?
        .iter()
        .filter(|r| r["draft"] == false)
        .filter_map(|r| version(r["tag_name"].as_str()?).map(|v| (v, r)))
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, r)| r)
        .ok_or("Опубликованных сборок пока нет")?;
    let tag = json["tag_name"].as_str().ok_or("В релизе нет версии")?;
    version(tag).ok_or("Неподдерживаемый номер версии релиза")?;
    let asset = json["assets"]
        .as_array()
        .ok_or("Нет файлов релиза")?
        .iter()
        .find(|a| a["name"] == addon.asset)
        .ok_or("В релизе нет установочного файла")?;
    let url = asset["browser_download_url"]
        .as_str()
        .ok_or("Нет ссылки на файл")?;
    if !url.starts_with(&format!(
        "https://github.com/{}/releases/download/",
        addon.repo
    )) {
        return Err("Неожиданный адрес файла релиза".into());
    }
    let digest = asset["digest"]
        .as_str()
        .and_then(|s| s.strip_prefix("sha256:"))
        .ok_or("В релизе нет SHA-256")?;
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Некорректная SHA-256".into());
    }
    Ok(Release {
        version: tag.trim_start_matches('v').into(),
        url: url.into(),
        digest: digest.to_ascii_lowercase(),
        bundled: None,
    })
}
pub fn local_rows(game: &Path) -> Vec<Row> {
    catalog()
        .into_iter()
        .map(|addon| Row {
            installed: installed(game, &addon),
            release: bundled::release(&addon.folder),
            addon,
            error: None,
            network_note: None,
        })
        .collect()
}
pub fn check(game: &Path) -> Vec<Row> {
    std::thread::scope(|scope| {
        let jobs: Vec<_> = local_rows(game)
            .into_iter()
            .map(|row| {
                let fallback = row.clone();
                (
                    fallback,
                    scope.spawn(move || {
                        let mut row = row;
                        match latest(&row.addon) {
                            Ok(release) => {
                                let prefer_local = row.release.as_ref().is_some_and(|local| {
                                    version(&local.version) > version(&release.version)
                                });
                                if !prefer_local {
                                    row.release = Some(release);
                                }
                            }
                            Err(error) => {
                                if row.release.is_none() {
                                    row.error = Some(error);
                                } else {
                                    row.network_note = Some(error);
                                }
                            }
                        }
                        row
                    }),
                )
            })
            .collect();
        jobs.into_iter()
            .map(|(mut fallback, job)| {
                job.join().unwrap_or_else(|_| {
                    fallback.network_note = Some("Не удалось завершить проверку".into());
                    fallback
                })
            })
            .collect()
    })
}
fn download(release: &Release, path: &Path, progress: &impl Fn(String)) -> Res<()> {
    if let Some(bytes) = release.bundled {
        if bytes.len() as u64 > MAX_DOWNLOAD {
            return Err("Встроенный файл слишком большой".into());
        }
        let digest: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if digest != release.digest {
            return Err("Контрольная сумма встроенного файла не совпала".into());
        }
        return fs::write(path, bytes).map_err(|e| e.to_string());
    }
    let mut response = agent()
        .get(&release.url)
        .call()
        .map_err(|e| e.to_string())?;
    if response
        .body()
        .content_length()
        .is_some_and(|n| n > MAX_DOWNLOAD)
    {
        return Err("Слишком большой файл".into());
    }
    let mut file = fs::File::create(path).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 65536];
    let mut size = 0;
    let mut reader = response.body_mut().as_reader();
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > MAX_DOWNLOAD {
            return Err("Слишком большой файл".into());
        }
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        hash.update(&buf[..n]);
        if size % (1024 * 1024) < 65536 {
            progress(format!("Загрузка: {} МБ", size / (1024 * 1024)));
        }
    }
    let digest: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if digest != release.digest {
        return Err("Контрольная сумма файла не совпала".into());
    }
    file.sync_all().map_err(|e| e.to_string())
}
fn safe_relative(name: &str, folder: &str) -> Res<PathBuf> {
    // Also reject Windows path tricks when tests run on other platforms.
    if name.contains(['\\', ':', '\0']) {
        return Err("Недопустимый путь в архиве".into());
    }
    let path = Path::new(name);
    if path
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("Недопустимый путь в архиве".into());
    }
    for part in path.iter() {
        let value = part.to_str().ok_or("Путь не в UTF-8")?;
        let base = value.split('.').next().unwrap_or("").to_ascii_uppercase();
        if value.ends_with(['.', ' '])
            || value.chars().any(|c| c < ' ' || "<>\"|?*".contains(c))
            || matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (base.len() == 4
                && (base.starts_with("COM") || base.starts_with("LPT"))
                && base.as_bytes()[3].is_ascii_digit())
        {
            return Err("Недопустимое имя Windows в архиве".into());
        }
    }
    if path
        .components()
        .next()
        .and_then(|c| c.as_os_str().to_str())
        != Some(folder)
    {
        return Err("В архиве другая папка аддона".into());
    }
    Ok(path.to_path_buf())
}
pub fn unpack(zip_path: &Path, stage: &Path, addon: &Addon, expected: &str) -> Res<PathBuf> {
    let file = fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    if zip.len() > 2048 {
        return Err("Слишком много файлов в архиве".into());
    }
    let mut size = 0u64;
    let mut names = std::collections::HashSet::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let relative = safe_relative(entry.name().trim_end_matches('/'), &addon.folder)?;
        if !names.insert(relative.to_string_lossy().to_ascii_lowercase()) {
            return Err("Повторяющийся путь в архиве".into());
        }
        if entry.is_symlink()
            || entry.unix_mode().is_some_and(|m| {
                m & 0o170000 != 0 && m & 0o170000 != 0o100000 && m & 0o170000 != 0o040000
            })
        {
            return Err("Ссылки в архиве запрещены".into());
        }
        size = size.checked_add(entry.size()).ok_or("Размер архива")?;
        if size > MAX_UNPACKED {
            return Err("Аддон слишком большой".into());
        }
        let out = stage.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        fs::create_dir_all(out.parent().ok_or("Путь файла")?).map_err(|e| e.to_string())?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&out)
            .map_err(|e| e.to_string())?;
        let written = std::io::copy(&mut entry.by_ref().take(MAX_UNPACKED + 1), &mut file)
            .map_err(|e| e.to_string())?;
        if written != entry.size() {
            return Err("Неверный размер файла в архиве".into());
        }
        file.sync_all().map_err(|e| e.to_string())?;
    }
    let folder = stage.join(&addon.folder);
    let toc = fs::read_to_string(folder.join(&addon.toc))
        .map_err(|_| "В архиве отсутствует TOC аддона")?;
    if toc_version(&toc).as_deref() != Some(expected) {
        return Err("Версия внутри архива не совпадает с релизом".into());
    }
    if !toc.lines().any(|line| line.trim() == "## Interface: 30300") {
        return Err("Аддон не для WoW 3.3.5a".into());
    }
    Ok(folder)
}
pub fn swap(staged: &Path, target: &Path, backup: &Path) -> Res<()> {
    let existed = target.exists();
    if existed {
        fs::rename(target, backup)
            .map_err(|e| format!("Не удалось сохранить прежний аддон: {e}"))?;
    }
    if let Err(e) = fs::rename(staged, target) {
        if existed {
            fs::rename(backup, target).map_err(|rollback| {
                format!(
                    "Ошибка установки: {e}. Откат: {rollback}. Копия сохранена в {}",
                    backup.display()
                )
            })?;
        }
        return Err(format!(
            "Не удалось установить аддон: {e}. Прежняя версия восстановлена."
        ));
    }
    Ok(())
}
fn has_link(path: &Path) -> bool {
    path.ancestors().any(|p| {
        fs::symlink_metadata(p).is_ok_and(|m| {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                m.file_attributes() & 0x400 != 0
            }
            #[cfg(not(windows))]
            {
                m.file_type().is_symlink()
            }
        })
    })
}
pub fn validate_game(game: &Path) -> Res<()> {
    if !game.join("Wow.exe").is_file() || !game.join("Data/common.MPQ").is_file() {
        return Err("Выберите папку WoW 3.3.5a с Wow.exe и Data/common.MPQ".into());
    }
    if has_link(game) {
        return Err("Выберите папку игры без ссылок и junction".into());
    }
    Ok(())
}
fn stamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}
fn copy_tree(from: &Path, to: &Path) -> Res<()> {
    if has_link(from) {
        return Err("Резервная копия: ссылки в папке запрещены".into());
    }
    fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for item in fs::read_dir(from).map_err(|e| e.to_string())? {
        let item = item.map_err(|e| e.to_string())?;
        let path = item.path();
        let dest = to.join(item.file_name());
        if has_link(&path) {
            return Err("Резервная копия: ссылки в папке запрещены".into());
        }
        if path.is_dir() {
            copy_tree(&path, &dest)?;
        } else {
            fs::copy(path, dest).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
pub fn install(game: &Path, row: &Row, progress: impl Fn(String)) -> Res<()> {
    validate_game(game)?;
    if game_running() {
        return Err("Закройте World of Warcraft перед установкой".into());
    }
    let release = row.release.as_ref().ok_or("Релиз недоступен")?;
    if !row.available() {
        return Err("Нет выбранного обновления или новой установки".into());
    }
    let interface = game.join("Interface");
    let addons = interface.join("AddOns");
    let target = addons.join(&row.addon.folder);
    if has_link(&target) || has_link(&addons) {
        return Err("Папка аддонов содержит ссылку или junction".into());
    }
    let id = format!("{}-{}", std::process::id(), stamp());
    let workspace = interface.join(format!(".kikita-stage-{id}"));
    fs::create_dir_all(&addons).map_err(|e| e.to_string())?;
    fs::create_dir(&workspace).map_err(|e| e.to_string())?;
    let result = (|| {
        let downloaded = workspace.join("download");
        progress(format!("Загрузка {}…", row.addon.name));
        download(release, &downloaded, &progress)?;
        if game_running() {
            return Err("Игра запущена: установка отложена. Закройте её и повторите.".into());
        }
        if installed(game, &row.addon) != row.installed {
            return Err("Аддон изменился после проверки. Обновите список.".into());
        }
        if row.addon.kind == "voice" {
            let backups = interface.join(".KikitaBackups");
            if has_link(&backups) {
                return Err("Папка резервных копий содержит ссылку".into());
            }
            let backup = backups.join(format!("VoiceInput-{id}"));
            fs::create_dir_all(&backup).map_err(|e| e.to_string())?;
            if target.exists() {
                copy_tree(&target, &backup.join("addon"))?;
            }
            if let Some(local) = std::env::var_os("LOCALAPPDATA") {
                let program = PathBuf::from(local).join("KikitaWoWVoice");
                for name in ["KikitaWoWVoice.exe", "config.json"] {
                    let source = program.join(name);
                    if source.is_file() {
                        if has_link(&source) {
                            return Err("Папка Voice содержит ссылку".into());
                        }
                        fs::create_dir_all(backup.join("program")).map_err(|e| e.to_string())?;
                        fs::copy(source, backup.join("program").join(name))
                            .map_err(|e| e.to_string())?;
                    }
                }
            }
            let exe = workspace.join("KikitaWoWVoice.exe");
            fs::rename(&downloaded, &exe).map_err(|e| e.to_string())?;
            progress("Устанавливаю Voice Input и модель распознавания…".into());
            let code = std::process::Command::new(&exe)
                .arg("--managed-install")
                .arg(game)
                .status()
                .map_err(|e| format!("Запуск установщика Voice Input: {e}"))?;
            if !code.success() {
                return Err(format!(
                    "Ошибка установки Voice Input. Резервная копия прежних файлов: {}",
                    backup.display()
                ));
            }
            if installed(game, &row.addon).as_deref() != Some(&release.version) {
                return Err("Voice не установлен в выбранную папку игры. Проверьте выбор папки в установщике Voice.".into());
            }
        } else {
            let staged = unpack(
                &downloaded,
                &workspace.join("unpacked"),
                &row.addon,
                &release.version,
            )?;
            let backups = interface.join(".KikitaBackups");
            if has_link(&backups) {
                return Err("Папка резервных копий содержит ссылку".into());
            }
            fs::create_dir_all(&backups).map_err(|e| e.to_string())?;
            let backup = backups.join(format!("{}-{id}", row.addon.folder));
            swap(&staged, &target, &backup)?;
            if backup.exists() {
                progress(format!("Резервная копия: {}", backup.display()));
            }
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&workspace);
    result
}
#[cfg(windows)]
pub fn game_running() -> bool {
    use windows::Win32::{Foundation::CloseHandle, System::Diagnostics::ToolHelp::*};
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return true;
        };
        let mut p = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut active = false;
        if Process32FirstW(snapshot, &mut p).is_ok() {
            loop {
                let end = p
                    .szExeFile
                    .iter()
                    .position(|c| *c == 0)
                    .unwrap_or(p.szExeFile.len());
                if String::from_utf16_lossy(&p.szExeFile[..end]).eq_ignore_ascii_case("Wow.exe") {
                    active = true;
                    break;
                }
                if Process32NextW(snapshot, &mut p).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
        active
    }
}
#[cfg(not(windows))]
pub fn game_running() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn beta_releases_are_found_and_drafts_ignored() {
        let addon = catalog().remove(1);
        let make = |tag: &str, draft: bool, beta: bool| {
            serde_json::json!({
                "tag_name":tag,"draft":draft,"prerelease":beta,
                "assets":[{"name":addon.asset,"digest":format!("sha256:{}","a".repeat(64)),
                    "browser_download_url":format!("https://github.com/{}/releases/download/{}/{}",addon.repo,tag,addon.asset)}]
            })
        };
        let list = serde_json::json!([
            make("v9.0.0", true, true),
            make("v0.1.0", false, true),
            make("v0.0.9", false, false)
        ]);
        assert_eq!(release_from_list(&addon, &list).unwrap().version, "0.1.0");
        assert!(release_from_list(&addon, &serde_json::json!([])).is_err());
        let invalid = serde_json::json!([make("v0.1.0", true, true)]);
        assert!(release_from_list(&addon, &invalid).is_err());
    }
    fn temp() -> PathBuf {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "kikita-test-{}-{}-{}",
            std::process::id(),
            stamp(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        p
    }
    #[test]
    fn versions() {
        assert!(version("0.10.0") > version("0.9.9"));
        assert!(version("1.2.3-beta").is_none());
        assert_eq!(
            toc_version("\u{feff}## Version: 1.2.3\r\n"),
            Some("1.2.3".into())
        );
    }
    #[test]
    fn paths() {
        for name in [
            "../bad",
            "A/../../bad",
            "A/C:/file",
            "A\\bad",
            "/A/file",
            "A/NUL.txt",
            "A/a.",
            "A/a ",
            "B/file",
            "A/COM1.log",
        ] {
            assert!(safe_relative(name, "A").is_err(), "{name}");
        }
        assert!(safe_relative("A/Core.lua", "A").is_ok());
    }
    #[test]
    fn rollback() {
        let p = temp();
        let target = p.join("old");
        let backup = p.join("backup");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep"), "old").unwrap();
        assert!(swap(&p.join("absent"), &target, &backup).is_err());
        assert_eq!(fs::read_to_string(target.join("keep")).unwrap(), "old");
        assert!(!backup.exists());
        let _ = fs::remove_dir_all(p);
    }
    #[test]
    fn archive_validation_and_swap() {
        let p = temp();
        let addon = catalog().remove(1);
        let archive = p.join("a.zip");
        let f = fs::File::create(&archive).unwrap();
        let mut w = zip::ZipWriter::new(f);
        let opt = zip::write::SimpleFileOptions::default();
        w.start_file(format!("{}/{}", addon.folder, addon.toc), opt)
            .unwrap();
        w.write_all(b"## Interface: 30300\n## Version: 1.2.0\nCore.lua\n")
            .unwrap();
        w.start_file(format!("{}/Core.lua", addon.folder), opt)
            .unwrap();
        w.write_all(b"print('hello')").unwrap();
        w.finish().unwrap();
        assert!(unpack(&archive, &p.join("wrong"), &addon, "1.1.0").is_err());
        let staged = unpack(&archive, &p.join("stage"), &addon, "1.2.0").unwrap();
        let target = p.join("installed");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("old"), b"old").unwrap();
        swap(&staged, &target, &p.join("backup")).unwrap();
        assert!(target.join("Core.lua").exists());
        assert!(p.join("backup/old").exists());
        let _ = fs::remove_dir_all(p);
    }
    #[test]
    fn hostile_archives() {
        let addon = catalog().remove(1);
        for (i, name) in [
            "../escape.lua",
            "kikita-wow-who-filter/../../escape.lua",
            "kikita-wow-who-filter/NUL",
            "another/Core.lua",
        ]
        .iter()
        .enumerate()
        {
            let p = temp();
            let archive = p.join(format!("bad{i}.zip"));
            let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"bad").unwrap();
            zip.finish().unwrap();
            assert!(unpack(&archive, &p.join("stage"), &addon, "1.2.0").is_err());
            assert!(!p.join("escape.lua").exists());
            let _ = fs::remove_dir_all(p);
        }
    }
    #[test]
    fn bundled_packages_install_and_preserve_settings() {
        let root = temp();
        for row in local_rows(&root) {
            let release = row
                .release
                .as_ref()
                .expect("each catalog item must have a bundled build");
            let downloaded = root.join(&row.addon.asset);
            download(release, &downloaded, &|_| {}).unwrap();
            if row.addon.kind == "voice" {
                assert!(release.bundled.unwrap().starts_with(b"MZ"));
                continue;
            }
            let staged = unpack(
                &downloaded,
                &root.join(format!("stage-{}", row.addon.folder)),
                &row.addon,
                &release.version,
            )
            .unwrap();
            let target = root.join("Interface/AddOns").join(&row.addon.folder);
            fs::create_dir_all(&target).unwrap();
            fs::write(target.join("old-file"), b"old").unwrap();
            fs::create_dir_all(root.join("WTF")).unwrap();
            fs::write(root.join("WTF/keep"), b"settings").unwrap();
            let backup = root.join(format!("backup-{}", row.addon.folder));
            swap(&staged, &target, &backup).unwrap();
            assert_eq!(
                installed(&root, &row.addon).as_deref(),
                Some(release.version.as_str())
            );
            assert_eq!(fs::read(backup.join("old-file")).unwrap(), b"old");
            assert_eq!(fs::read(root.join("WTF/keep")).unwrap(), b"settings");
            assert!(
                target.join("SettingsIO.lua").is_file()
                    || target.join("Lib/SettingsIO.lua").is_file()
            );
        }
        let _ = fs::remove_dir_all(root);
    }
}
