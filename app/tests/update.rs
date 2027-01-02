//! Сквозная проверка самообновления настоящей программой: временная копия EXE,
//! поддельная игра, свой подписанный каталог на местном сервере и настоящий перезапуск.
//! Только отладочная сборка: свой ключ и метку версии принимает лишь она.
#![cfg(all(windows, debug_assertions))]

#[path = "../../crates/net/tests/common/mod.rs"]
mod server;

use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use kikita_net::publish;
use server::{Folder, Reply, Server};
use sha2::{Digest, Sha256};

const ADDON: &str = "KikitaWoWWhoFilter";
const WINDOW: Duration = Duration::from_secs(90);

fn addon_zip(version: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, text) in [
        (
            format!("{ADDON}/{ADDON}.toc"),
            format!("## Interface: 30300\n## Version: {version}\nCore.lua\n"),
        ),
        (format!("{ADDON}/Core.lua"), "-- new".into()),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn record(kind: &str, id: &str, version: &str, url: String, body: &[u8]) -> String {
    let sha: String = Sha256::digest(body)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let platform = match kind {
        "program" => format!(
            r#","platform":"{}-{}""#,
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
        _ => String::new(),
    };
    format!(
        r#"{{"kind":"{kind}","id":"{id}","version":"{version}","url":"{url}","size":{},"sha256":"{sha}"{platform}}}"#,
        body.len()
    )
}

fn wait(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + WINDOW;
    while !ready() {
        assert!(Instant::now() < deadline, "не дождались: {what}");
        thread::sleep(Duration::from_millis(100));
    }
}

fn version_of(game: &Path) -> Option<String> {
    let toc = fs::read_to_string(
        game.join("Interface/AddOns")
            .join(ADDON)
            .join(format!("{ADDON}.toc")),
    )
    .ok()?;
    toc.lines()
        .find_map(|l| l.strip_prefix("## Version: "))
        .map(str::to_string)
}

/// Старая программа нажимает «Обновить всё»; `mark` — что за новая версия скачана.
fn scenario(mark: &str) -> (Folder, PathBuf, Vec<u8>, Vec<u8>) {
    let root = Folder::new();
    let (app, game, data) = (
        root.0.join("программа"),
        root.0.join("game"),
        root.0.join("data"),
    );
    for dir in [&app, &game.join("Data"), &data] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(game.join("Data/common.MPQ"), "").unwrap();
    fs::write(game.join("Wow.exe"), "").unwrap();
    let old_addon = game.join("Interface/AddOns").join(ADDON);
    fs::create_dir_all(&old_addon).unwrap();
    fs::write(
        old_addon.join(format!("{ADDON}.toc")),
        "## Interface: 30300\n## Version: 0.0.1\n",
    )
    .unwrap();

    let exe = app.join("Kikita Manager.exe");
    let old = fs::read(env!("CARGO_BIN_EXE_KikitaWoWAddonManager")).unwrap();
    let mut new = old.clone();
    /* переход с последней выпущенной версии */
    let mut old = old;
    old.extend_from_slice(b"\nKKVERSION:0.4.2");
    fs::write(&exe, &old).unwrap();
    new.extend_from_slice(format!("\nKKVERSION:{mark}").as_bytes());
    let zip = addon_zip("9.9.9");

    let key = root.0.join("test.key");
    let public = publish::keygen(&key).unwrap();
    let served: std::sync::Arc<std::sync::Mutex<Vec<u8>>> = Default::default();
    let (catalog, program, addon) = (served.clone(), new.clone(), zip.clone());
    let server = Server::start(move |seen| match seen.path.as_str() {
        "/versions.json" => Reply::new(200, catalog.lock().unwrap().clone()),
        "/app.exe" => Reply::new(200, program.clone()),
        "/who.zip" => Reply::new(200, addon.clone()),
        _ => Reply::new(404, Vec::new()),
    });
    let text = format!(
        r#"{{"format":1,"serial":1,"date":1,"products":[{},{}]}}"#,
        record(
            "program",
            "kikita-wow-addon-manager",
            "1.0.0",
            format!("{}/app.exe", server.url),
            &new
        ),
        record(
            "addon",
            ADDON,
            "9.9.9",
            format!("{}/who.zip", server.url),
            &zip
        ),
    );
    *served.lock().unwrap() = publish::sign(&text, &[&key]).unwrap();
    let sources = root.0.join("sources.json");
    fs::write(
        &sources,
        format!(
            r#"{{"catalog":["{}/versions.json"],"keys":["{public}"],"api_fallback":false}}"#,
            server.url
        ),
    )
    .unwrap();

    let mut first = Command::new(&exe)
        .args(["--real", "--game"])
        .arg(&game)
        .arg("--data")
        .arg(&data)
        .arg("--sources")
        .arg(&sources)
        .args(["--demo", "update-all", "--exit-after", "25000"])
        .spawn()
        .unwrap();
    wait("выход старой программы", || {
        first.try_wait().unwrap().is_some()
    });
    wait("аддон после перезапуска", || {
        version_of(&game).as_deref() == Some("9.9.9")
    });
    wait("журнал замены убран", || {
        !app.join("Kikita Manager.update.json").exists()
            && !app.join("Kikita Manager.relaunch.json").exists()
    });
    let requests = server.requests();
    assert!(requests.iter().any(|r| r.path == "/app.exe"));
    (root, exe, old, new)
}

/// Перезапущенная программа закрывается сама по `--exit-after`: ждём, пока отпустит EXE.
fn closed(root: &Folder, exe: &Path) {
    wait("выход новой программы", || {
        fs::File::options().append(true).open(exe).is_ok()
            && fs::File::options()
                .write(true)
                .open(root.0.join("data/instance.lock"))
                .is_ok_and(|f| f.try_lock().is_ok())
    });
    thread::sleep(Duration::from_millis(500));
}

#[test]
fn the_program_updates_restarts_and_finishes_the_queue() {
    let (root, exe, _, new) = scenario("1.0.0");
    assert!(fs::read(&exe).unwrap() == new, "на месте новая версия");
    assert!(!root.0.join("data/update-queue.json").exists());
    assert!(
        !exe.with_file_name("Kikita Manager.relaunch.json").exists(),
        "аргументы прочитаны и забыты"
    );
    closed(&root, &exe);
}

#[test]
fn a_new_version_that_does_not_open_is_rolled_back_and_addons_still_update() {
    let (root, exe, old, _) = scenario("crash");
    assert!(fs::read(&exe).unwrap() == old, "прежняя версия вернулась");
    assert_eq!(
        fs::read_to_string(exe.with_file_name("Kikita Manager.update.failed")).unwrap(),
        "1.0.0"
    );
    closed(&root, &exe);
}
