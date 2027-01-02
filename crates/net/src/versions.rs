//! Единый каталог версий: один подписанный файл вместо запросов к API GitHub.
//!
//! Файл — конверт `{"format":1,"catalog":"<JSON строкой>","signatures":[{"key","signature"}]}`.
//! Подписываются байты строки `catalog`. Без открытого ключа каталог не читается вовсе,
//! поэтому получить [`Verified`], а значит и обновление программы, без ключа нельзя.

use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::{
    Cancel, Error,
    catalog::Addon,
    check::{self, Candidate, Outcome, Source, State},
    download::valid_sha256,
    http::{Client, Event, secs},
};

pub const ENVELOPE_FORMAT: u32 = 1;
pub const CATALOG_FORMAT: u32 = 1;
/// Настройки источников, с которыми выпускается программа.
pub const SHIPPED_SOURCES: &str = include_str!("../data/sources.json");
const MAX_FILE: usize = 4 * 1024 * 1024;
/// Отделяет подпись каталога от любых других подписей тем же ключом.
pub(crate) const DOMAIN: &[u8] = b"kikita-versions-v1\n";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogError {
    /// Не читается как конверт или каталог.
    Malformed {
        detail: String,
    },
    /// Формат новее, чем понимает эта программа.
    UnknownFormat {
        format: u64,
    },
    /// Нет подписи ни одним известным ключом.
    UnknownKey,
    BadSignature,
    /// Подсунут каталог не новее принятого.
    Stale {
        have: u64,
        got: u64,
    },
    /// Ключ в настройках записан неверно.
    BadKey,
    Net(Error),
    Disk(Error),
}

fn malformed(detail: impl ToString) -> CatalogError {
    CatalogError::Malformed {
        detail: detail.to_string(),
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let text = text.trim().as_bytes();
    if text.len() != N * 2 || !text.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut out = [0; N];
    for (byte, pair) in out.iter_mut().zip(text.chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

/// Короткое имя открытого ключа: по нему подпись находит свой ключ.
pub fn key_id(public: &[u8; 32]) -> String {
    use sha2::{Digest, Sha256};
    hex(&Sha256::digest(public)[..8])
}

/// Непустой набор открытых ключей (основной и запасные).
#[derive(Clone, Debug)]
pub struct TrustedKeys(Vec<(String, VerifyingKey)>);

impl TrustedKeys {
    /// `None` — ключ не настроен: каталог и самообновление выключены.
    pub fn parse<S: AsRef<str>>(keys: &[S]) -> Result<Option<Self>, CatalogError> {
        let keys = keys
            .iter()
            .map(|text| {
                let bytes = unhex::<32>(text.as_ref()).ok_or(CatalogError::BadKey)?;
                let key = VerifyingKey::from_bytes(&bytes).map_err(|_| CatalogError::BadKey)?;
                Ok((key_id(&bytes), key))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok((!keys.is_empty()).then_some(Self(keys)))
    }
}

/// Откуда брать обновления. Это данные: переключение без правки кода.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Settings {
    /// Адреса файла каталога: основной и зеркала. Обычная загрузка, не API.
    #[serde(default)]
    pub catalog: Vec<String>,
    #[serde(default)]
    pub keys: Vec<String>,
    /// Каталог с меньшим номером не принимается даже при первом запуске.
    #[serde(default)]
    pub min_serial: u64,
    /// Можно ли спрашивать API GitHub, когда годного каталога нет.
    #[serde(default = "yes")]
    pub api_fallback: bool,
    /// Репозиторий программы: туда ведёт «Сообщить об ошибке».
    #[serde(default)]
    pub repository: String,
    /// Почта для тех, у кого нет GitHub.
    #[serde(default)]
    pub contact: String,
    /// Страница автора на GitHub для нижней панели; пусто — ссылки нет.
    #[serde(default)]
    pub author: String,
    /// Страница для донатов; пусто — кнопки нет.
    #[serde(default)]
    pub support: String,
}

fn yes() -> bool {
    true
}

impl Settings {
    pub fn parse(text: &str) -> Result<Self, CatalogError> {
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(malformed)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Text {
    #[serde(default)]
    pub ru: String,
    #[serde(default)]
    pub en: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Program,
    Addon,
    Model,
    /// Вид из будущей версии программы; пропускается.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revoked {
    pub version: String,
    pub reason: Text,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Product {
    pub kind: Kind,
    /// Для аддона — имя папки, для модели — ID набора.
    pub id: String,
    pub version: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    /// Минимальная версия программы, которой это по силам.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_app: Option<String>,
    /// ID клиентов игры; пусто — не зависит от игры.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clients: Vec<String>,
    /// Только для программы: `windows-x86_64` и т. п.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub revoked: Vec<Revoked>,
    #[serde(default)]
    pub notes: Text,
}

impl Product {
    pub fn revocation(&self, version: &str) -> Option<&Text> {
        let wanted = number(version)?;
        self.revoked
            .iter()
            .find(|r| number(&r.version) == Some(wanted))
            .map(|r| &r.reason)
    }

    fn serves(&self, client: &str) -> bool {
        self.clients.is_empty() || self.clients.iter().any(|c| c == client)
    }
}

/// `1`, `1.2` или `1.2.3`, допускается `v`.
pub(crate) fn number(text: &str) -> Option<[u32; 3]> {
    let mut out = [0; 3];
    let mut parts = text.trim().trim_start_matches('v').split('.');
    for (slot, part) in out.iter_mut().zip(parts.by_ref()) {
        *slot = part.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    pub format: u32,
    /// Растёт с каждым выпуском. Только он решает, какой каталог новее.
    pub serial: u64,
    /// Секунды Unix, для показа: часы владельца могли врать.
    pub date: u64,
    pub products: Vec<Product>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Envelope {
    pub format: u32,
    pub catalog: String,
    pub signatures: Vec<Signed>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Signed {
    pub key: String,
    pub signature: String,
}

/// Каталог с проверенной подписью. Иначе как через [`verify`] не создаётся.
#[derive(Clone, Debug)]
pub struct Verified {
    catalog: Catalog,
    signed: String,
}

impl Verified {
    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub fn product(&self, kind: Kind, id: &str, client: &str) -> Option<&Product> {
        self.catalog
            .products
            .iter()
            .find(|p| p.kind == kind && p.id == id && p.serves(client))
    }

    /// Причина, по которой установленная версия отозвана.
    pub fn revocation(&self, kind: Kind, id: &str, version: &str) -> Option<&Text> {
        self.catalog
            .products
            .iter()
            .filter(|p| p.kind == kind && p.id == id)
            .find_map(|p| p.revocation(version))
    }
}

pub fn verify(keys: &TrustedKeys, bytes: &[u8]) -> Result<Verified, CatalogError> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(malformed)?;
    known_format(&value, ENVELOPE_FORMAT)?;
    let envelope: Envelope = serde_json::from_value(value).map_err(malformed)?;
    let message = [DOMAIN, envelope.catalog.as_bytes()].concat();
    let mut known = false;
    let good = envelope.signatures.iter().any(|signed| {
        keys.0
            .iter()
            .filter(|(id, _)| *id == signed.key)
            .any(|(_, key)| {
                known = true;
                unhex::<64>(&signed.signature).is_some_and(|s| {
                    key.verify_strict(&message, &Signature::from_bytes(&s))
                        .is_ok()
                })
            })
    });
    if !good {
        return Err(if known {
            CatalogError::BadSignature
        } else {
            CatalogError::UnknownKey
        });
    }
    Ok(Verified {
        catalog: parse_catalog(&envelope.catalog)?,
        signed: envelope.catalog,
    })
}

fn known_format(value: &serde_json::Value, supported: u32) -> Result<(), CatalogError> {
    match value["format"].as_u64() {
        Some(format) if format == u64::from(supported) => Ok(()),
        Some(format) => Err(CatalogError::UnknownFormat { format }),
        None => Err(malformed("нет номера формата")),
    }
}

pub(crate) fn parse_catalog(text: &str) -> Result<Catalog, CatalogError> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(malformed)?;
    known_format(&value, CATALOG_FORMAT)?;
    let catalog: Catalog = serde_json::from_value(value).map_err(malformed)?;
    let name_ok = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    let mut seen = HashSet::new();
    for p in &catalog.products {
        let clients: &[String] = &p.clients;
        let unique = if clients.is_empty() {
            seen.insert((
                p.kind as u8,
                p.id.clone(),
                String::new(),
                p.platform.clone(),
            ))
        } else {
            clients
                .iter()
                .all(|c| seen.insert((p.kind as u8, p.id.clone(), c.clone(), p.platform.clone())))
        };
        if p.kind != Kind::Unknown
            && (!unique
                || !name_ok(&p.id)
                || number(&p.version).is_none()
                // Версии аддонов сравниваются только в полном виде.
                || (p.kind == Kind::Addon && check::version(&p.version).is_none())
                || !valid_sha256(&p.sha256)
                || p.size == 0
                || p.url.is_empty()
                || p.min_app.as_deref().is_some_and(|v| number(v).is_none())
                || p.revoked.iter().any(|r| number(&r.version).is_none()))
        {
            return Err(malformed(format!("запись {}", p.id)));
        }
    }
    Ok(catalog)
}

/// Последний принятый каталог на диске.
pub struct Store {
    pub path: PathBuf,
}

impl Store {
    /// `None` — файла нет, он не проходит проверку или старше `min_serial`
    /// (остался от прежней версии программы).
    pub fn load(&self, keys: &TrustedKeys, min_serial: u64) -> Option<Verified> {
        verify(keys, &fs::read(&self.path).ok()?)
            .ok()
            .filter(|v| v.catalog.serial >= min_serial)
    }

    /// Принимает более новый (или тот же самый) каталог. При ошибке прежний остаётся.
    pub fn accept(
        &self,
        keys: &TrustedKeys,
        min_serial: u64,
        bytes: &[u8],
    ) -> Result<Verified, CatalogError> {
        let new = verify(keys, bytes)?;
        let old = self.load(keys, min_serial);
        let serial = new.catalog.serial;
        if serial < min_serial {
            return Err(CatalogError::Stale {
                have: min_serial,
                got: serial,
            });
        }
        if let Some(old) = old {
            let have = old.catalog.serial;
            if old.signed != new.signed && serial <= have {
                return Err(CatalogError::Stale { have, got: serial });
            }
        }
        write_atomic(&self.path, bytes).map_err(CatalogError::Disk)?;
        Ok(new)
    }
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    use std::io::Write;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(|e| Error::disk(dir, &e))?;
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let temporary = path.with_file_name(name);
    fs::File::create(&temporary)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .and_then(|()| crate::download::insist(|| fs::rename(&temporary, path)))
        .map_err(|e| {
            let _ = fs::remove_file(&temporary);
            Error::disk(path, &e)
        })
}

pub struct Refreshed {
    /// Самый новый годный каталог: свежий или сохранённый.
    pub catalog: Option<Verified>,
    /// Почему свежий не получен.
    pub problem: Option<CatalogError>,
}

/// Блокирует поток. Без ключа вызывать нечем: [`TrustedKeys`] не бывает пустым.
pub fn refresh(
    client: &Client,
    keys: &TrustedKeys,
    settings: &Settings,
    store: &Store,
    cancel: &Cancel,
) -> Refreshed {
    let mut problem = None;
    for url in &settings.catalog {
        match fetch(client, url, cancel)
            .map_err(CatalogError::Net)
            .and_then(|bytes| store.accept(keys, settings.min_serial, &bytes))
        {
            Ok(catalog) => {
                return Refreshed {
                    catalog: Some(catalog),
                    problem: None,
                };
            }
            Err(e) => problem = Some(e),
        }
    }
    Refreshed {
        catalog: store.load(keys, settings.min_serial),
        problem,
    }
}

fn fetch(client: &Client, url: &str, cancel: &Cancel) -> Result<Vec<u8>, Error> {
    let call = client.get(url, Vec::new(), Some(client.config.api_deadline))?;
    let head = call.head(cancel, || {})?;
    if let Some(error) = head.error(secs(std::time::SystemTime::now())) {
        return Err(error);
    }
    let mut body = Vec::new();
    loop {
        match call.body(cancel)? {
            Event::Data(data) => {
                body.extend_from_slice(&data);
                if body.len() > MAX_FILE {
                    return Err(Error::TooLarge {
                        limit: MAX_FILE as u64,
                    });
                }
            }
            Event::End => return Ok(body),
            Event::Idle => {}
        }
    }
}

/// То же, что [`check::check`], но по каталогу и без сети. Отозванное не предлагается.
pub fn check_addons(
    verified: &Verified,
    addons: &[Addon],
    client: &str,
    app_version: &str,
    installed: &BTreeMap<String, String>,
    bundled: &BTreeMap<String, Candidate>,
) -> Vec<Outcome> {
    addons
        .iter()
        .map(|addon| {
            let mut outcome = Outcome {
                folder: addon.folder.clone(),
                state: State::UnsupportedClient,
                problem: None,
                fetched_at: Some(verified.catalog.date),
                from_cache: false,
                needs_app: None,
            };
            if addon.build(client).is_none() {
                return outcome;
            }
            let product = verified.product(Kind::Addon, &addon.folder, client);
            let revoked = |version: &str| {
                verified
                    .revocation(Kind::Addon, &addon.folder, version)
                    .is_some()
            };
            let bundled = bundled
                .get(&addon.folder)
                .filter(|c| !revoked(&c.version))
                .cloned();
            let remote = product.filter(|p| !revoked(&p.version)).filter(|p| {
                bundled
                    .as_ref()
                    .is_none_or(|b| number(&p.version) > number(&b.version))
            });
            let best = match remote {
                Some(p)
                    if addon.bundled_only
                        || p.min_app
                            .as_deref()
                            .is_some_and(|m| number(m) > number(app_version)) =>
                {
                    outcome.needs_app = Some(p.version.clone());
                    bundled
                }
                Some(p) => Some(Candidate {
                    version: p.version.clone(),
                    source: Source::Remote(p.url.clone()),
                    sha256: p.sha256.to_ascii_lowercase(),
                    size: Some(p.size),
                }),
                None => bundled,
            };
            outcome.state = check::state(
                installed.get(&addon.folder),
                best,
                true,
                outcome.needs_app.is_some(),
            );
            outcome
        })
        .collect()
}

impl std::fmt::Display for CatalogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Только для журнала.
        write!(f, "{self:?}")
    }
}

impl std::error::Error for CatalogError {}
