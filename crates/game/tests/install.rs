//! Случаи «Установка».

mod common;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common::*;
use kikita_game::fsops::{Fault, FsOps, Op};
use kikita_game::{AddonState, ArchiveError, Client, Error, Installer, Recovered};

type Snapshot = std::collections::BTreeMap<String, Vec<u8>>;

struct World {
    t: Temp,
    game: PathBuf,
    fake: Fake,
    client: Client,
}

impl World {
    fn new() -> Self {
        let t = Temp::new();
        let game = make_game(&t.0.join("game"));
        Self {
            t,
            game,
            fake: Fake::default(),
            client: wotlk(),
        }
    }
    fn installer(&self) -> Installer<'_> {
        installer(&self.client, &self.fake)
    }
    fn hooked(&self, hook: impl Fn(Op, &Path) -> Fault + Send + Sync + 'static) -> Installer<'_> {
        let mut installer = self.installer();
        installer.fs = FsOps::with_hook(Arc::new(hook));
        installer
    }
    fn install(&self, installer: &Installer<'_>, version: &str) -> Result<(), Error> {
        let (spec, p) = (spec(), package(&self.t.0, version));
        installer
            .install(request(&self.game, &spec, &p), &no_cancel())
            .map(|_| ())
    }
    fn addon(&self) -> PathBuf {
        self.game.join("Interface").join("AddOns").join(FOLDER)
    }
    fn work(&self) -> PathBuf {
        self.game.join("Interface").join(".kikita")
    }
    /// Ставит 1.0.0 и записывает данные «из игры».
    fn with_old() -> Self {
        let world = Self::new();
        world.install(&world.installer(), "1.0.0").unwrap();
        fs::write(world.addon().join("State.lua"), STATE).unwrap();
        world
    }
    fn backups(&self) -> usize {
        fs::read_dir(self.work().join("backups").join(FOLDER)).map_or(0, |d| d.count())
    }
    fn clean(&self) {
        assert!(!self.work().join("journal.json").exists(), "журнал остался");
        let staging = fs::read_dir(self.work().join("staging")).map_or(0, |d| d.count());
        assert_eq!(staging, 0, "staging остался");
    }
}

/// Эталоны: прежняя и новая версии.
fn references() -> (Snapshot, Snapshot) {
    let world = World::with_old();
    let old = snapshot(&world.addon());
    world.install(&world.installer(), "2.0.0").unwrap();
    let new = snapshot(&world.addon());
    assert_ne!(old, new);
    assert!(new["State.lua"].ends_with(format!("{STATE}\n").as_bytes()));
    (old, new)
}

#[derive(Clone, Copy, Debug)]
enum Failure {
    /// Отказывает только одна операция.
    Once,
    /// Питание пропало: начиная с этой операции не выполняется ничего.
    Power,
}

/// Хук, отказывающий на операции номер `at`. Второе значение — счётчик операций.
fn failing(at: usize, failure: Failure) -> (FsOps, Arc<AtomicUsize>) {
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let hook = move |_: Op, _: &Path| {
        let n = seen.fetch_add(1, Ordering::SeqCst);
        let error = || io::Error::other("сбой");
        match failure {
            _ if n == at => Fault::Torn(error()),
            Failure::Power if n > at => Fault::Fail(error()),
            _ => Fault::Pass,
        }
    };
    (FsOps::with_hook(Arc::new(hook)), count)
}

/// Обрывает установку на каждой операции и проверяет результат.
fn every_step(failure: Failure, had_previous: bool) -> usize {
    let (old, new) = references();
    let old = if had_previous { old } else { Snapshot::new() };
    for at in 0.. {
        let world = if had_previous {
            World::with_old()
        } else {
            World::new()
        };
        let settings = snapshot(&world.game.join("WTF"));
        let mut installer = world.installer();
        let (fs_ops, count) = failing(at, failure);
        installer.fs = fs_ops;
        let result = world.install(&installer, "2.0.0");
        let reached = count.load(Ordering::SeqCst) > at;
        let context = format!("{failure:?}, шаг {at}, {result:?}");
        // При одиночном отказе версия цела сразу, без перезапуска.
        let good = |s: &Snapshot| {
            *s == old
                || (had_previous && *s == new)
                || (!had_previous && s.contains_key("Core.lua"))
        };
        if matches!(failure, Failure::Once) {
            assert!(good(&snapshot(&world.addon())), "{context}");
        }
        world.installer().recover(&world.game).unwrap();
        let after = snapshot(&world.addon());
        if had_previous {
            assert!(
                after == old || after == new,
                "{context}: {:?}",
                after.keys()
            );
        } else {
            let mut expected = new.clone();
            // Без прежней версии State.lua берётся из сборки.
            expected.insert("State.lua".into(), b"State = nil".to_vec());
            assert!(after.is_empty() || after == expected, "{context}");
        }
        if result.is_ok() {
            assert!(after.contains_key("Core.lua"), "{context}");
            assert_ne!(after, old, "{context}");
        }
        assert_eq!(settings, snapshot(&world.game.join("WTF")), "{context}");
        world.clean();
        // После восстановления обновление проходит.
        world.install(&world.installer(), "2.0.0").unwrap();
        if !reached {
            return at;
        }
    }
    unreachable!()
}

#[test]
fn u11_power_loss_after_every_step_update() {
    assert!(every_step(Failure::Power, true) > 10);
}

#[test]
fn u11_power_loss_after_every_step_fresh() {
    assert!(every_step(Failure::Power, false) > 8);
}

#[test]
fn u11_every_single_failure_update() {
    assert!(every_step(Failure::Once, true) > 10);
}

#[test]
fn u11_every_single_failure_fresh() {
    assert!(every_step(Failure::Once, false) > 8);
}

#[test]
fn u11_power_loss_again_during_recovery() {
    let (old, new) = references();
    for first in 0.. {
        let mut done = false;
        for second in 0.. {
            let world = World::with_old();
            let mut installer = world.installer();
            let (ops, count) = failing(first, Failure::Power);
            installer.fs = ops;
            let _ = world.install(&installer, "2.0.0");
            done = count.load(Ordering::SeqCst) <= first;

            let (ops, recovery) = failing(second, Failure::Power);
            installer.fs = ops;
            let _ = installer.recover(&world.game);
            world.installer().recover(&world.game).unwrap();
            let after = snapshot(&world.addon());
            assert!(after == old || after == new, "{first}/{second}");
            world.clean();
            if recovery.load(Ordering::SeqCst) <= second {
                break;
            }
        }
        if done {
            break;
        }
    }
}

/// Обрывает питание перед заменой новой версии.
fn lose_power_before_swap(world: &World) {
    let dead = AtomicBool::new(false);
    let installer = world.hooked(move |op, path| {
        let staged =
            path.components().any(|c| c.as_os_str() == "staging") && path.ends_with(FOLDER);
        if (op == Op::Rename && staged) || dead.load(Ordering::SeqCst) {
            dead.store(true, Ordering::SeqCst);
            return Fault::Fail(io::Error::other("питание"));
        }
        Fault::Pass
    });
    assert!(world.install(&installer, "2.0.0").is_err());
    assert!(!world.addon().exists(), "прежняя уже отодвинута");
}

#[test]
fn z12_next_launch_completes_replacement() {
    let (_, new) = references();
    let world = World::with_old();
    lose_power_before_swap(&world);
    assert_eq!(
        world.installer().recover(&world.game).unwrap(),
        Recovered::Completed {
            folder: FOLDER.into()
        }
    );
    assert_eq!(snapshot(&world.addon()), new);
    world.clean();
}

#[test]
fn z12_recovery_waits_for_the_game() {
    let world = World::with_old();
    lose_power_before_swap(&world);
    world.fake.run("Wow.exe", Some(world.game.join("Wow.exe")));
    assert!(matches!(
        world.installer().recover(&world.game),
        Err(Error::GameRunning { .. })
    ));
    assert!(!world.addon().exists());
    world.fake.close();
    world.installer().recover(&world.game).unwrap();
    assert!(world.addon().exists());
}

#[test]
fn z12_damaged_journal_is_set_aside() {
    let world = World::with_old();
    write(&world.work().join("journal.json"), "{");
    assert!(matches!(
        world.installer().recover(&world.game),
        Err(Error::Recovery { .. })
    ));
    assert_eq!(
        world.installer().recover(&world.game).unwrap(),
        Recovered::Nothing
    );
}

#[test]
fn u01_install_and_update() {
    let world = World::new();
    let installer = world.installer();
    let spec = spec();
    assert_eq!(
        installer.state(&world.game, &spec).unwrap(),
        AddonState::Missing
    );
    world.install(&installer, "1.0.0").unwrap();
    assert_eq!(world.backups(), 0);
    let p = package(&world.t.0, "2.0.0");
    let done = installer
        .install(request(&world.game, &spec, &p), &no_cancel())
        .unwrap();
    assert_eq!(done.previous.as_deref(), Some("1.0.0"));
    assert!(done.backup.unwrap().join("Core.lua").is_file());
    assert_eq!(
        installer.state(&world.game, &spec).unwrap(),
        AddonState::Installed {
            version: Some("2.0.0".into())
        }
    );
    world.clean();
}

#[test]
fn u02_one_failure_does_not_stop_others() {
    let world = World::new();
    let spec = spec();
    let good = package(&world.t.0, "1.0.0");
    let mut bad = package(&world.t.0, "3.0.0");
    bad.sha = "0".repeat(64);
    let results = world.installer().install_all(
        &[
            request(&world.game, &spec, &bad),
            request(&world.game, &spec, &good),
        ],
        &no_cancel(),
    );
    assert!(results[0].is_err() && results[1].is_ok());
}

#[test]
fn u04_game_opened_before_replacement() {
    let world = World::with_old();
    let old = snapshot(&world.addon());
    let fake = Arc::new(Fake::default());
    let (opened, exe) = (fake.clone(), world.game.join("Wow.exe"));
    let mut installer = installer(&world.client, &fake);
    installer.fs = FsOps::with_hook(Arc::new(move |op, path: &Path| {
        if op == Op::Write && path.ends_with("Core.lua") {
            opened.run("Wow.exe", Some(exe.clone()));
        }
        Fault::Pass
    }));
    assert_eq!(
        world.install(&installer, "2.0.0"),
        Err(Error::GameRunning { pid: Some(7) })
    );
    assert_eq!(snapshot(&world.addon()), old);
    world.clean();
}

#[test]
fn u04_started_replacement_is_finished() {
    let world = World::with_old();
    let fake = Arc::new(Fake::default());
    let (opened, exe) = (fake.clone(), world.game.join("Wow.exe"));
    let mut installer = installer(&world.client, &fake);
    installer.fs = FsOps::with_hook(Arc::new(move |op, path: &Path| {
        // Игру открыли уже после первого переименования.
        if op == Op::Rename && path.ends_with(Path::new("AddOns").join(FOLDER)) {
            opened.run("Wow.exe", Some(exe.clone()));
        }
        Fault::Pass
    }));
    world.install(&installer, "2.0.0").unwrap();
    assert!(
        fs::read_to_string(world.addon().join("Core.lua"))
            .unwrap()
            .contains("2.0.0")
    );
}

/// Отказ переименования прежней папки `times` раз с заданной ошибкой.
fn refuse_backup(world: &World, times: usize, code: i32) -> Installer<'_> {
    let seen = AtomicUsize::new(0);
    world.hooked(move |op, path| {
        if op == Op::Rename
            && path.ends_with(Path::new("AddOns").join(FOLDER))
            && seen.fetch_add(1, Ordering::SeqCst) < times
        {
            return Fault::Fail(io::Error::from_raw_os_error(code));
        }
        Fault::Pass
    })
}

/// «Отказано в доступе» этой системы.
const DENIED: i32 = if cfg!(windows) { 5 } else { 13 };

#[cfg(windows)]
#[test]
fn u07_busy_file_is_retried_then_reported() {
    let world = World::with_old();
    world
        .install(&refuse_backup(&world, 2, 32), "2.0.0")
        .unwrap();

    let world = World::with_old();
    let old = snapshot(&world.addon());
    assert!(matches!(
        world.install(&refuse_backup(&world, 9, 32), "2.0.0"),
        Err(Error::Busy { .. })
    ));
    assert_eq!(snapshot(&world.addon()), old);
    world.clean();
}

#[cfg(windows)]
#[test]
fn u07_really_open_file() {
    use std::os::windows::fs::OpenOptionsExt;
    let world = World::with_old();
    let old = snapshot(&world.addon());
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(world.addon().join("Core.lua"))
        .unwrap();
    assert!(matches!(
        world.install(&world.installer(), "2.0.0"),
        Err(Error::Busy { .. })
    ));
    drop(held);
    assert_eq!(snapshot(&world.addon()), old);
}

#[test]
fn u06_denied_while_folder_is_writable_means_busy() {
    let world = World::with_old();
    assert!(matches!(
        world.install(&refuse_backup(&world, 9, DENIED), "2.0.0"),
        Err(Error::Busy { .. })
    ));
}

#[test]
fn u06_no_permission() {
    let world = World::with_old();
    let installer = world.hooked(|op, _| {
        if op == Op::CreateDir {
            Fault::Fail(io::ErrorKind::PermissionDenied.into())
        } else {
            Fault::Pass
        }
    });
    assert!(matches!(
        world.install(&installer, "2.0.0"),
        Err(Error::NoPermission { .. })
    ));
}

#[test]
fn u08_bad_archives_change_nothing() {
    let world = World::with_old();
    let old = snapshot(&world.addon());
    let toc: &[u8] = b"## Interface: 30300\n## Version: 2.0.0\n";
    let other_interface: &[u8] = b"## Interface: 11200\n## Version: 2.0.0\n";
    let missing: &[u8] = b"## Interface: 30300\n## Version: 2.0.0\nNo.lua\n";
    let ok = ("KikitaTest/KikitaTest.toc", toc);
    type Case<'a> = (Vec<(&'a str, &'a [u8])>, fn(&ArchiveError) -> bool);
    let cases: Vec<Case<'_>> = vec![
        (vec![ok, ("../x.lua", b"")], |e| {
            matches!(e, ArchiveError::Path(_))
        }),
        (vec![ok, ("KikitaTest/../../x", b"")], |e| {
            matches!(e, ArchiveError::Path(_))
        }),
        (vec![ok, ("KikitaTest\\x", b"")], |e| {
            matches!(e, ArchiveError::Path(_))
        }),
        (vec![ok, ("KikitaTest/NUL.txt", b"")], |e| {
            matches!(e, ArchiveError::Path(_))
        }),
        (vec![ok, ("KikitaTest/C:/x", b"")], |e| {
            matches!(e, ArchiveError::Path(_))
        }),
        (vec![ok, ("KikitaTest/NUL .txt", b"")], |e| {
            matches!(e, ArchiveError::Path(_))
        }),
        (vec![ok, ("KikitaTest/COM¹.lua", b"")], |e| {
            matches!(e, ArchiveError::Path(_))
        }),
        (vec![ok, ("KikitaTest/Core.lua:ads", b"")], |e| {
            matches!(e, ArchiveError::Path(_))
        }),
        (vec![ok, ("KikitaTest/Lib /x", b"")], |e| {
            matches!(e, ArchiveError::Path(_))
        }),
        (vec![ok, ("KikitaTest/x.lua.", b"")], |e| {
            matches!(e, ArchiveError::Path(_))
        }),
        (
            vec![ok, ("KikitaTest/Lib/a", b""), ("KikitaTest/lib/b", b"")],
            |e| matches!(e, ArchiveError::Duplicate(_)),
        ),
        (
            vec![ok, ("KikitaTest/x", b""), ("KikitaTest/x/y", b"")],
            |e| matches!(e, ArchiveError::Duplicate(_)),
        ),
        (vec![ok, ("Other/x.lua", b"")], |e| {
            matches!(e, ArchiveError::Path(_))
        }),
        (
            vec![ok, ("KikitaTest/a", b""), ("KikitaTest/A", b"")],
            |e| matches!(e, ArchiveError::Duplicate(_)),
        ),
        (vec![("KikitaTest/x.lua", b"")], |e| {
            matches!(e, ArchiveError::MissingToc)
        }),
        (vec![("KikitaTest/KikitaTest.toc", other_interface)], |e| {
            matches!(e, ArchiveError::Interface { .. })
        }),
        (vec![("KikitaTest/KikitaTest.toc", missing)], |e| {
            matches!(e, ArchiveError::MissingFile(_))
        }),
    ];
    let spec = spec();
    let path = world.t.0.join("bad.zip");
    let check = |sha: String, version: &str, limit: Option<u64>| {
        let mut installer = world.installer();
        if let Some(limit) = limit {
            installer.limits.unpacked = limit;
        }
        let p = Package {
            path: path.clone(),
            sha,
            version: version.into(),
        };
        let result = installer.install(request(&world.game, &spec, &p), &no_cancel());
        assert_eq!(snapshot(&world.addon()), old);
        match result {
            Err(Error::BadArchive(e)) => e,
            other => panic!("{other:?}"),
        }
    };
    for (files, expected) in cases {
        let e = check(zip_of(&path, &files), "2.0.0", None);
        assert!(expected(&e), "{files:?}: {e:?}");
    }
    let sha = zip_of(&path, &[ok]);
    assert!(matches!(
        check(sha.clone(), "9.0.0", None),
        ArchiveError::Version { .. }
    ));
    assert_eq!(check("0".repeat(64), "2.0.0", None), ArchiveError::Checksum);
    assert_eq!(check(sha, "2.0.0", Some(4)), ArchiveError::TooLarge);
    write(&path, "not a zip");
    assert_eq!(check(sha_of(&path), "2.0.0", None), ArchiveError::Broken);

    let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    zip.add_symlink(
        "KikitaTest/link",
        "../..",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.finish().unwrap();
    assert!(matches!(
        check(sha_of(&path), "2.0.0", None),
        ArchiveError::Link(_)
    ));
    assert!(!world.game.join("Interface/x.lua").exists());
}

#[test]
fn u09_failed_replacement_restores_previous() {
    let world = World::with_old();
    let old = snapshot(&world.addon());
    let installer = world.hooked(|op, path| {
        if op == Op::Rename
            && path.ends_with(FOLDER)
            && path.components().any(|c| c.as_os_str() == "staging")
        {
            return Fault::Fail(io::Error::other("замена"));
        }
        Fault::Pass
    });
    assert!(matches!(
        world.install(&installer, "2.0.0"),
        Err(Error::Io { .. })
    ));
    assert_eq!(snapshot(&world.addon()), old);
    world.clean();
}

#[test]
fn u10_failed_rollback_keeps_copy_and_recovers() {
    let world = World::with_old();
    let renames = Mutex::new(false);
    // После того как прежняя отодвинута, все переименования отказывают.
    let installer = world.hooked(move |op, path| {
        if op != Op::Rename || path.extension().is_some_and(|e| e == "json") {
            return Fault::Pass;
        }
        let mut moved = renames.lock().unwrap();
        if *moved {
            return Fault::Fail(io::Error::other("замена"));
        }
        *moved = path.ends_with(Path::new("AddOns").join(FOLDER));
        Fault::Pass
    });
    let Err(Error::RollbackFailed { backup, .. }) = world.install(&installer, "2.0.0") else {
        panic!("ожидался сбой отката");
    };
    assert!(backup.join("Core.lua").is_file());
    world.installer().recover(&world.game).unwrap();
    assert!(world.addon().join("Core.lua").is_file());
    assert!(backup.join("Core.lua").is_file());
    world.clean();
}

#[test]
fn u12_cancel_before_replacement() {
    let world = World::with_old();
    let old = snapshot(&world.addon());
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let installer = world.hooked(move |op, path| {
        if op == Op::Write && path.ends_with("Core.lua") {
            flag.store(true, Ordering::SeqCst);
        }
        Fault::Pass
    });
    let (spec, p) = (spec(), package(&world.t.0, "2.0.0"));
    assert_eq!(
        installer
            .install(request(&world.game, &spec, &p), &cancel)
            .unwrap_err(),
        Error::Cancelled
    );
    assert_eq!(snapshot(&world.addon()), old);
    world.clean();
}

#[test]
fn u13_hand_edited_addon_is_copied() {
    let world = World::with_old();
    write(&world.addon().join("mine.lua"), "моё");
    world.install(&world.installer(), "2.0.0").unwrap();
    let copy = fs::read_dir(world.work().join("backups").join(FOLDER))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(
        fs::read_to_string(copy.join(FOLDER).join("mine.lua")).unwrap(),
        "моё"
    );
}

#[test]
fn u13_damaged_preserved_file_is_set_aside_and_update_goes_on() {
    for bad in ["os.execute()", "", "KikitaWoWVoice_State = { key = \"F"] {
        let world = World::with_old();
        fs::write(world.addon().join("State.lua"), bad).unwrap();
        let (spec, p) = (spec(), package(&world.t.0, "2.0.0"));
        let done = world
            .installer()
            .install(request(&world.game, &spec, &p), &no_cancel())
            .unwrap();
        assert_eq!(done.damaged.len(), 1, "{bad:?}");
        assert_eq!(fs::read_to_string(&done.damaged[0]).unwrap(), bad);
        let now = fs::read_to_string(world.addon().join("State.lua")).ok();
        assert_ne!(now.as_deref(), Some(bad));
        let backup = done.backup.unwrap();
        assert_eq!(fs::read_to_string(backup.join("State.lua")).unwrap(), bad);
        world.clean();
    }
}

#[test]
fn u14_changed_during_install_is_read_again() {
    let world = World::with_old();
    let state = world.addon().join("State.lua");
    let writes = AtomicUsize::new(0);
    let source = state.clone();
    let installer = world.hooked(move |op, path| {
        // Первая запись в staging — из архива, вторая — перенос: тут меняем источник.
        if op == Op::Write
            && path.ends_with("State.lua")
            && writes.fetch_add(1, Ordering::SeqCst) == 1
        {
            fs::write(&source, "State = { stamp = 9 }").unwrap();
        }
        Fault::Pass
    });
    world.install(&installer, "2.0.0").unwrap();
    assert!(fs::read_to_string(state).unwrap().contains("stamp = 9"));
}

#[test]
fn u14_constantly_changing_data_is_reported() {
    let world = World::with_old();
    let writes = AtomicUsize::new(0);
    let source = world.addon().join("State.lua");
    let installer = world.hooked(move |op, path| {
        let n = writes.load(Ordering::SeqCst);
        if op == Op::Write && path.ends_with("State.lua") {
            writes.store(n + 1, Ordering::SeqCst);
            if n > 0 {
                fs::write(&source, format!("State = {{ stamp = {n} }}")).unwrap();
            }
        }
        Fault::Pass
    });
    assert!(matches!(
        world.install(&installer, "2.0.0"),
        Err(Error::AddonModified { .. })
    ));
}

#[test]
fn u15_incomplete_addon_is_restored() {
    let world = World::with_old();
    let (installer, spec) = (world.installer(), spec());
    fs::remove_file(world.addon().join("Lib/Util.lua")).unwrap();
    assert_eq!(
        installer.state(&world.game, &spec).unwrap(),
        AddonState::Incomplete
    );
    world.install(&installer, "1.0.0").unwrap();
    assert!(matches!(
        installer.state(&world.game, &spec).unwrap(),
        AddonState::Installed { .. }
    ));
}

#[test]
fn u16_settings_are_never_touched() {
    let world = World::new();
    let before = snapshot(&world.game.join("WTF"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let installer = world.hooked(move |_, path| {
        log.lock().unwrap().push(path.to_path_buf());
        Fault::Pass
    });
    for version in ["1.0.0", "2.0.0"] {
        world.install(&installer, version).unwrap();
    }
    assert_eq!(before, snapshot(&world.game.join("WTF")));
    let wtf = world.game.join("WTF");
    assert!(seen.lock().unwrap().iter().all(|p| !p.starts_with(&wtf)));
}

#[test]
fn u17_keeps_three_own_copies() {
    let world = World::new();
    let backups = world.work().join("backups").join(FOLDER);
    for v in 1..=6 {
        world
            .install(&world.installer(), &format!("{v}.0.0"))
            .unwrap();
    }
    assert_eq!(world.backups(), 3);
    let mut versions: Vec<String> = fs::read_dir(&backups)
        .unwrap()
        .map(|e| fs::read_to_string(e.unwrap().path().join(FOLDER).join("Core.lua")).unwrap())
        .collect();
    versions.sort();
    assert_eq!(
        versions,
        ["-- core 3.0.0", "-- core 4.0.0", "-- core 5.0.0"]
    );
}

#[test]
fn u17_foreign_folders_and_links_survive() {
    let world = World::new();
    let backups = world.work().join("backups").join(FOLDER);
    let outside = world.t.0.join("outside");
    write(&outside.join("keep"), "важное");
    write(&backups.join("0-manual/file"), "чужое");
    let previous_program = world.game.join("Interface/.KikitaBackups/old/State.lua");
    write(&previous_program, STATE);
    write(&backups.join("1-fake/backup.json"), "{}");
    link_dir(&backups.join("0-link"), &outside);
    for v in 1..=6 {
        world
            .install(&world.installer(), &format!("{v}.0.0"))
            .unwrap();
        // Ссылка внутри самого аддона: в копиях удаляется только она.
        if !world.addon().join("ext").exists() {
            link_dir(&world.addon().join("ext"), &outside);
        }
    }
    assert!(previous_program.is_file());
    assert!(outside.join("keep").is_file());
    assert!(backups.join("0-manual/file").is_file());
    assert!(backups.join("1-fake/backup.json").is_file());
    assert!(backups.join("0-link").exists());
    assert_eq!(world.backups(), 6);
}

#[test]
fn u18_long_cyrillic_paths_with_spaces() {
    let t = Temp::new();
    let long = "Очень длинная папка с пробелами ".repeat(3);
    let game = make_game(&t.0.join(long.trim()).join(long.trim()).join("Игра"));
    assert!(game.to_string_lossy().chars().count() > 200);
    let (fake, spec, client) = (Fake::default(), spec(), wotlk());
    let installer = installer(&client, &fake);
    for version in ["1.0.0", "2.0.0"] {
        let p = package(&t.0, version);
        installer
            .install(request(&game, &spec, &p), &no_cancel())
            .unwrap();
    }
    assert!(
        game.join("Interface/AddOns/KikitaTest/Lib/Util.lua")
            .is_file()
    );
}

#[test]
fn c10_not_enough_space() {
    let world = World::with_old();
    *world.fake.free.lock().unwrap() = Ok(10);
    assert!(matches!(
        world.install(&world.installer(), "2.0.0"),
        Err(Error::NoSpace {
            need: Some(_),
            free: Some(10),
            ..
        })
    ));
}

#[test]
fn c11_space_ends_during_write() {
    let world = World::with_old();
    let old = snapshot(&world.addon());
    let installer = world.hooked(|op, path| {
        if op == Op::Write && path.ends_with("Core.lua") {
            Fault::Torn(io::ErrorKind::StorageFull.into())
        } else {
            Fault::Pass
        }
    });
    assert!(matches!(
        world.install(&installer, "2.0.0"),
        Err(Error::NoSpace { .. })
    ));
    assert_eq!(snapshot(&world.addon()), old);
    world.clean();
}

#[test]
fn second_operation_is_refused() {
    let world = World::with_old();
    let lock = fs::File::open(world.work().join("lock")).unwrap();
    lock.lock().unwrap();
    assert_eq!(
        world.install(&world.installer(), "2.0.0"),
        Err(Error::AnotherOperation)
    );
}

#[test]
fn bad_addon_description_is_refused() {
    let world = World::new();
    let mut bad = spec();
    bad.folder = "..".into();
    let p = package(&world.t.0, "1.0.0");
    assert_eq!(
        world
            .installer()
            .install(request(&world.game, &bad, &p), &no_cancel())
            .unwrap_err(),
        Error::BadSpec
    );
}

/// Единственный элемент папки копий.
fn only_copy(world: &World) -> PathBuf {
    let copies = fs::read_dir(world.work().join("backups").join(FOLDER)).unwrap();
    let copies: Vec<PathBuf> = copies.map(|e| e.unwrap().path()).collect();
    assert_eq!(copies.len(), 1, "{copies:?}");
    copies[0].clone()
}

fn core(world: &World) -> String {
    fs::read_to_string(world.addon().join("Core.lua")).unwrap()
}

/// Voice пишет State.lua вместе с папкой, даже если её только что отодвинули.
#[test]
fn u05_voice_recreates_folder_during_replacement() {
    let world = World::with_old();
    let state = world.addon().join("State.lua");
    let done = AtomicBool::new(false);
    let installer = world.hooked(move |op, path| {
        let staged = path.components().any(|c| c.as_os_str() == "staging");
        if op == Op::Rename && staged && !done.swap(true, Ordering::SeqCst) {
            write(&state, "State = { stamp = 8 }");
        }
        Fault::Pass
    });
    world.install(&installer, "2.0.0").unwrap();
    assert!(core(&world).contains("2.0.0"));
    assert!(only_copy(&world).join(FOLDER).join("Core.lua").is_file());
    world.clean();
}

#[test]
fn u05_voice_recreates_folder_before_recovery() {
    let (_, new) = references();
    let world = World::with_old();
    lose_power_before_swap(&world);
    write(&world.addon().join("State.lua"), "State = { stamp = 8 }");
    world.installer().recover(&world.game).unwrap();
    assert_eq!(snapshot(&world.addon()), new);
    world.clean();
}

#[test]
fn u14_change_right_before_replacement_is_not_lost() {
    let world = World::with_old();
    let state = world.addon().join("State.lua");
    let source = state.clone();
    let done = AtomicBool::new(false);
    let installer = world.hooked(move |op, path| {
        // Пометка копии пишется уже после переноса данных.
        if op == Op::Write
            && path.ends_with("backup.json.tmp")
            && !done.swap(true, Ordering::SeqCst)
        {
            fs::write(&source, "State = { stamp = 9 }").unwrap();
        }
        Fault::Pass
    });
    world.install(&installer, "2.0.0").unwrap();
    assert!(core(&world).contains("2.0.0"));
    assert!(fs::read_to_string(state).unwrap().contains("stamp = 9"));
    world.clean();
}

#[test]
fn z12_damaged_journal_during_replacement_returns_previous() {
    let world = World::with_old();
    let old = snapshot(&world.addon());
    lose_power_before_swap(&world);
    fs::write(world.work().join("journal.json"), "{").unwrap();
    assert!(matches!(
        world.installer().recover(&world.game),
        Err(Error::Recovery { journal }) if journal.is_file()
    ));
    assert_eq!(
        world.installer().recover(&world.game).unwrap(),
        Recovered::RolledBack {
            folder: FOLDER.into()
        }
    );
    assert_eq!(snapshot(&world.addon()), old);
    world.clean();
}

fn journal(tx: &str, folder: &str, phase: &str) -> String {
    format!(
        r#"{{"format":1,"tx":"{tx}","folder":"{folder}","phase":"{phase}","had_previous":true}}"#
    )
}

#[test]
fn z12_journal_without_files_does_not_block_forever() {
    let world = World::new();
    write(
        &world.work().join("journal.json"),
        &journal("1", FOLDER, "swap"),
    );
    assert!(matches!(
        world.installer().recover(&world.game),
        Err(Error::Recovery { .. })
    ));
    world.install(&world.installer(), "1.0.0").unwrap();
}

#[test]
fn z12_planted_journal_touches_nothing_foreign() {
    let world = World::with_old();
    write(&world.work().join("backups/manual.txt"), "x");
    write(
        &world
            .work()
            .join("backups")
            .join(FOLDER)
            .join("manual/mine.txt"),
        "моё",
    );
    let files = || {
        let mut files = snapshot(&world.game);
        files.retain(|name, _| !name.contains("journal"));
        files
    };
    let before = files();
    for (tx, folder) in [
        ("..", FOLDER),
        ("1", ".."),
        ("../../..", FOLDER),
        ("1", r"..\\..\\WTF"),
        ("C:", FOLDER),
        ("manual", FOLDER),
    ] {
        for phase in ["staging", "swap", "abort"] {
            write(
                &world.work().join("journal.json"),
                &journal(tx, folder, phase),
            );
            let _ = world.installer().recover(&world.game);
            assert_eq!(files(), before, "{tx} {folder} {phase}");
        }
    }
}

#[test]
fn u17_fresh_copy_survives_wrong_clock() {
    let world = World::with_old();
    let backups = world.work().join("backups").join(FOLDER);
    // Копии «из будущего»: часы потом перевели назад.
    for n in 1..=4 {
        let id = format!("9999999999999999999{n}");
        let marker =
            format!(r#"{{"created_by":"kikita-game","format":1,"id":"{id}","folder":"{FOLDER}"}}"#);
        write(&backups.join(&id).join("backup.json"), &marker);
        write(&backups.join(&id).join(FOLDER).join("Core.lua"), "x");
    }
    let (spec, p) = (spec(), package(&world.t.0, "2.0.0"));
    let done = world
        .installer()
        .install(request(&world.game, &spec, &p), &no_cancel())
        .unwrap();
    assert!(done.backup.unwrap().join("Core.lua").is_file());
    assert_eq!(world.backups(), 3);
}

#[test]
fn several_addons_after_interrupted_one() {
    let world = World::with_old();
    lose_power_before_swap(&world);
    let other = kikita_game::AddonSpec::new("Other", "Other.toc");
    let path = world.t.0.join("other.zip");
    let sha = zip_of(
        &path,
        &[(
            "Other/Other.toc",
            b"## Interface: 30300\n## Version: 1.0.0\n",
        )],
    );
    let p = Package {
        path,
        sha,
        version: "1.0.0".into(),
    };
    world
        .installer()
        .install(request(&world.game, &other, &p), &no_cancel())
        .unwrap();
    assert!(core(&world).contains("2.0.0"));
    assert!(world.addon().with_file_name("Other").is_dir());
    world.clean();
}

#[test]
fn removal_handles_read_only_and_does_not_follow_links() {
    let t = Temp::new();
    write(&t.0.join("outside/keep"), "важное");
    write(&t.0.join("tree/deep/locked"), "x");
    let locked = t.0.join("tree/deep/locked");
    let mut rights = fs::metadata(&locked).unwrap().permissions();
    rights.set_readonly(true);
    fs::set_permissions(&locked, rights).unwrap();
    link_dir(&t.0.join("tree/deep/link"), &t.0.join("outside"));
    link_dir(&t.0.join("top"), &t.0.join("outside"));
    FsOps::default().remove_tree(&t.0.join("tree")).unwrap();
    FsOps::default().remove_tree(&t.0.join("top")).unwrap();
    assert!(!t.0.join("tree").exists() && !t.0.join("top").exists());
    assert!(t.0.join("outside/keep").is_file());
}

#[test]
fn u08_wrong_declared_sizes() {
    let world = World::new();
    let path = world.t.0.join("bomb.zip");
    let toc: &[u8] = b"## Interface: 30300\n## Version: 1.0.0\n";
    let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in [
        ("KikitaTest/KikitaTest.toc", toc),
        ("KikitaTest/zero", &vec![0; 40 << 20]),
    ] {
        zip.start_file(name, options).unwrap();
        io::Write::write_all(&mut zip, data).unwrap();
    }
    zip.finish().unwrap();
    let honest = fs::read(&path).unwrap();
    // Второй заголовок центрального каталога, поле размера распакованного.
    let at = honest.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap() + 24;
    for (size, expected) in [
        (40u32 << 20, ArchiveError::TooLarge),
        (10, ArchiveError::Broken),
    ] {
        let mut data = honest.clone();
        data[at..at + 4].copy_from_slice(&size.to_le_bytes());
        fs::write(&path, &data).unwrap();
        let (spec, p) = (
            spec(),
            Package {
                path: path.clone(),
                sha: sha_of(&path),
                version: "1.0.0".into(),
            },
        );
        assert_eq!(
            world
                .installer()
                .install(request(&world.game, &spec, &p), &no_cancel())
                .unwrap_err(),
            Error::BadArchive(expected)
        );
    }
}
