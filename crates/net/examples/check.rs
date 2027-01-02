//! Настоящий GitHub: проверка одного аддона и его загрузка (два запроса).
//! `cargo run --example check [папка аддона]`

use std::{collections::BTreeMap, error::Error, time::SystemTime};

use kikita_net::{
    Cancel,
    cache::Cache,
    catalog,
    check::{Request, Source, State, check},
    download,
    github::Endpoints,
    http::{Client, Config},
};

fn main() -> Result<(), Box<dyn Error>> {
    let wanted = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "KikitaWoWWhoFilter".into());
    let mut addons = catalog::parse(include_str!("../data/addons.json"))?;
    addons.retain(|a| a.folder == wanted);
    let client = Client::new(Config::default());
    let (installed, bundled) = (BTreeMap::new(), BTreeMap::new());
    let request = Request {
        addons: &addons,
        client: catalog::LEGACY_CLIENT,
        installed: &installed,
        bundled: &bundled,
        max_parallel: 4,
        now: SystemTime::now(),
    };
    let cancel = Cancel::default();
    let outcomes = check(
        &client,
        &Endpoints::default(),
        &request,
        &mut Cache::default(),
        &cancel,
    );
    for outcome in outcomes {
        println!("{outcome:?}");
        let State::Install(candidate) = outcome.state else {
            continue;
        };
        let Source::Remote(url) = candidate.source else {
            continue;
        };
        let folder = std::env::temp_dir().join("kikita-net-example");
        let dest = folder.join(format!("{}.zip", outcome.folder));
        let _ = std::fs::remove_file(&dest);
        download::download(
            &client,
            &download::Request {
                sources: vec![url],
                dest: dest.clone(),
                sha256: candidate.sha256,
                size: candidate.size,
                max_size: 16 * 1024 * 1024,
            },
            &cancel,
            &mut |p| println!("{p:?}"),
        )?;
        println!("проверено: {} байт", std::fs::metadata(&dest)?.len());
        std::fs::remove_file(&dest)?;
    }
    Ok(())
}
