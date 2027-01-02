//! Подписанный каталог в настоящем режиме: отозванные версии, предложение программы
//! и очередь на диске. Сама замена EXE — `tests/update.rs`.

use kikita_net::publish;
use kikita_net::selfupdate::Updater;
use kikita_net::versions::Settings as Sources;

use sha2::{Digest, Sha256};

use super::tests::*;
use super::*;
use crate::model::data::CATALOG;
use crate::model::store::{Action, Store};

const WHO: &str = "KikitaWoWWhoFilter";

/// Каталог: программа 9.0.0 и Who Filter 2.0.0, версия 1.0.0 отозвана.
fn catalog(w: &World) -> (Server, Sources) {
    let key = w.root.join("test.key");
    let public = publish::keygen(&key).unwrap();
    let served: Arc<Mutex<Vec<u8>>> = Arc::default();
    let body = served.clone();
    let zip = zip_of(WHO, "2.0.0");
    let archive = zip.clone();
    let server = Server::start(move |seen| match seen.path.as_str() {
        "/versions.json" => Reply::new(200, lock(&body).clone()),
        "/who.zip" => Reply::new(200, archive.clone()),
        _ => Reply::new(404, Vec::new()),
    });
    let sha: String = Sha256::digest(&zip)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let url = &server.url;
    let text = format!(
        r#"{{"format":1,"serial":1,"date":1,"products":[
        {{"kind":"program","id":"{id}","version":"9.0.0","url":"{url}/app","size":1,
          "sha256":"{sha}","platform":"{platform}"}},
        {{"kind":"addon","id":"{WHO}","version":"2.0.0","url":"{url}/who.zip","size":{size},
          "sha256":"{sha}","revoked":[{{"version":"1.0.0","reason":{{"ru":"ломает поиск","en":"breaks search"}}}}]}}
        ]}}"#,
        id = program::PROGRAM_ID,
        platform = kikita_net::selfupdate::platform(),
        size = zip.len(),
    );
    *lock(&served) = publish::sign(&text, &[&key]).unwrap();
    let sources = Sources {
        repository: String::new(),
        contact: String::new(),
        author: String::new(),
        support: String::new(),
        catalog: vec![format!("{url}/versions.json")],
        keys: vec![public],
        min_serial: 0,
        api_fallback: false,
    };
    (server, sources)
}

fn open(w: &World, sources: Sources) -> Store {
    open_with(w, sources, options(w).endpoints)
}

fn open_with(w: &World, sources: Sources, endpoints: Endpoints) -> Store {
    let real = Real::new(Options {
        program: ProgramSetup {
            sources,
            updater: Some(Updater::new(w.root.join("app.exe"))),
            version: "0.4.2".into(),
            args: Vec::new(),
        },
        endpoints,
        ..options(w)
    })
    .unwrap();
    let mut store = Store::new(Box::new(real), &CATALOG, || 0);
    store.open();
    checked(&mut store);
    store
}

#[test]
fn signed_catalog_offers_the_program_and_warns_about_revoked_versions() {
    let world = World::new("signed");
    world.put_old(WHO, "1.0.0");
    let (server, sources) = catalog(&world);
    let s = open(&world, sources);
    let program = s.program.as_ref().expect("строка программы");
    assert_eq!(
        (program.offer.to.as_str(), program.offer.failed),
        ("9.0.0", false)
    );
    assert!(s.program_in_all());
    let who = s.addons.iter().find(|a| a.id == "who").unwrap();
    assert_eq!(who.action, Action::Update);
    assert_eq!(who.revoked.as_ref().unwrap().en, "breaks search");
    /* к API GitHub программа не ходила */
    assert!(server.requests().iter().all(|r| r.path == "/versions.json"));
}

/// Аддон выпускают отдельно от программы: его новая версия видна и без записи в каталоге.
#[test]
fn addons_missing_from_the_signed_catalog_update_from_github() {
    const BAG: &str = "KikitaWoWInventory";
    let world = World::new("signed-mixed");
    world.put_old(WHO, "1.0.0");
    world.put_old(BAG, "1.0.0");
    let (_server, mut sources) = catalog(&world);
    sources.api_fallback = true;
    let github = releases(Arc::default());
    let endpoints = Endpoints {
        api: github.url.clone(),
        web: github.url.clone(),
    };
    let s = open_with(&world, sources, endpoints);
    assert!(s.program.is_some());
    let shipped = catalog::parse(catalog::SHIPPED).unwrap();
    for folder in [WHO, BAG] {
        let id = id_of(folder).unwrap();
        let addon = s.addons.iter().find(|a| a.id == id).unwrap();
        assert_eq!(addon.action, Action::Update, "{folder}");
        /* подписанная запись важнее ответа API */
        let repo = &shipped.iter().find(|a| a.folder == folder).unwrap().repo;
        let asked = github.requests().iter().any(|r| r.path.contains(repo));
        assert_eq!(asked, folder == BAG, "{folder}");
    }
}

#[test]
fn waiting_for_the_game_survives_closing_the_program() {
    let world = World::new("deferred");
    world.put_old(WHO, "1.0.0");
    let (_server, sources) = catalog(&world);
    world.running.store(true, Ordering::SeqCst);
    let mut s = open(&world, sources.clone());
    s.install(&["who"]).unwrap();
    assert!(s.pending.is_some());
    until(&mut s, "запись очереди", |_| {
        world.data.join("queue.json").exists()
    });
    s.shutdown();
    drop(s);

    world.running.store(false, Ordering::SeqCst);
    let mut s = open(&world, sources);
    until(&mut s, "установку", |_| {
        world.version(WHO).as_deref() == Some("2.0.0")
    });
    until(&mut s, "покой", |s| s.busy.is_none());
    assert!(!world.data.join("queue.json").exists());
}
