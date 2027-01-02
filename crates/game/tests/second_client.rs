//! Второй, вымышленный клиент: добавляется только описанием.

mod common;

use std::io;
use std::path::Path;
use std::sync::Arc;

use common::*;
use kikita_game::fsops::{Fault, FsOps, Op};
use kikita_game::search::{Options, search};
use kikita_game::settings::{self, Install, Settings};
use kikita_game::{AddonSpec, ArchiveError, Client, Error, LEGACY_ID};

const OTHER: Client = Client {
    id: "imaginary-9",
    title: "Вымышленный клиент",
    short: "Вымышленный",
    markers: &[&["Core", "base.pak"]],
    exe_version: (9, 9, 9),
    fallback_exe: "Other.exe",
    interfaces: &[90900],
    addons: &["_side_", "Mods", "List"],
    settings: &["Profile"],
    registry: &[],
    realmlists: &[&["server.txt"]],
    locale_realmlist: ("Core", "server.txt"),
};

#[test]
fn second_client_search_install_rollback_settings() {
    let t = Temp::new();
    let other = make_game_for(&t.0.join("other"), &OTHER, "Play.exe", "VER 9.9.9");
    let wow = make_game(&t.0.join("wow"));
    let fake = Fake {
        drives: vec![t.0.clone()],
        ..Fake::default()
    };
    let summary = search(&fake, &OTHER, &Options::default(), &no_cancel(), |_, _| {});
    assert_eq!(summary.found.len(), 1);
    assert_eq!(summary.found[0].1.client, OTHER.id);

    let mut spec = spec();
    spec.clients = vec![OTHER.id.into()];
    let installer = installer(&OTHER, &fake);
    let first = package_for(&t.0, &OTHER, "1.0.0");
    installer
        .install(request(&other, &spec, &first), &no_cancel())
        .unwrap();
    let addon = other.join("_side_/Mods/List/KikitaTest");
    let old = snapshot(&addon);
    assert!(!old.is_empty());

    let mut broken = installer_failing(&fake);
    let second = package_for(&t.0, &OTHER, "2.0.0");
    assert!(
        broken
            .install(request(&other, &spec, &second), &no_cancel())
            .is_err()
    );
    assert_eq!(snapshot(&addon), old);
    broken.fs = FsOps::default();
    broken
        .install(request(&other, &spec, &second), &no_cancel())
        .unwrap();
    assert!(other.join("_side_/Mods/.kikita/backups").is_dir());

    // Сборка одного клиента не ставится в другой.
    let foreign = |r| matches!(r, Err(Error::BadArchive(ArchiveError::Client { .. })));
    let wotlk = wotlk();
    assert!(foreign(
        common::installer(&wotlk, &fake).install(request(&wow, &spec, &second), &no_cancel())
    ));
    // Даже если описание заявляет клиент, чужой Interface не пройдёт.
    spec.clients = vec![LEGACY_ID.into(), OTHER.id.into()];
    assert!(matches!(
        common::installer(&wotlk, &fake).install(request(&wow, &spec, &second), &no_cancel()),
        Err(Error::BadArchive(ArchiveError::Interface { .. }))
    ));

    let settings = Settings {
        installs: vec![Install {
            dir: other.clone(),
            client: OTHER.id.into(),
        }],
        selected: Some(0),
        ..Settings::default()
    };
    settings::save(&FsOps::default(), &t.0, &settings).unwrap();
    let loaded = settings::load(&FsOps::default(), &t.0).unwrap().settings;
    assert_eq!(loaded.installs, settings.installs);
}

fn installer_failing(fake: &Fake) -> kikita_game::Installer<'_> {
    let mut installer = common::installer(&OTHER, fake);
    installer.fs = FsOps::with_hook(Arc::new(|op, path: &Path| {
        if op == Op::Rename
            && path.ends_with("KikitaTest")
            && path.components().any(|c| c.as_os_str() == "staging")
        {
            return Fault::Fail(io::Error::other("замена"));
        }
        Fault::Pass
    }));
    installer
}

#[test]
fn old_catalog_record_means_legacy_client() {
    let spec: AddonSpec = serde_json::from_str(
        r#"{"folder":"KikitaTest","toc":"KikitaTest.toc","name":"лишнее поле"}"#,
    )
    .unwrap();
    assert_eq!(spec.clients, [LEGACY_ID]);
    assert_eq!(kikita_game::client::by_id("unknown").map(|c| c.id), None);
}
