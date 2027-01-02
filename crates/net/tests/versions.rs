//! Каталог, подпись, очередь, инструменты владельца. Ключи одноразовые.

mod common;

use std::{collections::BTreeMap, fs, path::Path};

use common::{Folder, Reply, Server};
use kikita_net::{
    Cancel, catalog,
    check::{Candidate, Source, State},
    publish, queue, selfupdate,
    versions::{self, CatalogError, Kind, Settings, Store, TrustedKeys},
};

const CLIENT: &str = catalog::LEGACY_CLIENT;

fn product(kind: &str, id: &str, version: &str, extra: &str) -> String {
    format!(
        r#"{{"kind":"{kind}","id":"{id}","version":"{version}","url":"https://github.com/o/r/f","size":5,"sha256":"{}"{extra}}}"#,
        "a".repeat(64)
    )
}

fn text(serial: u64, date: u64, products: &[String]) -> String {
    format!(
        r#"{{"format":1,"serial":{serial},"date":{date},"products":[{}]}}"#,
        products.join(",")
    )
}

struct Owner {
    dir: Folder,
    public: String,
}

impl Owner {
    fn new() -> Self {
        let dir = Folder::new();
        let public = publish::keygen(&dir.0.join("key")).unwrap();
        Self { dir, public }
    }

    fn sign(&self, catalog: &str) -> Vec<u8> {
        publish::sign(catalog, &[&self.dir.0.join("key")]).unwrap()
    }

    fn keys(&self) -> TrustedKeys {
        TrustedKeys::parse(&[&self.public]).unwrap().unwrap()
    }

    fn store(&self) -> Store {
        Store {
            path: self.dir.0.join("versions.json"),
        }
    }
}

#[test]
fn shipped_settings_trust_a_key_and_keep_the_api_path() {
    let settings = Settings::parse(versions::SHIPPED_SOURCES).unwrap();
    assert!(settings.api_fallback);
    assert!(TrustedKeys::parse(&settings.keys).unwrap().is_some());
    assert!(settings.catalog.iter().all(|u| u.starts_with("https://")));
    assert!(!settings.catalog.is_empty());
    // Без ключа каталога нет.
    assert!(TrustedKeys::parse::<&str>(&[]).unwrap().is_none());
    assert_eq!(
        TrustedKeys::parse(&["zz"]).unwrap_err(),
        CatalogError::BadKey
    );
}

#[test]
fn signature_key_and_format_errors_differ() {
    let (owner, other) = (Owner::new(), Owner::new());
    let good = owner.sign(&text(1, 1, &[]));
    assert!(versions::verify(&owner.keys(), &good).is_ok());
    // Запасной ключ.
    let both = TrustedKeys::parse(&[&other.public, &owner.public])
        .unwrap()
        .unwrap();
    assert!(versions::verify(&both, &good).is_ok());
    let error = |bytes: &[u8]| versions::verify(&owner.keys(), bytes).unwrap_err();
    assert_eq!(
        error(&other.sign(&text(1, 1, &[]))),
        CatalogError::UnknownKey
    );
    let changed = String::from_utf8(good.clone())
        .unwrap()
        .replace(r#"serial\":1"#, r#"serial\":9"#);
    assert_eq!(error(changed.as_bytes()), CatalogError::BadSignature);
    let newer = String::from_utf8(good)
        .unwrap()
        .replacen(r#""format": 1"#, r#""format": 2"#, 1);
    assert_eq!(
        error(newer.as_bytes()),
        CatalogError::UnknownFormat { format: 2 }
    );
    assert!(matches!(error(b"<html>"), CatalogError::Malformed { .. }));
}

#[test]
fn older_catalog_is_rejected_and_last_good_stays() {
    let owner = Owner::new();
    let (store, keys) = (owner.store(), owner.keys());
    let current = owner.sign(&text(5, 100, &[]));
    store.accept(&keys, 0, &current).unwrap();
    store.accept(&keys, 0, &current).unwrap();
    for (serial, date) in [(4, 200), (5, 200)] {
        let result = store.accept(&keys, 0, &owner.sign(&text(serial, date, &[])));
        assert_eq!(
            result.unwrap_err(),
            CatalogError::Stale {
                have: 5,
                got: serial
            }
        );
    }
    assert!(store.accept(&keys, 0, b"junk").is_err());
    assert_eq!(store.load(&keys, 0).unwrap().catalog().serial, 5);
    // Программа с более высоким порогом не берёт и сохранённый старый каталог.
    assert!(store.load(&keys, 6).is_none());
    // Часы владельца ушли вперёд, потом исправлены: решает номер.
    store
        .accept(&keys, 0, &owner.sign(&text(6, 99, &[])))
        .unwrap();
    let fresh = Owner::new();
    assert!(matches!(
        fresh
            .store()
            .accept(&fresh.keys(), 10, &fresh.sign(&text(9, 1, &[]))),
        Err(CatalogError::Stale { .. })
    ));
}

#[test]
fn catalog_is_a_plain_download_with_mirror_and_offline_copy() {
    let owner = Owner::new();
    let body = owner.sign(&text(1, 1, &[]));
    let server = Server::start(move |seen| match seen.path.as_str() {
        "/good" => Reply {
            status: 200,
            body: body.clone(),
            ..Reply::default()
        },
        _ => Reply {
            status: 404,
            ..Reply::default()
        },
    });
    let client = kikita_net::http::Client::new(common::config());
    let mut settings = Settings {
        catalog: vec![
            format!("{}/missing", server.url),
            format!("{}/good", server.url),
        ],
        ..Settings::default()
    };
    let refresh = |settings: &Settings| {
        versions::refresh(
            &client,
            &owner.keys(),
            settings,
            &owner.store(),
            &Cancel::default(),
        )
    };
    let first = refresh(&settings);
    assert!(first.problem.is_none() && first.catalog.is_some());
    settings.catalog.truncate(1);
    let second = refresh(&settings);
    assert!(matches!(second.problem, Some(CatalogError::Net(_))));
    assert_eq!(second.catalog.unwrap().catalog().serial, 1);
}

#[test]
fn addons_revoked_and_demanding_versions_are_not_offered() {
    let addons = catalog::parse(catalog::SHIPPED).unwrap();
    let revoked = r#","revoked":[{"version":"2.0.0","reason":{"ru":"ошибка","en":"bug"}}]"#;
    let owner = Owner::new();
    let verified = versions::verify(
        &owner.keys(),
        &owner.sign(&text(
            1,
            1,
            &[
                product("addon", "KikitaWoWUI", "2.0.0", revoked),
                product(
                    "addon",
                    "KikitaWoWWhoFilter",
                    "3.0.0",
                    r#","min_app":"9.0.0""#,
                ),
                product("addon", "KikitaWoWInventory", "1.1.0", ""),
                product("future-kind", "x", "1", ""),
            ],
        )),
    )
    .unwrap();
    let installed = BTreeMap::from([("KikitaWoWInventory".to_string(), "1.0.0".to_string())]);
    let bundled = BTreeMap::from([(
        "KikitaWoWUI".to_string(),
        Candidate {
            version: "1.0.0".into(),
            source: Source::Bundled,
            sha256: "b".repeat(64),
            size: None,
        },
    )]);
    let outcomes =
        versions::check_addons(&verified, &addons, CLIENT, "0.5.0", &installed, &bundled);
    let find = |folder: &str| outcomes.iter().find(|o| o.folder == folder).unwrap();
    assert!(matches!(
        &find("KikitaWoWUI").state,
        State::Install(c) if c.version == "1.0.0"
    ));
    assert_eq!(
        find("KikitaWoWWhoFilter").needs_app.as_deref(),
        Some("3.0.0")
    );
    assert!(matches!(
        find("KikitaWoWInventory").state,
        State::Update { .. }
    ));
    let reason = verified.revocation(Kind::Addon, "KikitaWoWUI", "2.0.0");
    assert_eq!(reason.unwrap().en, "bug");
}

#[test]
fn revoked_and_older_programs_are_not_offered() {
    let owner = Owner::new();
    let offer = |extra: &str, current: &str| {
        let extra = format!(r#","platform":"p"{extra}"#);
        let bytes = owner.sign(&text(1, 1, &[product("program", "m", "2.0.0", &extra)]));
        let verified = versions::verify(&owner.keys(), &bytes).unwrap();
        selfupdate::offer(&verified, "m", "p", current)
    };
    assert_eq!(offer("", "1.0.0").unwrap().unwrap().version(), "2.0.0");
    assert_eq!(offer("", "2.0.0"), Ok(None));
    assert_eq!(offer("", "2.0.1"), Err(selfupdate::UpdateError::NotNewer));
    let revoked = r#","revoked":[{"version":"2.0.0","reason":{}}]"#;
    assert!(matches!(
        offer(revoked, "1.0.0"),
        Err(selfupdate::UpdateError::Revoked { .. })
    ));
    assert!(matches!(
        offer(r#","min_app":"1.5.0""#, "1.0.0"),
        Err(selfupdate::UpdateError::TooOld { .. })
    ));
}

#[test]
fn queue_is_read_once_and_damage_is_dropped() {
    let dir = Folder::new();
    let path = dir.0.join("queue.json");
    let queue = queue::Queue::new(
        Some("D:\\WoW".into()),
        vec![queue::Item {
            kind: Kind::Addon,
            id: "KikitaWoWUI".into(),
        }],
    );
    queue.save(&path).unwrap();
    assert_eq!(queue::Queue::take(&path), Some(queue));
    assert_eq!(queue::Queue::take(&path), None);
    for saved in [0, 2 * 60 * 60] {
        let now = kikita_net::http::unix_now();
        let saved = if saved == 0 { 0 } else { now + saved };
        let old = format!(r#"{{"format":1,"saved":{saved},"game":null,"items":[]}}"#);
        fs::write(&path, old).unwrap();
        assert_eq!(queue::Queue::take(&path), None);
    }
    fs::write(&path, b"{\"format\":1,").unwrap();
    assert_eq!(queue::Queue::take(&path), None);
    assert!(fs::read_dir(&dir.0).unwrap().next().is_none());
}

#[test]
fn owner_builds_signs_and_checks() {
    let owner = Owner::new();
    let dir: &Path = &owner.dir.0;
    let key = dir.join("key");
    let before = fs::read_to_string(&key).unwrap();
    assert!(publish::keygen(&key).is_err());
    assert_eq!(fs::read_to_string(&key).unwrap(), before);
    assert!(!owner.public.contains(&before));

    fs::write(dir.join("a.zip"), b"hello").unwrap();
    fs::write(
        dir.join("products.json"),
        r#"{"serial":2,"products":[{"kind":"addon","id":"A","version":"1.0.0","url":"https://github.com/o/r/a.zip","file":"a.zip"}]}"#,
    )
    .unwrap();
    let out = dir.join("versions.json");
    assert_eq!(publish::build(dir, &out, &[&key], 7), Ok(2));
    let checked = publish::check(&out, std::slice::from_ref(&owner.public)).unwrap();
    assert_eq!(checked.catalog().products[0].size, 5);
    assert!(matches!(
        publish::build(dir, &out, &[&key], 8),
        Err(CatalogError::Stale { .. })
    ));
}

#[test]
fn owner_mistakes_are_not_signed() {
    let owner = Owner::new();
    let dir: &Path = &owner.dir.0;
    let key = dir.join("key");
    let huge = text(u64::MAX, 1, &[]);
    assert!(publish::sign(&huge, &[&key]).is_err());
    let short = text(1, 1, &[product("addon", "A", "1.2", "")]);
    assert!(publish::sign(&short, &[&key]).is_err());

    fs::write(dir.join("f"), b"hello").unwrap();
    let out = dir.join("versions.json");
    let build = |kind: &str, url: &str| {
        let list = format!(
            r#"{{"serial":2,"products":[{{"kind":"{kind}","id":"A","version":"1.0.0","url":"{url}","file":"f"}}]}}"#
        );
        fs::write(dir.join("products.json"), list).unwrap();
        publish::build(dir, &out, &[&key], 7)
    };
    assert!(build("adon", "https://github.com/f").is_err());
    assert!(build("program", "https://github.com/f").is_err());
    assert!(build("addon", "http://github.com/f").is_err());
    assert!(!out.exists());
    // Прежний каталог есть, но не читается: номер сверить нельзя.
    fs::create_dir(&out).unwrap();
    assert!(matches!(
        build("addon", "https://github.com/f"),
        Err(CatalogError::Disk(_))
    ));
}
