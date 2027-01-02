//! Профили в папке данных программы: отдельный файл на каждую игру.
//! Пароля здесь нет: только личность и отметки разрешения.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use kikita_game::platform::{canonical, path_key};
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::client::has_link;
use crate::consent::{Preferences, account_name_valid};
use crate::error::{ErrorCode as E, Res};
use crate::identity::CredentialKey;
use crate::secret::Vault;

const VERSION: u32 = 1;
const MAX_FILE: u64 = 1024 * 1024;
const FOLDER: &str = "login";
const IMPORTED: &str = "imported.json";
/// Где программа 0.4.2 держала профили относительно папки своего EXE.
const LEGACY: [&str; 2] = ["KikitaWoWModules", "advanced-login-profiles.json"];

fn legacy_client() -> String {
    kikita_game::LEGACY_ID.into()
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Profile {
    pub game: PathBuf,
    #[serde(default = "legacy_client")]
    pub client: String,
    /// Имя EXE; пусто только в записях 0.4.2.
    #[serde(default)]
    pub exe: String,
    pub wtf_account: String,
    pub server: String,
    pub account: String,
    /// Прежние версии хранили здесь калибровку экрана; больше не нужна.
    #[serde(default, skip_serializing)]
    pub calibration: Option<IgnoredAny>,
    pub password_saved: bool,
    /// Сервер отказал этому паролю; до нового сохранения он не отправляется.
    #[serde(default)]
    pub password_rejected: bool,
    #[serde(default)]
    pub credential_pending: bool,
    #[serde(default)]
    pub consent_epoch: u64,
    #[serde(default)]
    pub last_preferences: Option<Preferences>,
}

impl Profile {
    /// Личность для имени записи хранилища; игры на диске может уже не быть.
    pub fn stored_key(&self) -> Res<CredentialKey> {
        CredentialKey::stored(&self.game, &self.exe, &self.server, &self.account)
    }
}

/// A stale file or a revoked consent can never authorize a stored credential.
pub(crate) fn validate_preferences(p: &Profile, current: Preferences) -> Res<()> {
    if p.credential_pending
        || !p.password_saved
        || !current.remember
        || current.forget_revision != p.consent_epoch
    {
        return Err(E::ConsentStale);
    }
    if p.last_preferences.is_some_and(|old| outdated(old, current)) {
        return Err(E::ConsentStale);
    }
    Ok(())
}

pub(crate) fn outdated(previous: Preferences, current: Preferences) -> bool {
    current.revision < previous.revision
        || (current.revision == previous.revision && current != previous)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u32,
    profile: Profile,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Legacy {
    version: u32,
    profiles: Vec<Profile>,
}

/// Путь без `\\?\`, как его даёт `canonical`, но без обращения к диску.
fn plain_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{share}"));
    }
    text.strip_prefix(r"\\?\")
        .map_or_else(|| path.to_path_buf(), PathBuf::from)
}

/// Постоянный ID папки игры.
fn game_id(game: &Path) -> String {
    let path = canonical(game).unwrap_or_else(|_| plain_path(game));
    let hash = Sha256::digest(path_key(&path).as_bytes());
    hash.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

fn is_profile_name(name: &str) -> bool {
    name.strip_suffix(".json")
        .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Копии личности, копии повреждённых файлов и временные файлы.
fn is_side_name(name: &str) -> bool {
    if name.starts_with(".login-") && name.ends_with(".tmp") {
        return true;
    }
    name.split_once('.').is_some_and(|(id, kind)| {
        is_profile_name(&format!("{id}.json")) && (kind == "key" || kind.starts_with("damaged-"))
    })
}

fn read_limited(path: &Path) -> Res<Option<Vec<u8>>> {
    if has_link(path) {
        return Err(E::ProfileUnreadable);
    }
    match fs::metadata(path) {
        Ok(m) if m.len() > MAX_FILE => return Err(E::ProfileUnreadable),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(E::ProfileUnreadable),
    }
    fs::read(path).map(Some).map_err(|_| E::ProfileUnreadable)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Res<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().ok_or(E::ProfileWriteFailed)?;
    if has_link(path) {
        return Err(E::ProfileWriteFailed);
    }
    fs::create_dir_all(parent).map_err(|_| E::ProfileWriteFailed)?;
    let tmp = parent.join(format!(
        ".login-{}-{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let written = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&tmp, path));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
        return Err(E::ProfileWriteFailed);
    }
    Ok(())
}

#[derive(Clone)]
pub(crate) struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            dir: data_dir.join(FOLDER),
        }
    }

    pub fn path(&self, game: &Path) -> PathBuf {
        self.dir.join(format!("{}.json", game_id(game)))
    }

    /// Копия личности (без калибровки): по ней находится пароль, если профиль повреждён.
    fn identity_path(&self, game: &Path) -> PathBuf {
        self.path(game).with_extension("key")
    }

    pub fn load(&self, game: &Path) -> Res<Option<Profile>> {
        self.read(&self.path(game))
    }

    /// `ProfileDamaged` — файл прочитан, но профиля в нём нет.
    pub fn read(&self, path: &Path) -> Res<Option<Profile>> {
        if !has_link(path) && fs::metadata(path).is_ok_and(|m| m.len() > MAX_FILE) {
            return Err(E::ProfileDamaged);
        }
        let Some(bytes) = read_limited(path)? else {
            return Ok(None);
        };
        let file: File = serde_json::from_slice(&bytes).map_err(|_| E::ProfileDamaged)?;
        // Неизвестный клиент или негодное имя папки аккаунта сломали бы `Refresh`
        // для всех игр: такой файл тоже повреждён.
        if file.version != VERSION
            || file.profile.stored_key().is_err()
            || kikita_game::client::by_id(&file.profile.client).is_none()
            || !account_name_valid(&file.profile.wtf_account)
        {
            return Err(E::ProfileDamaged);
        }
        Ok(Some(file.profile))
    }

    /// Копия личности по пути файла профиля; негодная копия — как отсутствующая.
    pub fn identity_beside(&self, profile_file: &Path) -> Option<Profile> {
        self.read(&profile_file.with_extension("key"))
            .ok()
            .flatten()
    }

    pub fn identity(&self, game: &Path) -> Option<Profile> {
        self.identity_beside(&self.path(game))
    }

    pub fn save_identity(&self, profile: &Profile) -> Res<()> {
        let mut profile = profile.clone();
        profile.calibration = None;
        Self::write(&self.identity_path(&profile.game), profile)
    }

    pub fn save(&self, profile: &Profile) -> Res<()> {
        self.save_identity(profile)?;
        Self::write(&self.path(&profile.game), profile.clone())
    }

    fn write(path: &Path, profile: Profile) -> Res<()> {
        let bytes = serde_json::to_vec_pretty(&File {
            version: VERSION,
            profile,
        })
        .map_err(|_| E::ProfileWriteFailed)?;
        write_atomic(path, &bytes)
    }

    /// Копирует повреждённый файл рядом (`<id>.damaged-N`); прежние копии не трогает.
    pub fn keep_damaged(&self, game: &Path) -> Res<()> {
        let path = self.path(game);
        if has_link(&path) {
            return Err(E::ProfileUnreadable);
        }
        let bytes = fs::read(&path).map_err(|_| E::ProfileUnreadable)?;
        for n in 1..=1000 {
            let copy = path.with_extension(format!("damaged-{n}"));
            match fs::read(&copy) {
                Ok(old) if old == bytes => return Ok(()),
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return write_atomic(&copy, &bytes);
                }
                Err(_) => return Err(E::ProfileWriteFailed),
            }
        }
        Err(E::ProfileWriteFailed)
    }

    /// Файлы профилей этой папки данных.
    pub fn files(&self) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter(|e| is_profile_name(&e.file_name().to_string_lossy()))
            .map(|e| e.path())
            .collect()
    }

    pub fn all(&self) -> Vec<Res<Profile>> {
        self.files()
            .iter()
            .filter_map(|p| self.read(p).transpose())
            .collect()
    }

    /// Свои файлы для полного удаления.
    pub fn own_files(&self) -> Vec<PathBuf> {
        let mut files = self.files();
        let imported = self.dir.join(IMPORTED);
        if imported.is_file() {
            files.push(imported);
        }
        if let Ok(entries) = fs::read_dir(&self.dir) {
            files.extend(entries.flatten().map(|e| e.path()).filter(|p| {
                p.file_name()
                    .is_some_and(|n| is_side_name(&n.to_string_lossy()))
            }));
        }
        files
    }

    pub fn folder(&self) -> &Path {
        &self.dir
    }

    fn imported(&self) -> Res<Vec<String>> {
        match read_limited(&self.dir.join(IMPORTED))? {
            Some(bytes) => serde_json::from_slice(&bytes).map_err(|_| E::ProfileUnreadable),
            None => Ok(Vec::new()),
        }
    }

    fn mark(&self, ids: &mut Vec<String>, id: String) -> Res<()> {
        if !ids.contains(&id) {
            ids.push(id);
            let bytes = serde_json::to_vec(ids).map_err(|_| E::ProfileWriteFailed)?;
            write_atomic(&self.dir.join(IMPORTED), &bytes)?;
        }
        Ok(())
    }

    /// Убирает файл профиля. Отметка не даёт переносу вернуть удалённое.
    pub fn remove(&self, game: &Path) -> Res<()> {
        // Нечитаемые отметки не мешают удалить: перенос с ними и так ничего не вернёт.
        if let Ok(mut ids) = self.imported() {
            self.mark(&mut ids, game_id(game))?;
        }
        for path in [self.identity_path(game), self.path(game)] {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(E::ProfileWriteFailed),
            }
        }
        Ok(())
    }

    pub fn legacy_file(program_dir: &Path) -> PathBuf {
        program_dir.join(LEGACY[0]).join(LEGACY[1])
    }

    /// Копирует профили 0.4.2; старый файл не меняется, повтор ничего не делает.
    /// Негодный профиль не мешает остальным: его ошибка возвращается в конце.
    pub fn import_legacy(&self, program_dir: &Path) -> Res<usize> {
        let Some(bytes) = read_limited(&Self::legacy_file(program_dir))? else {
            return Ok(0);
        };
        let old: Legacy = serde_json::from_slice(&bytes).map_err(|_| E::ProfileUnreadable)?;
        if old.version != 1 || old.profiles.len() > 100 {
            return Err(E::ProfileUnreadable);
        }
        let mut done = self.imported()?;
        let (mut count, mut error) = (0, None);
        for profile in old.profiles {
            match self.import_one(profile, &mut done) {
                Ok(copied) => count += usize::from(copied),
                Err(e) => error = error.or(Some(e)),
            }
        }
        error.map_or(Ok(count), Err)
    }

    fn import_one(&self, mut profile: Profile, done: &mut Vec<String>) -> Res<bool> {
        let id = game_id(&profile.game);
        if done.contains(&id) {
            return Ok(false);
        }
        let copy = self.load(&profile.game)?.is_none();
        if copy {
            if profile.exe.is_empty() {
                let client =
                    kikita_game::client::by_id(&profile.client).ok_or(E::UnsupportedClient)?;
                profile.exe = client.fallback_exe.into();
            }
            profile.stored_key()?;
            self.save(&profile)?;
        }
        self.mark(done, id)?;
        Ok(copy)
    }
}

/// Persist the disabled state before touching the vault. A failed deletion stays
/// pending on disk and is retried without ever authorizing the old password.
pub(crate) fn reconcile(
    profile: &mut Profile,
    read: impl Fn(&Profile) -> Res<Option<Preferences>>,
    vault: &dyn Vault,
    persist: impl Fn(&Profile) -> Res<()>,
) -> Res<()> {
    if !profile.credential_pending {
        let Some(current) = read(profile)? else {
            return Ok(());
        };
        if profile
            .last_preferences
            .is_some_and(|old| outdated(old, current))
        {
            return Err(E::ConsentStale);
        }
        let revoked = !current.remember || current.forget_revision != profile.consent_epoch;
        if (revoked && profile.password_saved) || profile.last_preferences != Some(current) {
            let mut next = profile.clone();
            if revoked && profile.password_saved {
                next.password_saved = false;
                next.credential_pending = true;
            }
            next.last_preferences = Some(current);
            persist(&next)?;
            *profile = next;
        }
    }
    if profile.credential_pending {
        vault.delete(&profile.stored_key()?.target())?;
        let mut next = profile.clone();
        next.credential_pending = false;
        persist(&next)?;
        *profile = next;
    }
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn saved_path_keeps_its_id_while_the_drive_is_offline() {
        for (saved, chosen) in [
            (r"\\?\UNC\server\share\WoW", r"\\server\share\WoW"),
            (r"\\?\D:\WoW", r"D:\WoW"),
        ] {
            assert_eq!(plain_path(Path::new(saved)), Path::new(chosen));
        }
    }
}
