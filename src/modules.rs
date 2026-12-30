//! Пакеты встроенных модулей. Код модулей связан с EXE, пакеты содержат данные.

use crate::{Addon, Release, Res, download, has_link, latest, module_bundle};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Manifest {
    pub format: String,
    pub format_version: u32,
    pub id: String,
    pub title: String,
    pub version: String,
    pub api_version: u32,
    pub implementation: String,
    pub resources: String,
}

pub const VOICE_ID: &str = "voice-input";

pub fn root() -> Res<PathBuf> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(exe
        .parent()
        .ok_or("Не найдена папка программы")?
        .join("KikitaWoWModules"))
}

pub fn voice_bundle() -> Release {
    Release {
        version: "0.3.0".into(),
        url: String::new(),
        digest: module_bundle::VOICE_DIGEST.into(),
        bundled: Some(module_bundle::VOICE_BYTES),
    }
}

pub fn voice_latest() -> Res<Release> {
    latest(&Addon {
        name: "Kikita WoW Voice Input".into(),
        repo: "kikita-wow/kikita-wow-voice-input".into(),
        folder: VOICE_ID.into(),
        toc: String::new(),
        kind: "module".into(),
        asset: "kikita-wow-voice-module.zip".into(),
    })
}

fn compatible(m: &Manifest) -> Res<()> {
    if m.format != "kikita-desktop-module"
        || m.format_version != 1
        || m.api_version != 1
        || m.id != VOICE_ID
        || m.title != "Kikita WoW Voice Input"
        || m.implementation != "0.3.0"
        || m.resources != "voice-en-ru-uk-v1"
        || crate::version(&m.version).is_none()
    {
        return Err("Пакет Voice несовместим с этой версией программы".into());
    }
    Ok(())
}

fn read_package(path: &Path, expected_version: &str) -> Res<Manifest> {
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    if zip.len() != 2 {
        return Err("Неверный состав пакета модуля".into());
    }
    let mut manifest = None;
    let mut license = false;
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).map_err(|e| e.to_string())?;
        if file.is_dir() || file.is_symlink() || file.size() > 64 * 1024 {
            return Err("Недопустимый файл в пакете модуля".into());
        }
        let name = file.name().to_string();
        let mut data = Vec::new();
        file.by_ref()
            .take(64 * 1024 + 1)
            .read_to_end(&mut data)
            .map_err(|e| e.to_string())?;
        if data.len() > 64 * 1024 {
            return Err("Слишком большой файл модуля".into());
        }
        match name.as_str() {
            "module.json" if manifest.is_none() => {
                manifest =
                    Some(serde_json::from_slice::<Manifest>(&data).map_err(|e| e.to_string())?)
            }
            "LICENSE" if !license => {
                license = true;
            }
            _ => return Err("Неизвестный или повторный файл модуля".into()),
        }
    }
    let manifest = manifest.ok_or("В пакете нет описания модуля")?;
    if !license || manifest.version != expected_version {
        return Err("Версия пакета модуля не совпала с релизом".into());
    }
    compatible(&manifest)?;
    Ok(manifest)
}

fn checked_directory(root: &Path) -> Res<PathBuf> {
    let dir = root.join(VOICE_ID);
    if has_link(&dir) {
        return Err("Папка модуля содержит ссылку или junction".into());
    }
    if dir.exists() {
        let entries = fs::read_dir(&dir).map_err(|e| e.to_string())?;
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            if entry.file_name() != "module.json"
                || has_link(&entry.path())
                || !entry.path().is_file()
            {
                return Err("В папке модуля есть неизвестные файлы. Изменения отменены.".into());
            }
        }
    }
    Ok(dir)
}

pub fn installed(root: &Path) -> Res<Option<Manifest>> {
    let file = checked_directory(root)?.join("module.json");
    if !file.exists() {
        return Ok(None);
    }
    if fs::metadata(&file).map_err(|e| e.to_string())?.len() > 64 * 1024 {
        return Err("Описание модуля слишком большое".into());
    }
    let m: Manifest = serde_json::from_slice(&fs::read(file).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    compatible(&m)?;
    Ok(Some(m))
}

/// Ресурсы устанавливаются до замены описания. При ошибке старый модуль остаётся.
pub fn install(
    root: &Path,
    release: &Release,
    provision: impl FnOnce() -> Res<()>,
    progress: impl Fn(String),
) -> Res<Manifest> {
    let target = checked_directory(root)?;
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    if has_link(root) {
        return Err("Недопустимая папка модулей".into());
    }
    let id = format!("{}-{}", std::process::id(), crate::stamp());
    let stage = root.join(format!(".stage-{id}"));
    let backup = root.join(format!(".backup-{id}"));
    fs::create_dir(&stage).map_err(|e| e.to_string())?;
    let result = (|| {
        let archive = stage.join("download.zip");
        download(release, &archive, &progress)?;
        let manifest = read_package(&archive, &release.version)?;
        fs::remove_file(&archive).map_err(|e| e.to_string())?;
        provision()?;
        fs::write(
            stage.join("module.json"),
            serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        checked_directory(root)?;
        let existed = target.exists();
        if existed {
            fs::rename(&target, &backup).map_err(|e| e.to_string())?;
        }
        if let Err(e) = fs::rename(&stage, &target) {
            if existed {
                fs::rename(&backup, &target).map_err(|r| {
                    format!(
                        "Ошибка установки {e}; откат {r}; копия {}",
                        backup.display()
                    )
                })?;
            }
            return Err(e.to_string());
        }
        if existed {
            let _ = fs::remove_file(backup.join("module.json"));
            let _ = fs::remove_dir(&backup);
        }
        Ok(manifest)
    })();
    if stage.exists() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}

/// Настройки и модель разделяются с прежним Voice и остаются на месте.
pub fn remove(root: &Path) -> Res<()> {
    let dir = checked_directory(root)?;
    if !dir.exists() {
        return Ok(());
    }
    let marker = dir.join("module.json");
    if marker.exists() {
        fs::remove_file(marker).map_err(|e| e.to_string())?;
    }
    fs::remove_dir(dir).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn temp() -> PathBuf {
        std::env::temp_dir().join(format!(
            "kikita-modules-test-{}-{}",
            std::process::id(),
            crate::stamp()
        ))
    }
    #[test]
    fn install_update_remove_and_failed_provision() {
        let root = temp();
        let release = voice_bundle();
        assert!(installed(&root).unwrap().is_none());
        assert!(install(&root, &release, || Err("test".into()), |_| {}).is_err());
        assert!(installed(&root).unwrap().is_none());
        let first = install(&root, &release, || Ok(()), |_| {}).unwrap();
        assert_eq!(installed(&root).unwrap(), Some(first.clone()));
        assert!(install(&root, &release, || Err("test".into()), |_| {}).is_err());
        assert_eq!(installed(&root).unwrap(), Some(first));
        install(&root, &release, || Ok(()), |_| {}).unwrap();
        remove(&root).unwrap();
        assert!(installed(&root).unwrap().is_none());
        let _ = fs::remove_dir_all(root);
    }
}
