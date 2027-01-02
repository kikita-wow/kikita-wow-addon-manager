//! Каталог аддонов: у аддона список сборок по ID клиента.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::Error;

const FORMAT: u32 = 2;
/// Каталог, с которым выпускается программа.
pub const SHIPPED: &str = include_str!("../data/addons.json");
/// Запись старого формата без клиента означает этот клиент (контракт).
pub const LEGACY_CLIENT: &str = kikita_game::LEGACY_ID;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Build {
    pub client: String,
    pub asset: String,
    pub toc: String,
    /// В старом формате не указан: берётся из описания клиента.
    #[serde(default)]
    pub interface: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Addon {
    pub name: String,
    pub repo: String,
    pub folder: String,
    /// Ставится только версия, встроенная в программу; более новая требует новой программы.
    #[serde(default)]
    pub bundled_only: bool,
    pub builds: Vec<Build>,
}

impl Addon {
    pub fn build(&self, client: &str) -> Option<&Build> {
        self.builds.iter().find(|b| b.client == client)
    }
}

#[derive(Deserialize)]
struct Document {
    format: u32,
    addons: Vec<Addon>,
}

#[derive(Deserialize)]
struct Legacy {
    name: String,
    repo: String,
    folder: String,
    toc: String,
    asset: String,
}

fn invalid(detail: impl Into<String>) -> Error {
    Error::InvalidCatalog {
        detail: detail.into(),
    }
}

/// Читает новый формат и прежний массив `addons.json`.
pub fn parse(text: &str) -> Result<Vec<Addon>, Error> {
    let value: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| invalid(e.to_string()))?;
    let addons = if value.is_array() {
        serde_json::from_value::<Vec<Legacy>>(value)
            .map_err(|e| invalid(e.to_string()))?
            .into_iter()
            .map(|old| Addon {
                name: old.name,
                repo: old.repo,
                folder: old.folder,
                bundled_only: false,
                builds: vec![Build {
                    client: LEGACY_CLIENT.into(),
                    asset: old.asset,
                    toc: old.toc,
                    interface: None,
                }],
            })
            .collect()
    } else {
        if value["format"].as_u64().is_some_and(|f| f > FORMAT.into()) {
            return Err(Error::NeedsNewerApp);
        }
        let document: Document =
            serde_json::from_value(value).map_err(|e| invalid(e.to_string()))?;
        if document.format != FORMAT {
            return Err(invalid("неизвестный формат"));
        }
        document.addons
    };
    validate(&addons)?;
    Ok(addons)
}

fn validate(addons: &[Addon]) -> Result<(), Error> {
    let name_ok = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    let mut folders = HashSet::new();
    for addon in addons {
        let repo_ok = addon
            .repo
            .split_once('/')
            .is_some_and(|(owner, name)| name_ok(owner) && name_ok(name));
        let builds_ok = addon
            .builds
            .iter()
            .all(|b| name_ok(&b.asset) && name_ok(&b.toc) && !b.client.is_empty());
        let clients: HashSet<_> = addon.builds.iter().map(|b| &b.client).collect();
        if !repo_ok
            || !name_ok(&addon.folder)
            || !builds_ok
            || clients.len() != addon.builds.len()
            || !folders.insert(addon.folder.to_ascii_lowercase())
        {
            return Err(invalid(format!("запись {}", addon.name)));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_format_means_legacy_client() {
        let old = r#"[{"name":"A","repo":"o/a","folder":"A","toc":"A.toc","kind":"addon","asset":"a.zip"}]"#;
        let addons = parse(old).unwrap();
        assert_eq!(addons[0].build(LEGACY_CLIENT).unwrap().asset, "a.zip");
        assert!(addons[0].build("other").is_none());
    }

    #[test]
    fn shipped_catalog_is_valid() {
        let addons = parse(include_str!("../data/addons.json")).unwrap();
        assert!(addons.iter().all(|a| a.build(LEGACY_CLIENT).is_some()));
        // Клиенты сборок — только из таблицы kikita-game, своих сведений о них здесь нет.
        assert!(
            addons.iter().flat_map(|a| &a.builds).all(|b| {
                kikita_game::client::by_id(&b.client).is_some() && b.interface.is_none()
            })
        );
    }

    #[test]
    fn o13_newer_catalog_format_needs_newer_app() {
        assert_eq!(
            parse(r#"{"format":3,"something":1}"#),
            Err(Error::NeedsNewerApp)
        );
    }

    #[test]
    fn paths_in_catalog_are_rejected() {
        let bad = r#"[{"name":"A","repo":"o/a","folder":"..","toc":"A.toc","asset":"a.zip"}]"#;
        assert!(parse(bad).is_err());
    }
}
