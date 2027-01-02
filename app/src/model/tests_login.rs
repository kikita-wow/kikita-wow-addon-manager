//! Вход по профилю поверх имитации и записанного обмена командами.

use std::cell::RefCell;
use std::rc::Rc;

use kikita_game::uninstall::Step;
use kikita_login::{
    Command as Ask, Done, ErrorCode, Event as Reply, LoginOutcome, ProfileInfo, Secret, Status,
};

use super::data::{CATALOG, Installation, msg};
use super::env::{
    AddonRow, Command, Environment, Event, Launch, ModuleEvent, ModuleState, RemovalEvent,
    RemovalPlan, RemovalRow, Scope, Target,
};
use super::i18n::{Lang, Msg};
use super::login::{CODES, error_key};
use super::store::login::Note;
use super::store::{Can, Level, Phase, Store};

const PASSWORD: &str = "fictional-Passw0rd";

fn run(s: &mut Store) {
    let mut queue = s.take_timers();
    let mut guard = 0;
    while !queue.is_empty() {
        let t = queue.remove(0);
        s.fire(t.epoch, t.event);
        queue.extend(s.take_timers());
        guard += 1;
        assert!(guard < 500, "таймеры не заканчиваются");
    }
}

fn store(id: &str) -> Store {
    let mut s = Store::scenario(id, || 45_296);
    run(&mut s);
    s
}

#[derive(Default)]
struct Wire {
    sent: Vec<String>,
    asked: Vec<Ask>,
    events: Vec<Event>,
}

/// Игра со входом, настроенным или нет; отвечает только тест.
struct Scripted(Rc<RefCell<Wire>>);

impl Environment for Scripted {
    fn launch(&mut self) -> Launch {
        Launch {
            selected: Some(Installation {
                path: "A".into(),
                client: CATALOG.clients[0].id,
            }),
            ..Launch::default()
        }
    }
    fn send(&mut self, command: Command) {
        let mut wire = self.0.borrow_mut();
        wire.sent.push(format!("{command:?}"));
        if let Command::Login(ask) = command {
            wire.asked.push(ask);
        }
    }
    fn poll(&mut self, _: u64) -> Vec<Event> {
        std::mem::take(&mut self.0.borrow_mut().events)
    }
    fn next_due(&self) -> Option<u64> {
        None
    }
    fn folder_choices(&self) -> Vec<(String, &'static str, bool)> {
        Vec::new()
    }
}

fn give(s: &mut Store, wire: &RefCell<Wire>, event: Event) {
    wire.borrow_mut().events.push(event);
    s.drain_for_test();
}

fn reply(s: &mut Store, wire: &RefCell<Wire>, reply: Reply) {
    give(s, wire, Event::Login(reply));
}

fn installed(s: &mut Store, wire: &RefCell<Wire>) {
    give(
        s,
        wire,
        Event::Local {
            path: "A".into(),
            rows: vec![AddonRow {
                id: "login",
                installed: Some("0.1.1".into()),
                broken: false,
                target: Some(Target {
                    version: "0.1.1".into(),
                    bundled: true,
                }),
                blocked: None,
                excluded: false,
                revoked: None,
            }],
        },
    );
}

/// Аддон стоит, профиль настроен.
fn configured() -> (Store, Rc<RefCell<Wire>>) {
    let wire = Rc::new(RefCell::new(Wire::default()));
    let mut s = Store::new(Box::new(Scripted(wire.clone())), &CATALOG, || 0);
    installed(&mut s, &wire);
    reply(
        &mut s,
        &wire,
        Reply::Done(Done::Status(Status {
            profile: Some(ProfileInfo {
                wtf_account: "A".into(),
                server: "s".into(),
                account: "a".into(),
                password_saved: true,
            }),
            error: None,
            consent: None,
            profiles: Vec::new(),
        })),
    );
    wire.borrow_mut().sent.clear();
    wire.borrow_mut().asked.clear();
    (s, wire)
}

fn plays(wire: &RefCell<Wire>) -> usize {
    let wire = wire.borrow();
    wire.sent.iter().filter(|c| c.starts_with("Play(")).count()
}

#[test]
fn every_code_has_a_text_in_both_languages() {
    for &code in CODES {
        for lang in [Lang::Ru, Lang::En] {
            let text = Msg::from(error_key(code)).render(lang);
            assert!(!text.starts_with("login.e."), "{code}: нет текста");
        }
    }
    for key in [
        "login.stage.saving",
        "login.stage.launching",
        "login.stage.waiting",
        "login.stage.entering",
        "login.rejected",
        "login.refused",
        "msg.signed-in",
    ] {
        assert_ne!(Msg::from(key).render(Lang::En), key);
    }
}

#[test]
fn password_is_nowhere_but_in_the_command() {
    let (mut s, wire) = configured();
    let secret = Secret::from_string(PASSWORD.into());
    s.save_profile("A", "s", "a", Some(secret)).unwrap();
    {
        let asked = &wire.borrow().asked;
        let Ask::SaveProfile { password, .. } = &asked[0] else {
            panic!("{asked:?}");
        };
        let units: Vec<u16> = PASSWORD.encode_utf16().collect();
        assert_eq!(password.as_ref().unwrap().expose(), units);
    }
    assert!(!wire.borrow().sent.join("\n").contains(PASSWORD));
    reply(&mut s, &wire, Reply::Error(ErrorCode::VaultSave));
    let journal: String = s
        .journal
        .iter()
        .map(|e| e.text.render(Lang::Ru) + &format!("{:?}", e.text))
        .collect();
    assert!(journal.contains("VaultSave"));
    assert!(!journal.contains(PASSWORD));
}

#[test]
fn fields_are_checked_before_the_core() {
    let (mut s, wire) = configured();
    for (folder, server, account, field) in [
        ("", "s", "a", "folder"),
        ("A", " ", "a", "server"),
        ("A", "s", "", "account"),
    ] {
        let e = s.save_profile(folder, server, account, None).unwrap_err();
        assert_eq!(e.field, field);
    }
    assert!(wire.borrow().asked.is_empty());
}

#[test]
fn shortcut_launch_gives_up_when_the_game_is_already_open() {
    let (mut s, _) = configured();
    assert_eq!(s.launch_by_link(), Some(true));
    s.set_game_running(true);
    assert_eq!(s.launch_by_link(), Some(false));
    s.set_game_running(false);
    s.login.profile = None;
    assert_eq!(s.launch_by_link(), None);
}

#[test]
fn play_signs_in_and_a_failure_still_opens_the_game() {
    let (mut s, wire) = configured();
    s.play().unwrap();
    assert!(matches!(
        wire.borrow().asked[..],
        [Ask::LaunchAndLogin { .. }]
    ));
    assert_eq!(plays(&wire), 0);
    assert_eq!(s.can(Can::Play), Err("err.login-running"));
    reply(&mut s, &wire, Reply::Error(ErrorCode::WindowUnavailable));
    assert_eq!(plays(&wire), 1, "игра открывается без входа");
    assert_eq!(
        s.login.problem,
        Some(error_key(ErrorCode::WindowUnavailable))
    );
    assert!(s.incident.is_none(), "причина показана спокойно");

    /* закрытую игроком игру заново не открываем */
    let (mut s, wire) = configured();
    s.play().unwrap();
    reply(&mut s, &wire, Reply::Error(ErrorCode::GameClosed));
    assert_eq!(plays(&wire), 0);
}

#[test]
fn accepted_and_rejected_sign_ins_are_told_apart() {
    let (mut s, wire) = configured();
    s.play().unwrap();
    let accepted = Done::Login(LoginOutcome::Accepted);
    reply(&mut s, &wire, Reply::Done(accepted));
    assert!(!s.login.launching());
    assert_eq!(s.login.problem, None);
    let signed = s.msg(msg::SIGNED_IN);
    assert!(s.journal.iter().any(|e| e.text == signed));
    assert_eq!(plays(&wire), 0);

    let (mut s, wire) = configured();
    s.play().unwrap();
    let rejected = Done::Login(LoginOutcome::Rejected);
    reply(&mut s, &wire, Reply::Done(rejected));
    assert!(!s.login.launching());
    assert_eq!(s.login.problem, Some("login.rejected"));
    let warned = (Msg::from("login.rejected"), Level::Warn);
    assert_eq!(s.notice, Some(warned));
    assert_eq!(plays(&wire), 0, "игра уже открыта");
}

#[test]
fn disturbed_input_does_not_open_the_game_again() {
    let (mut s, wire) = configured();
    s.play().unwrap();
    reply(&mut s, &wire, Reply::Error(ErrorCode::Disturbed));
    assert_eq!(plays(&wire), 0);
    assert_eq!(s.login.problem, Some(error_key(ErrorCode::Disturbed)));
}

#[test]
fn voice_keeps_running_during_the_sign_in() {
    let mut s = store("current");
    s.start_module("voice").unwrap();
    run(&mut s);
    assert!(s.background_active());
    s.play().unwrap();
    assert!(s.login.launching() && s.background_active());
    let mut queue = s.take_timers();
    while !queue.is_empty() {
        let t = queue.remove(0);
        s.fire(t.epoch, t.event);
        assert!(s.background_active(), "Voice входу не мешает");
        queue.extend(s.take_timers());
    }
    assert!(!s.login.launching());
    assert_eq!(s.login.problem, None);
}

#[test]
fn cancel_ends_the_sign_in() {
    let mut s = store("current");
    s.play().unwrap();
    s.cancel_login();
    run(&mut s);
    assert!(!s.login.launching());
    assert_eq!(s.login.problem, None);
}

#[test]
fn profile_setup_and_removal() {
    let mut s = store("current");
    s.delete_profile().unwrap();
    run(&mut s);
    assert!(s.login.profile.is_none() && !s.login_configured());
    assert_eq!(s.can(Can::LaunchGame), Err(msg::NEED_PROFILE));
    let (folder, server) = s.login_hints();
    let secret = Secret::from_string(PASSWORD.into());
    s.save_profile(&folder, &server, "Fiction", Some(secret))
        .unwrap();
    run(&mut s);
    assert!(s.login.profile.as_ref().unwrap().password_saved);
    assert_eq!(s.login.notes.len(), 1, "окну — о сохранении");
    assert!(s.login_configured(), "сохранённого профиля достаточно");
    assert_eq!(s.can(Can::LaunchGame), Ok(()));

    s.open_removal(Scope::Addon("login")).unwrap();
    run(&mut s);
    let rows = &s.removal.as_ref().unwrap().plan.rows;
    let passwords = rows.iter().find(|r| r.step == Step::Passwords).unwrap();
    assert_eq!(passwords.files, 1);
    s.run_removal();
    run(&mut s);
    assert!(s.login.profile.is_none(), "профиль уходит вместе с аддоном");
}

#[test]
fn trial_addon_waits_for_the_player() {
    let mut s = store("fresh");
    assert!(!s.bulk_ids().contains(&"login"));
    assert_eq!(s.bulk_ids().len(), 5);
    s.install(&["login"]).unwrap();
    run(&mut s);
    assert!(s.login_installed());
}

#[test]
fn voice_is_neither_stopped_nor_started_by_the_sign_in() {
    let (mut s, wire) = configured();
    let row = AddonRow {
        id: "voice",
        installed: Some("0.4.1".into()),
        broken: false,
        target: None,
        blocked: None,
        excluded: false,
        revoked: None,
    };
    let local = Event::Local {
        path: "A".into(),
        rows: vec![row],
    };
    give(&mut s, &wire, local);
    let running = Event::Module {
        id: "voice",
        event: ModuleEvent::State(ModuleState::Running),
    };
    give(&mut s, &wire, running);
    wire.borrow_mut().sent.clear();
    s.play().unwrap();
    s.cancel_login();
    reply(&mut s, &wire, Reply::Done(Done::Cancelled));
    let sent = wire.borrow().sent.join("\n");
    assert!(
        sent.contains("LaunchAndLogin"),
        "ждать Voice нечего: {sent}"
    );
    assert!(!sent.contains("Module"), "{sent}");
}

#[test]
fn cancel_reaches_a_sign_in_that_is_still_queued() {
    let (mut s, wire) = configured();
    s.refresh_login();
    s.play().unwrap();
    s.cancel_login();
    assert!(!s.login.launching());
    reply(&mut s, &wire, Reply::Error(ErrorCode::Busy));
    let asked = &wire.borrow().asked;
    assert!(
        !asked
            .iter()
            .any(|a| matches!(a, Ask::LaunchAndLogin { .. })),
        "отменённый вход не начинается"
    );
}

#[test]
fn another_game_gets_neither_the_form_nor_the_failure() {
    let (mut s, wire) = configured();
    s.play().unwrap();
    let other = Installation {
        path: "B".into(),
        client: CATALOG.clients[0].id,
    };
    give(&mut s, &wire, Event::Selected(other));
    assert!(matches!(s.login.notes[..], [Note::GameChanged]));
    reply(&mut s, &wire, Reply::Error(ErrorCode::InputInterrupted));
    assert_eq!(s.login.problem, None);
    assert_eq!(plays(&wire), 0, "другую игру не открываем");
}

#[test]
fn password_left_after_removal_is_reported() {
    let (mut s, wire) = configured();
    s.open_removal(Scope::Addon("login")).unwrap();
    let plan = RemovalPlan {
        addons: vec!["login"],
        rows: vec![RemovalRow {
            step: Step::Addons,
            paths: vec!["x".into()],
            files: 1,
            bytes: 1,
        }],
        ..Default::default()
    };
    let removal = |seq, event| Event::Removal { seq, event };
    let done = || RemovalEvent::Done {
        left: Vec::new(),
        untouched: false,
        wiped: false,
    };
    give(&mut s, &wire, removal(1, RemovalEvent::Planned(plan)));
    s.run_removal();
    give(&mut s, &wire, removal(2, done()));
    reply(&mut s, &wire, Reply::Error(ErrorCode::VaultDelete));
    let r = s.removal.as_ref().unwrap();
    assert_eq!((r.phase, r.left.len()), (Phase::Partial, 1));

    /* «Повторить»: аддона уже нет, пароль ещё есть */
    s.run_removal();
    let empty = RemovalEvent::Planned(RemovalPlan::default());
    give(&mut s, &wire, removal(3, empty));
    assert_eq!(s.removal.as_ref().unwrap().plan.rows.len(), 1);
    s.run_removal();
    give(&mut s, &wire, removal(4, done()));
    reply(&mut s, &wire, Reply::Done(Done::ProfileDeleted));
    assert_eq!(s.removal.as_ref().unwrap().phase, Phase::Done);
    assert!(s.login.profile.is_none());
}
