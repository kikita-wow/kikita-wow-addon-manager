//! Инструменты владельца: ключи, сборка и подпись каталога. Игрокам не нужны.

use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
};

use ed25519_dalek::{Signer, SigningKey};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{
    Error,
    versions::{
        CATALOG_FORMAT, CatalogError, DOMAIN, ENVELOPE_FORMAT, Envelope, Kind, Signed, TrustedKeys,
        Verified, hex, key_id, parse_catalog, unhex, verify, write_atomic,
    },
};

/// Опечатка вроде `u64::MAX` навсегда закрыла бы обновления: номер больше не выпустить.
const MAX_SERIAL: u64 = 1_000_000_000;

fn disk(path: &Path, error: &io::Error) -> CatalogError {
    CatalogError::Disk(Error::disk(path, error))
}

fn malformed(detail: impl ToString) -> CatalogError {
    CatalogError::Malformed {
        detail: detail.to_string(),
    }
}

/// Пишет закрытый ключ в новый файл и возвращает только открытый.
/// Существующий файл не перезаписывается.
pub fn keygen(path: &Path) -> Result<String, CatalogError> {
    let mut seed = [0; 32];
    getrandom::fill(&mut seed).map_err(malformed)?;
    let public = SigningKey::from_bytes(&seed).verifying_key().to_bytes();
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(path)
        .and_then(|mut f| {
            f.write_all(hex(&seed).as_bytes())
                .and_then(|()| f.sync_all())
        })
        .map_err(|e| disk(path, &e))?;
    Ok(hex(&public))
}

fn secret(path: &Path) -> Result<SigningKey, CatalogError> {
    let text = fs::read_to_string(path).map_err(|e| disk(path, &e))?;
    // Содержимое файла в ошибку не попадает.
    let seed = unhex::<32>(&text).ok_or(CatalogError::BadKey)?;
    Ok(SigningKey::from_bytes(&seed))
}

/// Подписывает готовый текст каталога всеми ключами.
pub fn sign(catalog: &str, keys: &[&Path]) -> Result<Vec<u8>, CatalogError> {
    if parse_catalog(catalog)?.serial > MAX_SERIAL {
        return Err(malformed(format!("serial больше {MAX_SERIAL}")));
    }
    let message = [DOMAIN, catalog.as_bytes()].concat();
    let signatures = keys
        .iter()
        .map(|path| {
            let key = secret(path)?;
            Ok(Signed {
                key: key_id(&key.verifying_key().to_bytes()),
                signature: hex(&key.sign(&message).to_bytes()),
            })
        })
        .collect::<Result<Vec<_>, CatalogError>>()?;
    if signatures.is_empty() {
        return Err(CatalogError::BadKey);
    }
    serde_json::to_vec_pretty(&Envelope {
        format: ENVELOPE_FORMAT,
        catalog: catalog.into(),
        signatures,
    })
    .map_err(malformed)
}

/// `folder/products.json` — `{"serial":N,"products":[...]}`, где у записи вместо
/// `size` и `sha256` указан `file` (имя файла в той же папке).
/// `out` перезаписывается, только если номер вырос.
pub fn build(folder: &Path, out: &Path, keys: &[&Path], date: u64) -> Result<u64, CatalogError> {
    let source = folder.join("products.json");
    let text = fs::read_to_string(&source).map_err(|e| disk(&source, &e))?;
    let mut root: Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(malformed)?;
    let serial = root["serial"]
        .as_u64()
        .ok_or_else(|| malformed("нет serial"))?;
    match fs::read(out) {
        Ok(bytes) => {
            let old: Envelope = serde_json::from_slice(&bytes).map_err(malformed)?;
            let have = parse_catalog(&old.catalog)?.serial;
            if serial <= have {
                return Err(CatalogError::Stale { have, got: serial });
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(disk(out, &e)),
    }
    let products = root["products"]
        .as_array_mut()
        .ok_or_else(|| malformed("нет products"))?;
    for product in products {
        let entry = product.as_object_mut().ok_or_else(|| malformed("запись"))?;
        let name = entry
            .remove("file")
            .and_then(|f| f.as_str().map(str::to_string))
            .ok_or_else(|| malformed("у записи нет file"))?;
        let path = folder.join(&name);
        let mut hash = Sha256::new();
        let size = File::open(&path)
            .and_then(|mut f| io::copy(&mut f, &mut hash))
            .map_err(|e| disk(&path, &e))?;
        entry.insert("size".into(), size.into());
        entry.insert("sha256".into(), hex(&hash.finalize()).into());
    }
    root["format"] = CATALOG_FORMAT.into();
    root["date"] = date.into();
    let text = root.to_string();
    // Такие записи программа игрока молча пропустит или не сможет скачать.
    for p in parse_catalog(&text)?.products {
        if p.kind == Kind::Unknown
            || (p.kind == Kind::Program && p.platform.is_none())
            || !p.url.starts_with("https://")
        {
            return Err(malformed(format!(
                "запись {}: kind, platform или url",
                p.id
            )));
        }
    }
    let bytes = sign(&text, keys)?;
    write_atomic(out, &bytes).map_err(CatalogError::Disk)?;
    Ok(serial)
}

/// Проверяет файл каталога открытыми ключами.
pub fn check(file: &Path, public: &[String]) -> Result<Verified, CatalogError> {
    let keys = TrustedKeys::parse(public)?.ok_or(CatalogError::BadKey)?;
    verify(&keys, &fs::read(file).map_err(|e| disk(file, &e))?)
}
