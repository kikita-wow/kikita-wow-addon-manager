//! Случаи «Запуск и папка игры».

mod common;

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::time::Duration;

use common::*;
use kikita_game::detect::{Previous, Probe, check_previous, probe, resolve};
use kikita_game::fsops::FsOps;
use kikita_game::platform::Process;
use kikita_game::running::{RunState, run_state, wait_until_closed};
use kikita_game::search::{Event, Options, Source, search, spawn};
use kikita_game::{Error, LEGACY_ID, settings};

fn find(fake: &Fake, options: &Options) -> Vec<(Source, std::path::PathBuf)> {
    let summary = search(fake, &wotlk(), options, &no_cancel(), |_, _| {});
    summary.found.into_iter().map(|(s, f)| (s, f.dir)).collect()
}

#[test]
fn z01_single_game_found_once() {
    let t = Temp::new();
    let game = make_game(&t.0.join("games/wow"));
    let fake = Fake {
        registry: vec![game.clone()],
        shortcuts: vec![game.join("Wow.exe")],
        drives: vec![t.0.clone()],
        ..Fake::default()
    };
    assert_eq!(find(&fake, &Options::default()), [(Source::Registry, game)]);
}

#[test]
fn z02_several_games_in_order_of_sources() {
    let t = Temp::new();
    let [previous, running, registry, shortcut, disk] =
        ["a", "b", "c", "d", "e"].map(|n| make_game(&t.0.join(n)));
    let fake = Fake {
        registry: vec![registry.clone()],
        shortcuts: vec![shortcut.join("Launcher/start.exe")],
        drives: vec![t.0.clone()],
        ..Fake::default()
    };
    fake.run("Wow.exe", Some(running.join("Wow.exe")));
    let options = Options {
        previous: vec![previous.clone()],
        ..Options::default()
    };
    assert_eq!(
        find(&fake, &options),
        [
            (Source::Previous, previous),
            (Source::Running, running),
            (Source::Registry, registry),
            (Source::Shortcut, shortcut),
            (Source::Disk, disk),
        ]
    );
}

#[test]
fn z03_nothing_found() {
    let t = Temp::new();
    write(&t.0.join("World of Warcraft/Wow.exe"), "VER 3.3.5");
    let fake = Fake {
        drives: vec![t.0.clone()],
        ..Fake::default()
    };
    assert!(find(&fake, &Options::default()).is_empty());
}

#[test]
fn z04_wrong_folder_is_corrected_one_level() {
    let t = Temp::new();
    let game = make_game(&t.0.join("outer/game"));
    let fake = Fake::default();
    for chosen in [
        game.clone(),
        game.join("Data"),
        game.join("Wow.exe"),
        t.0.join("outer"),
    ] {
        let found = resolve(&fake, &wotlk(), &chosen).unwrap();
        assert_eq!(found[0].dir, game, "{chosen:?}");
    }
    assert!(matches!(
        resolve(&fake, &wotlk(), &t.0),
        Err(Error::NotGame { .. })
    ));
}

#[test]
fn z05_other_version_is_reported() {
    let t = Temp::new();
    let game = make_game_for(&t.0.join("tbc"), &wotlk(), "Wow.exe", "VER 2.4.3");
    let fake = Fake::default();
    assert_eq!(
        probe(&fake, &wotlk(), &game),
        Probe::WrongVersion((2, 4, 3))
    );
    assert!(matches!(
        resolve(&fake, &wotlk(), &game),
        Err(Error::WrongVersion {
            found: (2, 4, 3),
            ..
        })
    ));
    let (spec, p) = (spec(), package(&t.0, "1.0.0"));
    let client = wotlk();
    assert!(matches!(
        installer(&client, &fake).install(request(&game, &spec, &p), &no_cancel()),
        Err(Error::WrongVersion { .. })
    ));
    assert!(!game.join("Interface").exists());
}

#[test]
fn z06_moved_folder_is_searched_again() {
    let t = Temp::new();
    let old = make_game(&t.0.join("old"));
    let new = t.0.join("new");
    fs::rename(&old, &new).unwrap();
    let fake = Fake {
        drives: vec![t.0.clone()],
        ..Fake::default()
    };
    assert_eq!(check_previous(&fake, &wotlk(), &old), Previous::Missing);
    let options = Options {
        previous: vec![old],
        ..Options::default()
    };
    assert_eq!(find(&fake, &options), [(Source::Disk, new)]);
}

#[test]
fn z07_unavailable_drive_is_not_missing() {
    let t = Temp::new();
    let fake = Fake {
        offline: vec![t.0.join("disk")],
        ..Fake::default()
    };
    assert_eq!(
        check_previous(&fake, &wotlk(), &t.0.join("disk/wow")),
        Previous::DriveUnavailable
    );
}

#[test]
fn z08_linked_game_folder_opens_real_path() {
    let t = Temp::new();
    let game = make_game(&t.0.join("real"));
    let link = t.0.join("link");
    link_dir(&link, &game);
    let fake = Fake::default();
    assert_eq!(resolve(&fake, &wotlk(), &link).unwrap()[0].dir, game);
    let (spec, p) = (spec(), package(&t.0, "1.0.0"));
    let client = wotlk();
    installer(&client, &fake)
        .install(request(&link, &spec, &p), &no_cancel())
        .unwrap();
    assert!(game.join("Interface/AddOns/KikitaTest/Core.lua").is_file());
}

#[test]
fn z08_link_inside_game_is_unsafe() {
    let t = Temp::new();
    let game = make_game(&t.0.join("game"));
    fs::create_dir_all(t.0.join("outside")).unwrap();
    link_dir(&game.join("Interface"), &t.0.join("outside"));
    let (fake, spec, p) = (Fake::default(), spec(), package(&t.0, "1.0.0"));
    let client = wotlk();
    assert!(matches!(
        installer(&client, &fake).install(request(&game, &spec, &p), &no_cancel()),
        Err(Error::UnsafePath { .. })
    ));
    assert_eq!(fs::read_dir(t.0.join("outside")).unwrap().count(), 0);
}

#[test]
fn z10_damaged_settings_are_copied() {
    let t = Temp::new();
    write(&t.0.join("settings.json"), "{ damaged");
    let loaded = settings::load(&FsOps::default(), &t.0).unwrap();
    assert!(loaded.settings.installs.is_empty());
    assert_eq!(
        fs::read_to_string(loaded.damaged.unwrap()).unwrap(),
        "{ damaged"
    );
}

#[test]
fn z10_old_and_newer_settings() {
    let t = Temp::new();
    write(&t.0.join("settings.json"), r#"{"game":"X","other":1}"#);
    let loaded = settings::load(&FsOps::default(), &t.0).unwrap();
    assert_eq!(loaded.settings.installs[0].client, LEGACY_ID);
    assert_eq!(loaded.settings.selected, Some(0));
    settings::save(&FsOps::default(), &t.0, &loaded.settings).unwrap();
    let again = settings::load(&FsOps::default(), &t.0).unwrap().settings;
    assert_eq!(again.installs, loaded.settings.installs);
    assert_eq!(again.extra["other"], 1);

    write(&t.0.join("settings.json"), r#"{"format":99}"#);
    assert!(matches!(
        settings::load(&FsOps::default(), &t.0),
        Err(Error::NewerSettings { format: 99 })
    ));
}

#[test]
fn z11_unwritable_program_folder() {
    let t = Temp::new();
    // Вместо папки без прав — файл: писать «внутрь» нельзя.
    write(&t.0.join("program"), "");
    let user = t.0.join("user");
    assert_eq!(settings::choose_dir(&t.0.join("program"), &user), user);
    assert_eq!(settings::choose_dir(&t.0, &user), t.0);
    assert_eq!(fs::read_dir(&t.0).unwrap().count(), 1);
}

#[test]
fn z13_renamed_folder_and_exe() {
    let t = Temp::new();
    let game = make_game_for(&t.0.join("Мой сервер"), &wotlk(), "Server.exe", "VER 3.3.5");
    write(&game.join("Launcher.exe"), "VER 1.0.0");
    let found = resolve(&Fake::default(), &wotlk(), &game).unwrap();
    assert_eq!(found[0].exe, game.join("Server.exe"));
    assert!(!found[0].by_name);
}

#[test]
fn z13_exe_without_version_only_by_standard_name() {
    let t = Temp::new();
    let named = make_game_for(&t.0.join("a"), &wotlk(), "Wow.exe", "");
    let other = make_game_for(&t.0.join("b"), &wotlk(), "Play.exe", "");
    let fake = Fake::default();
    assert!(matches!(
        probe(&fake, &wotlk(), &named),
        Probe::Game(f) if f.by_name
    ));
    assert_eq!(probe(&fake, &wotlk(), &other), Probe::NotGame);
}

#[test]
fn z14_renamed_running_game() {
    let t = Temp::new();
    let game = make_game_for(&t.0.join("g"), &wotlk(), "Server.exe", "VER 3.3.5");
    let other = make_game(&t.0.join("other"));
    let client = wotlk();
    let fake = Fake::default();
    let state = || run_state(&fake, &client, &game);

    assert_eq!(state(), RunState::NotRunning);
    fake.run("Server.exe", Some(game.join("Server.exe")));
    assert_eq!(state(), RunState::Running(7));
    // Игра из другой папки не мешает.
    fake.run("Wow.exe", Some(other.join("Wow.exe")));
    assert_eq!(state(), RunState::NotRunning);
    // Путь не отдали, но имя совпадает с EXE игры: считаем запущенной.
    fake.run("server.EXE", None);
    assert_eq!(state(), RunState::Unknown);
    fake.run("System", None);
    assert_eq!(state(), RunState::NotRunning);
    *fake.processes.lock().unwrap() = Err(kikita_game::platform::PlatformError::Unsupported);
    assert_eq!(state(), RunState::Unknown);
    assert!(state().blocks());
}

#[test]
fn z14_install_refused_while_renamed_game_runs() {
    let t = Temp::new();
    let game = make_game_for(&t.0.join("g"), &wotlk(), "Server.exe", "VER 3.3.5");
    let (fake, spec, p) = (Fake::default(), spec(), package(&t.0, "1.0.0"));
    fake.run("Server.exe", Some(game.join("Server.exe")));
    let client = wotlk();
    assert_eq!(
        installer(&client, &fake)
            .install(request(&game, &spec, &p), &no_cancel())
            .unwrap_err(),
        Error::GameRunning { pid: Some(7) }
    );
    assert!(!game.join("Interface").exists());
}

#[test]
fn u03_waits_for_the_game_to_close() {
    let t = Temp::new();
    let game = make_game(&t.0.join("g"));
    let client = wotlk();
    let fake = Arc::new(Fake::default());
    fake.run("Wow.exe", Some(game.join("Wow.exe")));
    let closer = fake.clone();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        closer.close();
    });
    let poll = Duration::from_millis(5);
    assert!(wait_until_closed(
        &*fake,
        &client,
        &game,
        &no_cancel(),
        poll
    ));
    thread.join().unwrap();
    *fake.processes.lock().unwrap() = Ok(vec![Process {
        pid: 1,
        name: "Wow.exe".into(),
        exe: None,
    }]);
    let cancel = AtomicBool::new(true);
    assert!(!wait_until_closed(&*fake, &client, &game, &cancel, poll));
}

#[test]
fn z15_background_search_reports_immediately_and_cancels() {
    let t = Temp::new();
    let first = make_game(&t.0.join("first"));
    let fake = Fake {
        registry: vec![first.clone()],
        drives: vec![t.0.clone()],
        ..Fake::default()
    };
    let handle = spawn(Arc::new(fake), wotlk(), Options::default());
    let wait = Duration::from_secs(10);
    assert!(matches!(
        handle.events.recv_timeout(wait),
        Ok(Event::Found(Source::Registry, f)) if f.dir == first
    ));
    assert!(matches!(
        handle.events.recv_timeout(wait),
        Ok(Event::Finished(_))
    ));
    handle.join();

    // Отмена из обработчика первой находки останавливает поиск.
    let cancel = AtomicBool::new(false);
    let second = make_game(&t.0.join("second"));
    let fake = Fake {
        registry: vec![first, second],
        ..Fake::default()
    };
    let (tx, rx) = channel();
    let summary = search(&fake, &wotlk(), &Options::default(), &cancel, |_, f| {
        tx.send(f.dir.clone()).unwrap();
        cancel.store(true, Ordering::Relaxed);
    });
    assert!(summary.cancelled);
    assert_eq!(rx.try_iter().count(), 1);
}

#[test]
fn z15_time_depth_and_links_are_limited() {
    let t = Temp::new();
    make_game(&t.0.join("disk/1/2/3"));
    let outside = make_game(&t.0.join("outside"));
    link_dir(&t.0.join("disk/link"), &outside);
    let fake = Fake {
        drives: vec![t.0.join("disk")],
        ..Fake::default()
    };
    let with = |max_depth| Options {
        max_depth,
        ..Options::default()
    };
    assert!(find(&fake, &with(2)).is_empty());
    assert_eq!(find(&fake, &with(3)).len(), 1);

    let none = Options {
        time_limit: Duration::ZERO,
        ..Options::default()
    };
    let summary = search(&fake, &wotlk(), &none, &no_cancel(), |_, _| {});
    assert!(summary.timed_out && summary.found.is_empty());
}

#[cfg(windows)]
#[test]
fn windows_reads_real_file_version() {
    use kikita_game::platform::{Platform, System};
    let exe = std::path::PathBuf::from(std::env::var_os("ComSpec").unwrap());
    assert!(System.file_version(&exe).unwrap().is_some());
    let t = Temp::new();
    write(&t.0.join("empty.exe"), "");
    assert_eq!(System.file_version(&t.0.join("empty.exe")).unwrap(), None);
    assert!(System.free_space(&t.0).unwrap() > 0);
    assert!(System.volume_present(&t.0));
    let processes = System.processes().unwrap();
    assert!(
        processes
            .iter()
            .any(|p| p.pid == std::process::id() && p.exe.is_some())
    );
}

#[test]
fn registry_value_may_point_to_exe() {
    let t = Temp::new();
    let game = make_game(&t.0.join("wow"));
    let fake = Fake {
        registry: vec![game.join("Wow.exe")],
        ..Fake::default()
    };
    assert_eq!(find(&fake, &Options::default()), [(Source::Registry, game)]);
}

#[test]
fn z14_process_path_that_does_not_open() {
    let t = Temp::new();
    let game = make_game(&t.0.join("g"));
    let fake = Fake::default();
    let state = || run_state(&fake, &wotlk(), &game);
    // Игру запустили с subst-диска, которого программа не видит.
    fake.run("Wow.exe", Some(t.0.join("absent/Wow.exe")));
    assert_eq!(state(), RunState::Unknown);
    fake.run("other.exe", Some(t.0.join("absent/other.exe")));
    assert_eq!(state(), RunState::NotRunning);
}

/// Завершает только процесс, запущенный тестом.
struct Started(std::process::Child);
impl Drop for Started {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(windows)]
#[test]
fn z14_real_renamed_process() {
    use kikita_game::platform::{Platform, System};
    use std::process::{Command, Stdio};
    let t = Temp::new();
    let shell = std::path::PathBuf::from(std::env::var_os("ComSpec").unwrap());
    let game = make_game_for(&t.0.join("Long game folder"), &wotlk(), "x.exe", "");
    let exe = game.join("Renamed server.exe");
    fs::copy(&shell, &exe).unwrap();
    let mut client = wotlk();
    client.exe_version = System.file_version(&exe).unwrap().unwrap();
    let link = t.0.join("link");
    link_dir(&link, &game);
    assert_eq!(run_state(&System, &client, &game), RunState::NotRunning);

    let short = Command::new(&shell)
        .args([
            "/C",
            "for",
            "%I",
            "in",
            "(*server.exe)",
            "do",
            "@echo",
            "%~sI",
        ])
        .current_dir(&game)
        .output()
        .unwrap();
    let short = String::from_utf8_lossy(&short.stdout).trim().to_string();
    println!("короткий путь: {short}");
    for path in [exe, link.join("Renamed server.exe"), short.into()] {
        let child = Command::new(&path)
            .arg("/K")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let child = Started(child);
        for dir in [&game, &link] {
            assert_eq!(
                run_state(&System, &client, dir),
                RunState::Running(child.0.id()),
                "{path:?}"
            );
        }
    }

    // EXE переименовали, пока игра открыта.
    let exe = game.join("Renamed server.exe");
    let child = Command::new(&exe)
        .arg("/K")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let _child = Started(child);
    fs::rename(&exe, game.join("moved.exe")).unwrap();
    assert!(run_state(&System, &client, &game).blocks());
}

/// Не тест: этот же файл под именем игры, который просто ждёт.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "запускается из z14_real_process_on_linux"]
fn sleeper() {
    std::thread::sleep(Duration::from_secs(60));
}

#[cfg(target_os = "linux")]
#[test]
fn z14_real_process_on_linux() {
    use kikita_game::platform::System;
    use std::os::unix::process::CommandExt;
    use std::process::Command;
    use std::time::Instant;
    const SLEEP: [&str; 3] = ["--ignored", "--exact", "sleeper"];
    let t = Temp::new();
    let game = make_game(&t.0.join("g"));
    let other = make_game(&t.0.join("other"));
    let own = std::env::current_exe().unwrap();
    fs::copy(&own, game.join("Wow.exe")).unwrap();
    let state = |dir| run_state(&System, &wotlk(), dir);
    // В первые мгновения путь ещё не виден: состояние честно неизвестно.
    let until = |dir, wanted: RunState| {
        let end = Instant::now() + Duration::from_secs(10);
        while state(dir) != wanted && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(state(dir), wanted);
    };
    assert_eq!(state(&game), RunState::NotRunning);

    let start = || {
        Command::new(game.join("Wow.exe"))
            .args(SLEEP)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    };
    let child = Started(start());
    assert!(state(&game).blocks());
    until(&other, RunState::NotRunning);
    assert!(state(&game).blocks());
    drop(child);
    assert_eq!(state(&game), RunState::NotRunning);

    // Закончилась, но родитель этого ещё не заметил.
    let mut child = start();
    child.kill().unwrap();
    until(&game, RunState::NotRunning);
    child.wait().unwrap();

    // Как под Wine: загрузчик другой, имя игры только в cmdline.
    let child = Command::new(&own)
        .arg0(r"C:\Games\WoW\Wow.exe")
        .args(SLEEP)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let _child = Started(child);
    until(&game, RunState::Unknown);
}
