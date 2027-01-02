//! Удаление. Всё — во временных папках, созданных тестом.

mod common;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use common::{Fake, Temp, link_dir, make_game, wotlk, write};
use kikita_game::Retry;
use kikita_game::fsops::{Fault, FsOps, Op};
use kikita_game::uninstall::{
    DataRoot, Outcome, Outside, Plan, Product, Progress, Reason, Request, Step, Uninstaller,
    installed, needed_by, plan, removal_set,
};

const OURS: [&str; 3] = ["KikitaWoWWhoFilter", "KikitaWoWUI", "KikitaWoWVoiceInput"];
const OLD_VOICE: &str = "KikitaWoWVoice";
/// Чужие с похожими именами.
const FOREIGN: [&str; 3] = ["KikitaWoWWhoFilterPlus", "KikitaWoWUI_Skins", "KikitaMyOwn"];

struct World {
    temp: Temp,
    game: PathBuf,
    data: PathBuf,
    voice: PathBuf,
    /// Всё, что после удаления обязано остаться нетронутым.
    keep: Vec<PathBuf>,
    ours: Vec<PathBuf>,
}

impl World {
    fn new() -> World {
        let temp = Temp::new();
        let game = make_game(&temp.0.join("game"));
        let data = temp.0.join("data");
        let voice = temp.0.join("voice");
        let mut keep = vec![game.join("Wow.exe"), game.join("Data/common.MPQ")];
        let mut ours = Vec::new();
        let addons = game.join("Interface/AddOns");
        for folder in OURS.iter().chain([&OLD_VOICE]) {
            for file in [format!("{folder}.toc"), "Lib/deep/a.lua".into()] {
                let path = addons.join(folder).join(file);
                write(&path, "ours");
                ours.push(path);
            }
        }
        for folder in FOREIGN {
            let path = addons.join(folder).join("x.lua");
            write(&path, "foreign");
            keep.push(path);
        }
        for owner in [
            "WTF/Account/FIRST",
            "WTF/Account/FIRST/Realm/Hero",
            "WTF/Account/FIRST/Realm/Alt",
            "WTF/Account/SECOND",
            "WTF/Account/SECOND/Other realm/Бард",
        ] {
            let dir = game.join(owner).join("SavedVariables");
            for name in ["KikitaWoWWhoFilter", "KikitaWoWUI", OLD_VOICE] {
                for ext in ["lua", "lua.bak"] {
                    let path = dir.join(format!("{name}.{ext}"));
                    write(&path, "ours");
                    ours.push(path);
                }
            }
            for name in [
                "KikitaWoWWhoFilterPlus.lua",
                "KikitaMyOwn.lua.bak",
                "Blizzard.lua",
                "KikitaWoWUI.lua.old",
            ] {
                let path = dir.join(name);
                write(&path, "foreign");
                keep.push(path);
            }
        }
        let config = game.join("WTF/Config.wtf");
        write(&config, "SET x");
        keep.push(config);

        let work = game.join("Interface/.kikita");
        let tx = "00000000000000000001-1-1";
        let copy = work.join("backups/KikitaWoWUI").join(tx);
        write(
            &copy.join("backup.json"),
            &format!(
                r#"{{"created_by":"kikita-game","format":1,"id":"{tx}","folder":"KikitaWoWUI"}}"#
            ),
        );
        write(&copy.join("KikitaWoWUI/old.lua"), "old");
        ours.extend([copy.join("backup.json"), copy.join("KikitaWoWUI/old.lua")]);
        for file in [
            work.join("journal.json"),
            work.join("lock"),
            work.join("staging/2/KikitaWoWUI/new.lua"),
        ] {
            write(&file, r#"{"folder":"KikitaWoWUI"}"#);
            ours.push(file);
        }
        /* копии программы 0.4.2 и чужое рядом */
        for file in [
            ".KikitaBackups/KikitaWoWUI-77-123/a.lua",
            ".KikitaBackups/KikitaWoWWhoFilter-removed-7-9/a.lua",
            ".kikita-stage-5-5/download",
        ] {
            let path = game.join("Interface").join(file);
            write(&path, "old");
            ours.push(path);
        }
        for file in [
            ".KikitaBackups/KikitaWoWUI-my-own/a.lua",
            ".KikitaBackups/other.txt",
            ".kikita-stage-mine/a",
            ".kikita/backups/KikitaWoWUI/manual/note.txt",
        ] {
            let path = game.join("Interface").join(file);
            write(&path, "foreign");
            keep.push(path);
        }

        for file in [
            "settings.json",
            "settings.json.damaged-1",
            "queue.json",
            "releases.json",
            "theme.txt",
            "downloads/KikitaWoWUI-1.0.0.zip",
        ] {
            write(&data.join(file), "ours");
            ours.push(data.join(file));
        }
        for file in ["mine.txt", "downloads/photo.jpg", "sub/settings.json"] {
            write(&data.join(file), "foreign");
            keep.push(data.join(file));
        }
        for file in ["models/ru/model.bin", "model/old.bin"] {
            write(&voice.join(file), "12345");
            ours.push(voice.join(file));
        }
        write(&voice.join("config.json"), "voice");
        keep.push(voice.join("config.json"));
        World {
            temp,
            game,
            data,
            voice,
            keep,
            ours,
        }
    }

    fn request(&self) -> Request {
        Request {
            games: vec![(self.game.clone(), wotlk())],
            folders: OURS
                .iter()
                .chain([&OLD_VOICE])
                .map(ToString::to_string)
                .collect(),
            settings: true,
            whole: true,
            data: vec![
                DataRoot {
                    step: Step::Data,
                    dir: self.data.clone(),
                    files: [
                        "settings.json.*",
                        "queue.json",
                        "releases.json",
                        "theme.txt",
                    ]
                    .map(String::from)
                    .to_vec(),
                    dirs: vec![(
                        "downloads".into(),
                        OURS.iter().map(|f| format!("{f}-")).collect(),
                    )],
                    last: vec!["settings.json".into()],
                    remove_dir: true,
                },
                DataRoot {
                    step: Step::Models,
                    dir: self.voice.clone(),
                    files: Vec::new(),
                    dirs: vec![
                        ("models".into(), vec![String::new()]),
                        ("model".into(), vec![String::new()]),
                    ],
                    last: Vec::new(),
                    remove_dir: true,
                },
            ],
        }
    }

    fn foreign_intact(&self) {
        for path in &self.keep {
            assert!(path.is_file(), "пропало чужое: {}", path.display());
        }
    }

    fn assert_clean(&self) {
        for path in &self.ours {
            assert!(!path.exists(), "осталось: {}", path.display());
        }
        self.foreign_intact();
        for folder in OURS.iter().chain([&OLD_VOICE]) {
            assert!(!self.game.join("Interface/AddOns").join(folder).exists());
        }
    }
}

fn quick(platform: &Fake) -> Uninstaller<'_> {
    let mut u = Uninstaller::new(platform);
    u.retry = Retry {
        attempts: 2,
        delay: Duration::ZERO,
    };
    u.poll = Duration::from_millis(5);
    u
}

fn run(u: &Uninstaller<'_>, plan: &Plan) -> Outcome {
    u.run(plan, &[], &AtomicBool::new(false), &mut |_| {})
}

/// Отказ на путях, оканчивающихся на `end`.
fn failing(end: &'static str, error: fn() -> io::Error) -> FsOps {
    FsOps::with_hook(Arc::new(move |op, path: &Path| {
        let ours = matches!(op, Op::RemoveFile | Op::RemoveDir) && path.ends_with(end);
        if ours {
            Fault::Fail(error())
        } else {
            Fault::Pass
        }
    }))
}

fn denied() -> io::Error {
    io::Error::from(io::ErrorKind::PermissionDenied)
}

#[test]
fn plan_is_exact_and_reads_only() {
    let w = World::new();
    let platform = Fake::default();
    let plan = plan(&platform, &w.request());
    let listed: Vec<&PathBuf> = plan.items.iter().map(|i| &i.path).collect();
    for path in &w.ours {
        assert!(listed.contains(&path), "нет в плане: {}", path.display());
        assert!(path.exists(), "план ничего не удаляет");
    }
    for path in &w.keep {
        assert!(!listed.contains(&path), "чужое в плане: {}", path.display());
    }
    assert!(plan.left.is_empty(), "{:?}", plan.left);
    assert_eq!(plan.size(Step::Models), 10);
    for step in [
        Step::Copies,
        Step::Addons,
        Step::Settings,
        Step::Models,
        Step::Data,
    ] {
        assert!(plan.has(step), "{step:?}");
    }
    assert!(!plan.has(Step::Passwords));
}

#[test]
fn removes_ours_and_only_ours() {
    let w = World::new();
    let platform = Fake::default();
    let request = w.request();
    let outcome = run(&quick(&platform), &plan(&platform, &request));
    assert!(outcome.left.is_empty(), "{:?}", outcome.left);
    assert!(outcome.removed >= w.ours.len());
    w.assert_clean();
    /* повтор ничего не ломает и не находит */
    let again = plan(&platform, &request);
    assert!(
        !again.has(Step::Addons) && !again.has(Step::Settings) && !again.has(Step::Data),
        "{:?}",
        again.items
    );
    assert!(run(&quick(&platform), &again).left.is_empty());
    w.foreign_intact();
}

#[test]
fn links_are_neither_followed_nor_removed() {
    let w = World::new();
    let outside = w.temp.0.join("outside");
    let treasure = [
        outside.join("inside/treasure.txt"),
        outside.join("whole/KikitaWoWUI.toc"),
        outside.join("acc/SavedVariables/KikitaWoWUI.lua"),
        outside.join("models/big.bin"),
        outside.join("copies/KikitaWoWUI-1-1/a.lua"),
    ];
    for path in &treasure {
        write(path, "mine");
    }
    let addons = w.game.join("Interface/AddOns");
    /* внутри нашего аддона, вместо нашего аддона, вместо аккаунта, внутри моделей */
    link_dir(
        &addons.join("KikitaWoWWhoFilter/Lib/link"),
        &outside.join("inside"),
    );
    fs::remove_dir_all(addons.join("KikitaWoWVoiceInput")).unwrap();
    link_dir(&addons.join("KikitaWoWVoiceInput"), &outside.join("whole"));
    link_dir(&w.game.join("WTF/Account/LINKED"), &outside.join("acc"));
    link_dir(&w.voice.join("models/linked"), &outside.join("models"));
    fs::remove_dir_all(w.game.join("Interface/.KikitaBackups")).unwrap();
    link_dir(
        &w.game.join("Interface/.KikitaBackups"),
        &outside.join("copies"),
    );
    let platform = Fake::default();
    let outcome = run(&quick(&platform), &plan(&platform, &w.request()));
    for path in &treasure {
        assert!(path.is_file(), "ушли по ссылке: {}", path.display());
    }
    let links: Vec<&PathBuf> = outcome
        .left
        .iter()
        .filter(|l| l.reason == Reason::Link)
        .map(|l| &l.path)
        .collect();
    assert_eq!(links.len(), 5, "{:?}", outcome.left);
    for link in links {
        assert!(fs::symlink_metadata(link).is_ok(), "ссылка на месте");
    }
    assert!(!addons.join("KikitaWoWUI").exists(), "остальное удалено");
    assert!(
        outcome
            .left
            .iter()
            .all(|l| matches!(l.reason, Reason::Link | Reason::Kept)),
        "{:?}",
        outcome.left
    );
}

#[test]
fn link_instead_of_interface_or_addons_is_refused() {
    for part in ["Interface", "Interface/AddOns", "WTF"] {
        let w = World::new();
        let moved = w.temp.0.join("moved");
        let from: PathBuf = w.game.join(part).components().collect();
        fs::rename(&from, &moved).unwrap();
        link_dir(&from, &moved);
        let platform = Fake::default();
        let outcome = run(&quick(&platform), &plan(&platform, &w.request()));
        assert!(
            outcome.left.iter().any(|l| l.reason == Reason::Link),
            "{part}: {:?}",
            outcome.left
        );
        let kept = match part {
            "Interface" => moved.join("AddOns/KikitaWoWUI/KikitaWoWUI.toc"),
            "Interface/AddOns" => moved.join("KikitaWoWUI/KikitaWoWUI.toc"),
            _ => moved.join("Account/FIRST/SavedVariables/KikitaWoWUI.lua"),
        };
        assert!(kept.is_file(), "{part}");
    }
}

#[test]
fn link_appearing_after_the_plan_is_not_followed() {
    let w = World::new();
    let platform = Fake::default();
    let plan = plan(&platform, &w.request());
    let folder = w.game.join("Interface/AddOns/KikitaWoWUI");
    let moved = w.temp.0.join("moved");
    fs::rename(&folder, &moved).unwrap();
    link_dir(&folder, &moved);
    let outcome = run(&quick(&platform), &plan);
    assert!(moved.join("Lib/deep/a.lua").is_file());
    assert!(outcome.left.iter().any(|l| l.reason == Reason::Link));
}

#[test]
fn paths_outside_roots_are_refused() {
    let w = World::new();
    let platform = Fake::default();
    let mut plan = plan(&platform, &w.request());
    let victim = w.temp.0.join("victim.txt");
    write(&victim, "mine");
    let game_exe = w.game.join("Wow.exe");
    let dotted = w.data.join("..").join("victim.txt");
    /* подменяем пути в настоящих записях плана */
    let files: Vec<usize> = (0..plan.items.len())
        .filter(|&i| plan.items[i].step == Step::Data && plan.items[i].size > 0)
        .take(2)
        .collect();
    plan.items[files[0]].path = victim.clone();
    plan.items[files[1]].path = dotted;
    let first = plan
        .items
        .iter()
        .position(|i| i.step == Step::Addons)
        .unwrap();
    plan.items[first].path = w.game.clone();
    let outcome = run(&quick(&platform), &plan);
    assert!(victim.is_file() && game_exe.is_file());
    assert_eq!(
        outcome
            .left
            .iter()
            .filter(|l| l.reason == Reason::OutsideRoot)
            .count(),
        3,
        "{:?}",
        outcome.left
    );
}

#[test]
fn catalog_names_with_paths_are_ignored() {
    let w = World::new();
    let platform = Fake::default();
    let mut request = w.request();
    request.folders = vec!["..".into(), "../..".into(), "a/b".into(), String::new()];
    let outcome = run(&quick(&platform), &plan(&platform, &request));
    assert!(outcome.removed > 0);
    w.foreign_intact();
    assert!(
        w.game
            .join("Interface/AddOns/KikitaWoWUI/KikitaWoWUI.toc")
            .is_file()
    );
}

#[test]
fn busy_and_denied_do_not_stop_others_and_retry_finishes() {
    for (end, error, expected) in [
        (
            "KikitaWoWWhoFilter/Lib/deep/a.lua",
            denied as fn() -> io::Error,
            Reason::Denied,
        ),
        ("models/ru/model.bin", denied, Reason::Denied),
    ] {
        let w = World::new();
        let platform = Fake::default();
        let mut broken = quick(&platform);
        broken.fs = failing(end, error);
        let request = w.request();
        let outcome = run(&broken, &plan(&platform, &request));
        assert!(
            outcome
                .left
                .iter()
                .any(|l| l.reason == expected && l.path.ends_with(end)),
            "{:?}",
            outcome.left
        );
        assert!(
            outcome
                .left
                .iter()
                .all(|l| l.reason == expected || l.reason == Reason::Kept),
            "папки над занятым файлом не повторяются в списке: {:?}",
            outcome.left
        );
        assert!(!w.game.join("Interface/AddOns/KikitaWoWUI").exists());
        assert!(!w.data.join("theme.txt").exists(), "остальное удалено");
        assert!(w.data.join("settings.json").is_file(), "нужен для повтора");
        let again = run(&quick(&platform), &plan(&platform, &request));
        assert!(again.left.is_empty(), "{:?}", again.left);
        w.assert_clean();
    }
}

#[cfg(windows)]
#[test]
fn really_open_file_is_reported_busy() {
    use std::os::windows::fs::OpenOptionsExt;
    let w = World::new();
    let platform = Fake::default();
    let held = w.game.join("Interface/AddOns/KikitaWoWUI/Lib/deep/a.lua");
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&held)
        .unwrap();
    let request = w.request();
    let outcome = run(&quick(&platform), &plan(&platform, &request));
    assert!(
        outcome
            .left
            .iter()
            .any(|l| l.reason == Reason::Busy && l.path == held),
        "{:?}",
        outcome.left
    );
    assert!(
        !w.game
            .join("Interface/AddOns/KikitaWoWUI/KikitaWoWUI.toc")
            .exists(),
        "TOC уходит первым: половину аддона игра не загрузит"
    );
    drop(file);
    let again = run(&quick(&platform), &plan(&platform, &request));
    assert!(again.left.is_empty(), "{:?}", again.left);
    w.assert_clean();
}

#[test]
fn new_file_in_our_folder_is_reported_not_deleted() {
    let w = World::new();
    let platform = Fake::default();
    let request = w.request();
    let old = plan(&platform, &request);
    let late = w.game.join("Interface/AddOns/KikitaWoWUI/late.lua");
    write(&late, "late");
    let outcome = run(&quick(&platform), &old);
    assert!(late.is_file());
    assert!(
        outcome.left.iter().any(|l| l.reason == Reason::NotEmpty),
        "{:?}",
        outcome.left
    );
    assert!(
        run(&quick(&platform), &plan(&platform, &request))
            .left
            .is_empty()
    );
    w.assert_clean();
}

/// Гибель процесса после каждого удаления: повтор доводит, чужое цело.
#[test]
fn death_after_every_step_then_retry() {
    for stop_after in 0.. {
        let w = World::new();
        let platform = Fake::default();
        let request = w.request();
        let done = Arc::new(AtomicUsize::new(0));
        let mut dying = quick(&platform);
        let seen = done.clone();
        dying.fs = FsOps::with_hook(Arc::new(move |_, _: &Path| {
            if seen.fetch_add(1, Ordering::SeqCst) >= stop_after {
                Fault::Fail(io::Error::other("обрыв"))
            } else {
                Fault::Pass
            }
        }));
        let first = run(&dying, &plan(&platform, &request));
        w.foreign_intact();
        /* пока что-то осталось, список игр не потерян */
        if w.ours.iter().any(|p| p.starts_with(&w.game) && p.exists()) {
            assert!(w.data.join("settings.json").is_file(), "{stop_after}");
        }
        let again = run(&quick(&platform), &plan(&platform, &request));
        assert!(again.left.is_empty(), "{stop_after}: {:?}", again.left);
        w.assert_clean();
        if first.left.is_empty() {
            assert!(stop_after > 20);
            break;
        }
    }
}

#[test]
fn waits_for_the_game_and_can_be_cancelled_untouched() {
    let w = World::new();
    let platform = Fake::default();
    platform.run("Wow.exe", Some(w.game.join("Wow.exe")));
    let plan = plan(&platform, &w.request());
    let u = quick(&platform);
    let stop = AtomicBool::new(false);
    let outcome = u.run(&plan, &[], &stop, &mut |p| {
        assert_eq!(p, Progress::Waiting);
        stop.store(true, Ordering::SeqCst);
    });
    assert!(outcome.untouched && outcome.removed == 0);
    assert!(w.ours.iter().all(|p| p.exists()));

    let mut steps = Vec::new();
    let outcome = u.run(&plan, &[], &AtomicBool::new(false), &mut |p| {
        if p == Progress::Waiting {
            assert!(w.ours.iter().all(|p| p.exists()), "до закрытия не трогаем");
            platform.close();
        }
        steps.push(p);
    });
    assert!(outcome.left.is_empty());
    assert_eq!(steps[0], Progress::Waiting);
    assert_eq!(steps[1], Progress::Step(Step::Copies));
    w.assert_clean();
}

#[test]
fn game_opened_midway_pauses_until_closed() {
    let w = World::new();
    let platform = Fake::default();
    let plan = plan(&platform, &w.request());
    let exe = w.game.join("Wow.exe");
    let steps = Mutex::new(Vec::new());
    let outcome = quick(&platform).run(&plan, &[], &AtomicBool::new(false), &mut |p| {
        steps.lock().unwrap().push(p);
        match p {
            Progress::Step(Step::Addons) if !steps.lock().unwrap().contains(&Progress::Waiting) => {
                platform.run("Wow.exe", Some(exe.clone()));
            }
            Progress::Waiting => platform.close(),
            _ => {}
        }
    });
    assert!(steps.lock().unwrap().contains(&Progress::Waiting));
    assert!(outcome.left.is_empty(), "{:?}", outcome.left);
    w.assert_clean();
}

#[test]
fn running_installer_and_offline_drive_are_reported() {
    let w = World::new();
    let platform = Fake::default();
    let lock = fs::OpenOptions::new()
        .write(true)
        .open(w.game.join("Interface/.kikita/lock"))
        .unwrap();
    lock.try_lock().unwrap();
    let request = w.request();
    let outcome = run(&quick(&platform), &plan(&platform, &request));
    assert!(
        outcome
            .left
            .iter()
            .any(|l| l.reason == Reason::AnotherOperation)
    );
    assert!(
        w.game
            .join("Interface/AddOns/KikitaWoWUI/KikitaWoWUI.toc")
            .is_file()
    );
    assert!(w.data.join("settings.json").is_file());
    drop(lock);

    let offline = Fake {
        offline: vec![w.game.clone()],
        ..Fake::default()
    };
    let outcome = run(&quick(&offline), &plan(&offline, &request));
    assert!(
        outcome
            .left
            .iter()
            .any(|l| l.reason == Reason::Unavailable && l.path == w.game)
    );
    assert!(w.data.join("settings.json").is_file(), "игра не забыта");
}

#[test]
fn one_addon_keeps_settings_unless_asked() {
    for settings in [false, true] {
        let w = World::new();
        let platform = Fake::default();
        let request = Request {
            folders: vec!["KikitaWoWUI".into()],
            settings,
            whole: false,
            data: Vec::new(),
            ..w.request()
        };
        let outcome = run(&quick(&platform), &plan(&platform, &request));
        assert!(outcome.left.is_empty(), "{:?}", outcome.left);
        let interface = w.game.join("Interface");
        assert!(!interface.join("AddOns/KikitaWoWUI").exists());
        assert!(
            !interface.join(".kikita/journal.json").exists(),
            "не вернётся"
        );
        assert!(!interface.join(".kikita/staging/2").exists());
        assert!(interface.join(".kikita/lock").is_file());
        assert!(
            interface
                .join("AddOns/KikitaWoWWhoFilter/Lib/deep/a.lua")
                .is_file()
        );
        assert!(
            interface
                .join(".KikitaBackups/KikitaWoWWhoFilter-removed-7-9/a.lua")
                .is_file()
        );
        for name in ["KikitaWoWUI.lua", "KikitaWoWUI.lua.bak"] {
            let path = w
                .game
                .join("WTF/Account/FIRST/Realm/Hero/SavedVariables")
                .join(name);
            assert_eq!(path.is_file(), !settings, "{name}");
        }
        assert!(
            w.game
                .join("WTF/Account/SECOND/SavedVariables/KikitaWoWWhoFilter.lua")
                .is_file()
        );
        assert!(w.data.join("settings.json").is_file());
        w.foreign_intact();
    }
}

struct Thing {
    step: Step,
    found: bool,
    fail: bool,
    calls: Arc<Mutex<Vec<Step>>>,
}

impl Outside for Thing {
    fn step(&self) -> Step {
        self.step
    }
    fn found(&self) -> Vec<String> {
        if self.found {
            vec!["thing".into()]
        } else {
            Vec::new()
        }
    }
    fn remove(&self) -> Result<(), Reason> {
        self.calls.lock().unwrap().push(self.step);
        if self.fail {
            Err(Reason::Denied)
        } else {
            Ok(())
        }
    }
}

#[test]
fn outside_parts_run_in_order_and_nothing_is_silent() {
    for fail in [false, true] {
        let w = World::new();
        let platform = Fake::default();
        let calls: Arc<Mutex<Vec<Step>>> = Arc::default();
        let thing = |step, found, fail| Thing {
            step,
            found,
            fail,
            calls: calls.clone(),
        };
        let parts = [
            thing(Step::Program, true, false),
            thing(Step::Passwords, true, fail),
            thing(Step::Voice, true, false),
            thing(Step::Shortcuts, false, false),
        ];
        let parts: Vec<&dyn Outside> = parts.iter().map(|p| p as &dyn Outside).collect();
        let plan = plan(&platform, &w.request());
        let mut steps = Vec::new();
        let outcome = quick(&platform).run(&plan, &parts, &AtomicBool::new(false), &mut |p| {
            steps.push(p)
        });
        assert!(!steps.contains(&Progress::Step(Step::Shortcuts)));
        let calls = calls.lock().unwrap().clone();
        if fail {
            assert_eq!(calls, [Step::Voice, Step::Passwords], "EXE не удаляется");
            assert!(outcome.left.iter().any(|l| l.step == Step::Passwords));
            assert!(w.data.join("settings.json").is_file());
        } else {
            assert_eq!(calls, [Step::Voice, Step::Passwords, Step::Program]);
            assert!(outcome.left.is_empty());
        }
    }
}

#[test]
fn shared_part_leaves_with_its_last_user() {
    let product = |id: &str, needs: &[&str], library| Product {
        id: id.into(),
        folders: vec![format!("F-{id}")],
        needs: needs.iter().map(ToString::to_string).collect(),
        library,
    };
    let all = [
        product("who", &["ui"], false),
        product("inv", &["ui"], false),
        product("ui", &[], true),
    ];
    let ids = |set: Result<Vec<&Product>, Vec<&str>>| {
        set.map(|s| s.iter().map(|p| p.id.clone()).collect::<Vec<_>>())
            .map_err(|u| u.join(","))
    };
    let both = ["who", "inv", "ui"];
    assert_eq!(ids(removal_set(&all, &both, "who")), Ok(vec!["who".into()]));
    assert_eq!(
        ids(removal_set(&all, &["who", "ui"], "who")),
        Ok(vec!["who".into(), "ui".into()])
    );
    assert_eq!(ids(removal_set(&all, &both, "ui")), Err("who,inv".into()));
    assert_eq!(ids(removal_set(&all, &["ui"], "ui")), Ok(vec!["ui".into()]));
    assert_eq!(
        ids(removal_set(&all, &["who"], "who")),
        Ok(vec!["who".into()])
    );

    let temp = Temp::new();
    write(&temp.0.join("Interface/AddOns/F-ui/F-ui.toc"), "x");
    assert_eq!(installed(&temp.0, &wotlk(), &all), ["ui"]);
}

fn has(outcome: &Outcome, reason: Reason, path: &Path) -> bool {
    outcome
        .left
        .iter()
        .any(|l| l.reason == reason && l.path == path)
}

#[test]
fn shared_part_needed_by_a_foreign_addon_stays() {
    for (line, stays) in [
        ("## Dependencies: Ace3, kikitawowui", true),
        ("## RequiredDeps: KikitaWoWUI", true),
        ("##Dep: KikitaWoWUI", true),
        ("## OptionalDeps: KikitaWoWUI", false),
        ("## Dependencies: KikitaWoWUI_Skins", false),
        ("# Dependencies: KikitaWoWUI", false),
    ] {
        let w = World::new();
        let addons = w.game.join("Interface/AddOns");
        write(
            &addons.join("KikitaMyOwn/KikitaMyOwn.toc"),
            &format!("## Interface: 30300\r\n{line}\r\nx.lua\r\n"),
        );
        /* оставленная папка сама требует другую нашу */
        write(
            &addons.join("KikitaWoWUI/KikitaWoWUI.toc"),
            "## Dependencies: KikitaWoWWhoFilter",
        );
        let platform = Fake::default();
        let request = w.request();
        let needed = needed_by(&w.game, &wotlk(), &request.folders);
        let outcome = run(&quick(&platform), &plan(&platform, &request));
        let saved = w
            .game
            .join("WTF/Account/FIRST/SavedVariables/KikitaWoWUI.lua");
        for folder in ["KikitaWoWUI", "KikitaWoWWhoFilter"] {
            let dir: PathBuf = addons.join(folder);
            assert_eq!(dir.join("Lib/deep/a.lua").is_file(), stays, "{line}");
            assert_eq!(has(&outcome, Reason::Kept, &dir), stays, "{line}");
        }
        assert_eq!(saved.is_file(), stays, "{line}");
        assert_eq!(outcome.left.is_empty(), !stays, "{:?}", outcome.left);
        assert_eq!(needed.len(), if stays { 2 } else { 0 }, "{line}");
        if stays {
            assert_eq!(needed[0].folder, "KikitaWoWUI");
            assert_eq!(needed[0].by, ["KikitaMyOwn"]);
        }
        assert!(!addons.join("KikitaWoWVoiceInput").exists());
        w.foreign_intact();
    }
}

#[test]
fn game_folder_replaced_by_a_link_after_the_plan() {
    let w = World::new();
    let platform = Fake::default();
    let plan = plan(&platform, &w.request());
    let moved = w.temp.0.join("moved");
    fs::rename(&w.game, &moved).unwrap();
    link_dir(&w.game, &moved);
    let outcome = run(&quick(&platform), &plan);
    assert!(
        moved
            .join("Interface/AddOns/KikitaWoWUI/KikitaWoWUI.toc")
            .is_file()
    );
    assert!(has(&outcome, Reason::Link, &w.game), "{:?}", outcome.left);
    assert!(w.data.join("settings.json").is_file());
}

/// Диск отключили: до начала, пока ждали закрытия игры, посреди удаления.
#[test]
fn game_lost_after_the_plan_is_not_done() {
    for when in 0..3 {
        let w = World::new();
        let platform = Fake::default();
        /* открытый замок не дал бы тесту убрать папку */
        fs::remove_file(w.game.join("Interface/.kikita/lock")).unwrap();
        let plan = plan(&platform, &w.request());
        let away = w.temp.0.join("away");
        if when == 0 {
            fs::rename(&w.game, &away).unwrap();
        }
        if when == 1 {
            platform.run("Wow.exe", Some(w.game.join("Wow.exe")));
        }
        let outcome = quick(&platform).run(&plan, &[], &AtomicBool::new(false), &mut |p| {
            let now = match when {
                1 => p == Progress::Waiting,
                2 => p == Progress::Step(Step::Addons),
                _ => false,
            };
            if now {
                fs::rename(&w.game, &away).unwrap();
            }
        });
        let told = outcome
            .left
            .iter()
            .filter(|l| l.reason == Reason::Unavailable)
            .count();
        assert_eq!(told, 1, "{when}: {:?}", outcome.left);
        assert!(has(&outcome, Reason::Unavailable, &w.game));
        assert!(
            w.data.join("settings.json").is_file(),
            "{when}: игра не забыта"
        );
        assert!(
            away.join("Interface/AddOns/KikitaWoWUI/KikitaWoWUI.toc")
                .is_file()
        );
    }
}

#[test]
fn settings_written_by_the_closing_game_are_not_called_done() {
    let w = World::new();
    let platform = Fake::default();
    platform.run("Wow.exe", Some(w.game.join("Wow.exe")));
    let request = w.request();
    let old = plan(&platform, &request);
    let late = w
        .game
        .join("WTF/Account/THIRD/SavedVariables/KikitaWoWUI.lua");
    let outcome = quick(&platform).run(&old, &[], &AtomicBool::new(false), &mut |p| {
        if p == Progress::Waiting {
            write(&late, "late");
            platform.close();
        }
    });
    assert!(late.is_file(), "в показанном списке его не было");
    assert!(has(&outcome, Reason::NotEmpty, &late), "{:?}", outcome.left);
    assert!(w.data.join("settings.json").is_file());
    let again = run(&quick(&platform), &plan(&platform, &request));
    assert!(again.left.is_empty(), "{:?}", again.left);
    assert!(!late.exists());
    w.assert_clean();
}

#[test]
fn nothing_outside_is_removed_after_cancel() {
    let w = World::new();
    let platform = Fake::default();
    let calls: Arc<Mutex<Vec<Step>>> = Arc::default();
    let part = Thing {
        step: Step::Passwords,
        found: true,
        fail: false,
        calls: calls.clone(),
    };
    let plan = plan(&platform, &w.request());
    let stop = AtomicBool::new(false);
    let outcome = quick(&platform).run(&plan, &[&part], &stop, &mut |p| {
        if p == Progress::Step(Step::Addons) {
            stop.store(true, Ordering::SeqCst);
        }
    });
    assert!(calls.lock().unwrap().is_empty());
    assert!(!outcome.untouched);
    assert!(
        outcome
            .left
            .iter()
            .any(|l| l.step == Step::Passwords && l.reason == Reason::Cancelled)
    );
    assert!(w.data.join("settings.json").is_file());
}

#[test]
fn game_inside_program_data_survives() {
    let w = World::new();
    let platform = Fake::default();
    let inner = make_game(&w.voice.join("models/games/wow"));
    let addon = inner.join("Interface/AddOns/KikitaWoWUI/KikitaWoWUI.toc");
    write(&addon, "ours");
    let mut request = w.request();
    request.games.push((inner.clone(), wotlk()));
    let outcome = run(&quick(&platform), &plan(&platform, &request));
    assert!(inner.join("Wow.exe").is_file() && inner.join("Data/common.MPQ").is_file());
    assert!(!addon.exists());
    assert!(!w.voice.join("models/ru").exists());
    assert!(
        outcome.left.iter().any(|l| l.reason == Reason::OutsideRoot),
        "{:?}",
        outcome.left
    );
    w.foreign_intact();
}

#[test]
fn empty_relative_and_offline_paths() {
    let w = World::new();
    let platform = Fake {
        offline: vec![w.voice.clone()],
        ..Fake::default()
    };
    let mut request = w.request();
    request.games = vec![
        (PathBuf::new(), wotlk()),
        (PathBuf::from("."), wotlk()),
        (PathBuf::from("../game"), wotlk()),
    ];
    request.data[0].dir = PathBuf::from("data");
    let plan = plan(&platform, &request);
    assert!(plan.items.is_empty(), "{:?}", plan.items);
    let reasons: Vec<Reason> = plan.left.iter().map(|l| l.reason).collect();
    assert_eq!(
        reasons,
        [
            Reason::OutsideRoot,
            Reason::OutsideRoot,
            Reason::Unavailable,
            Reason::OutsideRoot
        ]
    );
}

#[test]
fn hand_named_copy_is_foreign() {
    let w = World::new();
    let platform = Fake::default();
    let interface = w.game.join("Interface");
    let mine = [
        ".KikitaBackups/KikitaWoWUI-2024 мои правки/a.lua",
        ".kikita-stage-5 mine/a.lua",
    ]
    .map(|p| interface.join(p));
    for path in &mine {
        write(path, "mine");
    }
    let outcome = run(&quick(&platform), &plan(&platform, &w.request()));
    assert!(outcome.left.is_empty(), "{:?}", outcome.left);
    assert!(mine.iter().all(|p| p.is_file()));
    w.assert_clean();
}

#[test]
fn one_folder_under_two_clients_does_not_block_itself() {
    let w = World::new();
    let platform = Fake::default();
    let mut request = w.request();
    request.games.push((
        w.game.clone(),
        kikita_game::Client {
            id: "imaginary",
            ..wotlk()
        },
    ));
    let outcome = run(&quick(&platform), &plan(&platform, &request));
    assert!(outcome.left.is_empty(), "{:?}", outcome.left);
    w.assert_clean();
}

#[test]
fn folder_replaced_between_attempts_is_not_followed() {
    let w = World::new();
    let platform = Fake::default();
    let plan = plan(&platform, &w.request());
    let folder = w.game.join("Interface/AddOns/KikitaWoWUI");
    let moved = w.temp.0.join("moved");
    let mut u = quick(&platform);
    let (from, to) = (folder.clone(), moved.clone());
    u.fs = FsOps::with_hook(Arc::new(move |_, path: &Path| {
        if path.ends_with("KikitaWoWUI/Lib/deep/a.lua") && !to.exists() {
            fs::rename(&from, &to).unwrap();
            link_dir(&from, &to);
            return Fault::Fail(denied());
        }
        Fault::Pass
    }));
    let outcome = run(&u, &plan);
    assert!(moved.join("Lib/deep/a.lua").is_file());
    assert!(outcome.left.iter().any(|l| l.reason == Reason::Link));
}

#[allow(clippy::permissions_set_readonly_false)]
fn readonly(path: &Path, on: bool) {
    let mut perms = fs::metadata(path).unwrap().permissions();
    perms.set_readonly(on);
    fs::set_permissions(path, perms).unwrap();
}

#[test]
fn readonly_hard_links_and_long_paths() {
    let w = World::new();
    let platform = Fake::default();
    let folder = w.game.join("Interface/AddOns/KikitaWoWUI");
    let deep = (0..8).fold(folder.clone(), |p, _| {
        p.join("очень длинная папка с пробелами и кириллицей")
    });
    write(&deep.join("a.lua"), "ours");
    assert!(deep.as_os_str().len() > 300);
    /* вторая ссылка на чужой файл: имя уходит, сам файл и его признак — нет */
    let mine = w.temp.0.join("mine.txt");
    write(&mine, "mine");
    fs::hard_link(&mine, folder.join("linked.txt")).unwrap();
    readonly(&mine, true);
    readonly(&folder.join("Lib/deep/a.lua"), true);
    if cfg!(windows) {
        readonly(&folder.join("Lib"), true);
    }
    let outcome = run(&quick(&platform), &plan(&platform, &w.request()));
    assert!(outcome.left.is_empty(), "{:?}", outcome.left);
    w.assert_clean();
    assert_eq!(fs::read_to_string(&mine).unwrap(), "mine");
    assert!(fs::metadata(&mine).unwrap().permissions().readonly());
    readonly(&mine, false);
}

/// «Не прочитать» — не то же, что «ничего нет».
#[cfg(windows)]
#[test]
fn unreadable_folder_is_reported() {
    for whole in [true, false] {
        let w = World::new();
        let platform = Fake::default();
        let interface = w.game.join("Interface");
        let icacls = |args: &[&str]| {
            let status = std::process::Command::new("icacls")
                .arg(&interface)
                .args(args)
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success());
        };
        let request = Request {
            whole,
            settings: whole,
            ..w.request()
        };
        icacls(&["/deny", "*S-1-1-0:(OI)(CI)(RX)"]);
        let outcome = run(&quick(&platform), &plan(&platform, &request));
        icacls(&["/remove:d", "*S-1-1-0"]);
        assert!(
            outcome.left.iter().any(|l| l.reason == Reason::Denied),
            "{whole}: {:?}",
            outcome.left
        );
        assert!(w.data.join("settings.json").is_file());
    }
}
