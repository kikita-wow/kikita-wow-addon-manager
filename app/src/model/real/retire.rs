//! Прежние папки аддона (`AddonInfo::previous`): игра загрузила бы их вместе с
//! новой. Они уезжают в копии рядом с копиями ядра, с той же пометкой, поэтому
//! удаление всех следов убирает и их.

use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use super::*;

/// Прежние папки этого аддона, лежащие в игре.
pub(super) fn old(client: &Client, game: &Path, id: &str) -> Vec<PathBuf> {
    let Some(info) = ADDONS.iter().find(|a| a.id == id) else {
        return Vec::new();
    };
    let addons = client
        .addons
        .iter()
        .fold(game.to_path_buf(), |p, s| p.join(s));
    fs::read_dir(addons)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            /* без TOC игра папку не загружает; ссылки не трогаем */
            info.previous.iter().any(|p| p.eq_ignore_ascii_case(&name))
                && e.file_type().is_ok_and(|t| t.is_dir())
                && fs::read_dir(e.path()).is_ok_and(|files| {
                    files.flatten().any(|f| {
                        let file = f.file_name().to_string_lossy().into_owned();
                        file.eq_ignore_ascii_case(&format!("{name}.toc"))
                    })
                })
        })
        .map(|e| e.path())
        .collect()
}

/// Перенести в `Interface/.kikita/backups/<папка>/<номер>/<папка>`.
pub(super) fn retire(client: &Client, game: &Path, id: &str) -> io::Result<()> {
    for path in old(client, game, id) {
        let (Some(name), Some(interface)) = (
            path.file_name().and_then(|n| n.to_str()),
            path.parent().and_then(Path::parent),
        ) else {
            continue;
        };
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros();
        let tx = format!("{stamp:020}-{:010}-000000", std::process::id());
        let work = interface.join(".kikita");
        let copy = work.join("backups").join(name).join(&tx);
        let linked = [
            &work,
            &work.join("backups"),
            &work.join("backups").join(name),
        ]
        .iter()
        .any(|p| fs::symlink_metadata(p).is_ok_and(|m| !m.is_dir()));
        if linked {
            return Err(io::Error::other("ссылка на пути копии"));
        }
        fs::create_dir_all(&copy)?;
        /* пометка ядра: по ней копию узнают очистка и удаление */
        let marker = json!({ "created_by": "kikita-game", "format": 1, "id": tx, "folder": name });
        FsOps::default().write_atomic(&copy.join("backup.json"), marker.to_string().as_bytes())?;
        fs::rename(&path, copy.join(name))?;
    }
    Ok(())
}
