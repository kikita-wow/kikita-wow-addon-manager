//! Перенос настроек и моделей из прежних программ: только копирование, повтор безвреден.

use std::fs;
use std::io;
use std::path::Path;

use crate::Model;

const SETTINGS: &str = "config.json";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Migrated {
    pub settings: bool,
    pub models: usize,
}

/// `sources` — по убыванию важности. Готовое в `home` не заменяется.
/// Модели лежат в `<source>/models/<набор>`, у самых старых версий — в `<source>/model`.
pub fn migrate(
    sources: &[impl AsRef<Path>],
    home: &Path,
    models: &[Model],
) -> io::Result<Migrated> {
    let mut done = Migrated::default();
    let own = home.canonicalize().ok();
    for source in sources.iter().map(AsRef::as_ref) {
        if !source.is_dir() || (own.is_some() && source.canonicalize().ok() == own) {
            continue;
        }
        let (from, to) = (source.join(SETTINGS), home.join(SETTINGS));
        if !to.exists() && is_voice_settings(&from) {
            fs::create_dir_all(home)?;
            let partial = home.join("config.migrating");
            // Оставшаяся ссылка увела бы запись в чужой файл.
            let _ = fs::remove_file(&partial);
            fs::copy(&from, &partial)?;
            fs::rename(&partial, &to)?;
            done.settings = true;
        }
        for model in models {
            let root = home.join("models");
            let target = model.directory(&root);
            if model.intact(&target) {
                continue;
            }
            let found = [
                model.directory(&source.join("models")),
                source.join("model"),
            ]
            .into_iter()
            .find(|d| model.intact(d));
            if let Some(found) = found {
                copy_model(model, &found, &root, &target)?;
                done.models += 1;
            }
        }
    }
    Ok(done)
}

/// Чужой `config.json` рядом с программой не принимается.
fn is_voice_settings(path: &Path) -> bool {
    fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .is_some_and(|v| v["lang"].is_string() && v["key"].is_string())
}

fn copy_model(model: &Model, from: &Path, root: &Path, target: &Path) -> io::Result<()> {
    let staging = target.with_extension("migrating");
    fs::create_dir_all(root)?;
    // Папка моделей, подменённая ссылкой, может вести в прежнюю программу: её не трогаем.
    let parent = root.parent().unwrap_or(root).canonicalize()?;
    if root.canonicalize()?.parent() != Some(parent.as_path()) {
        return Err(io::Error::other("папка моделей — ссылка наружу"));
    }
    clear(&staging)?;
    let copied = (|| {
        fs::create_dir(&staging)?;
        for file in &model.files {
            fs::copy(from.join(&file.name), staging.join(&file.name))?;
        }
        if !model.intact(&staging) {
            return Err(io::Error::other("копия модели повреждена"));
        }
        clear(target)?;
        fs::rename(&staging, target)
    })();
    if copied.is_err() {
        // Недописанная копия не занимает место.
        let _ = clear(&staging);
    }
    copied
}

/// Ссылка удаляется сама, без содержимого того, на что указывает.
fn clear(dir: &Path) -> io::Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(_) => fs::remove_dir_all(dir),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}
