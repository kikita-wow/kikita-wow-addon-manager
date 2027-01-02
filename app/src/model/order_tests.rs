//! Порядок событий: ответы приходят поздно, не по одному и для прежней папки.

use std::cell::RefCell;
use std::rc::Rc;

use super::cases::Case;
use super::data::{CATALOG, Installation};
use super::env::{
    AddonRow, Command, Environment, Event, Launch, Offer, ProgramEvent, RunEvent, Target,
};
use super::store::{Busy, Network, Store};

#[derive(Default)]
struct Wire {
    sent: Vec<Command>,
    events: Vec<Event>,
}

struct Scripted(Launch, Rc<RefCell<Wire>>);

impl Environment for Scripted {
    fn launch(&mut self) -> Launch {
        std::mem::take(&mut self.0)
    }
    fn send(&mut self, command: Command) {
        self.1.borrow_mut().sent.push(command);
    }
    fn poll(&mut self, _: u64) -> Vec<Event> {
        std::mem::take(&mut self.1.borrow_mut().events)
    }
    fn next_due(&self) -> Option<u64> {
        None
    }
    fn folder_choices(&self) -> Vec<(String, &'static str, bool)> {
        Vec::new()
    }
}

fn at(path: &str) -> Installation {
    Installation {
        path: path.into(),
        client: CATALOG.clients[0].id,
    }
}

fn open(launch: Launch) -> (Store, Rc<RefCell<Wire>>) {
    let wire = Rc::new(RefCell::new(Wire::default()));
    let mut s = Store::new(Box::new(Scripted(launch, wire.clone())), &CATALOG, || 0);
    s.open();
    (s, wire)
}

fn on(path: &str) -> Launch {
    Launch {
        selected: Some(at(path)),
        ..Launch::default()
    }
}

fn give(s: &mut Store, wire: &RefCell<Wire>, events: Vec<Event>) {
    wire.borrow_mut().events = events;
    s.drain_for_test();
}

fn checked(path: &str, problem: Option<Case>, running: bool) -> Event {
    Event::Checked {
        path: path.into(),
        rows: vec![AddonRow {
            id: "who",
            installed: None,
            broken: false,
            target: Some(Target {
                version: "2.0.0".into(),
                bundled: false,
            }),
            blocked: None,
            excluded: false,
            revoked: None,
        }],
        network: Network::Ok,
        problem,
        running,
    }
}

/// Папки, в которые велено ставить.
fn installs(wire: &RefCell<Wire>) -> Vec<String> {
    let wire = wire.borrow();
    let path = |c: &Command| match c {
        Command::Install(plan) => Some(plan.installation.path.clone()),
        _ => None,
    };
    wire.sent.iter().filter_map(path).collect()
}

#[test]
fn interrupted_install_continues_only_in_its_own_game() {
    let interrupted = || Launch {
        resume: vec!["who"],
        resume_at: "A".into(),
        ..on("A")
    };
    let (mut s, wire) = open(interrupted());
    give(&mut s, &wire, vec![checked("A", None, false)]);
    assert_eq!(installs(&wire), ["A"]);

    let (mut s, wire) = open(interrupted());
    let lost = Event::Rejected {
        path: "A".into(),
        case: Case::Z6,
    };
    let events = vec![lost, Event::Selected(at("B")), checked("B", None, false)];
    give(&mut s, &wire, events);
    assert_eq!(s.game.path, "B");
    assert!(installs(&wire).is_empty());
}

#[test]
fn retry_in_another_game_checks_instead_of_installing() {
    let (mut s, wire) = open(on("A"));
    give(&mut s, &wire, vec![checked("A", None, false)]);
    s.install(&["who"]).unwrap();
    let run = |event| Event::Run { run: 1, event };
    let failed = RunEvent::Failed {
        id: "who",
        case: Case::U9,
        detail: None,
    };
    give(&mut s, &wire, vec![run(failed), run(RunEvent::Finished)]);
    s.set_game("B").unwrap();
    let events = vec![
        Event::Selected(at("B")),
        checked("B", Some(Case::O5), false),
    ];
    give(&mut s, &wire, events);
    s.retry();
    assert_eq!(installs(&wire), ["A"]);
    assert_eq!(s.busy, Some(Busy::Checking));
}

#[test]
fn game_closed_during_a_check_still_starts_the_waiting_install() {
    let (mut s, wire) = open(on("A"));
    give(&mut s, &wire, vec![checked("A", None, true)]);
    s.install(&["who"]).unwrap();
    assert!(s.pending.is_some());
    s.check().unwrap();
    let events = vec![Event::GameClosed, checked("A", None, false)];
    give(&mut s, &wire, events);
    assert!(s.pending.is_none());
    assert_eq!(installs(&wire), ["A"]);
}

#[test]
fn end_of_the_first_search_does_not_end_the_second() {
    let (mut s, wire) = open(on("A"));
    let lost = Event::Rejected {
        path: "A".into(),
        case: Case::Z6,
    };
    give(&mut s, &wire, vec![lost, Event::SearchDone]);
    assert!(s.searching);
    give(
        &mut s,
        &wire,
        vec![Event::Found(at("B")), Event::SearchDone],
    );
    let wire = wire.borrow();
    let last = wire
        .sent
        .iter()
        .rev()
        .find(|c| !matches!(c, Command::WatchGames(_)));
    assert!(matches!(last, Some(Command::Select(p)) if p == "B"));
}

#[test]
fn damaged_settings_are_still_reported_after_the_game_is_found() {
    let (mut s, wire) = open(Launch {
        incident: Some(Case::Z10),
        ..Launch::default()
    });
    let events = vec![Event::Selected(at("A")), checked("A", None, false)];
    give(&mut s, &wire, events);
    assert_eq!(s.incident.as_ref().map(|i| i.case), Some(Case::Z10));
    assert!(s.journal.iter().any(|e| e.text.key == "case.z10"));
    s.check().unwrap();
    assert_eq!(s.incident, None);
}

fn offer(failed: bool) -> Event {
    Event::Program(ProgramEvent::Offer {
        offer: Some(Offer {
            from: "0.4.2".into(),
            to: "0.5.0".into(),
            failed,
            too_old: false,
        }),
        revoked: None,
    })
}

#[test]
fn a_dead_search_thread_does_not_fail_the_running_install() {
    let (mut s, wire) = open(on("A"));
    give(&mut s, &wire, vec![checked("A", None, false)]);
    s.install(&["who"]).unwrap();
    give(&mut s, &wire, vec![Event::SideCrashed]);
    assert_eq!(s.busy, Some(Busy::Installing));
    assert_eq!(s.queue.failed, 0);
    assert!(s.addons.iter().any(|a| a.id == "who" && a.running()));
}

#[test]
fn a_failed_program_update_does_not_hold_the_addons() {
    let (mut s, wire) = open(on("A"));
    give(&mut s, &wire, vec![checked("A", None, false), offer(false)]);
    assert!(s.program_in_all());
    s.update_all().unwrap();
    assert!(s.program_busy());
    assert_eq!(s.install(&["who"]), Err("program.wait"));
    assert!(installs(&wire).is_empty());
    let failed = ProgramEvent::Failed {
        key: "program.err.net",
        detail: String::new(),
    };
    give(&mut s, &wire, vec![Event::Program(failed)]);
    assert_eq!(installs(&wire), ["A"]);
    /* не вставшую версию «Обновить всё» само не повторяет */
    give(&mut s, &wire, vec![offer(true)]);
    assert!(!s.program_in_all());
}

#[test]
fn the_queue_continues_after_restart_only_in_its_game() {
    let resume = |game: &str| {
        Event::Program(ProgramEvent::Resume {
            game: Some(game.into()),
            ids: vec!["who"],
            modules: Vec::new(),
        })
    };
    let (mut s, wire) = open(on("A"));
    give(&mut s, &wire, vec![resume("A")]);
    assert!(installs(&wire).is_empty(), "сначала проверка");
    give(&mut s, &wire, vec![checked("A", None, false)]);
    assert_eq!(installs(&wire), ["A"]);

    let (mut s, wire) = open(on("A"));
    give(&mut s, &wire, vec![checked("A", None, false), resume("B")]);
    assert!(installs(&wire).is_empty());

    /* игра открыта: ждут только аддоны, и это записано на диск */
    let (mut s, wire) = open(on("A"));
    give(&mut s, &wire, vec![checked("A", None, true), resume("A")]);
    assert!(installs(&wire).is_empty());
    assert!(s.pending.is_some());
    let saved = |c: &Command| matches!(c, Command::SaveQueue { path, ids } if path == "A" && ids == &["who"]);
    assert!(wire.borrow().sent.iter().any(saved));
}

#[test]
fn a_queue_left_for_one_game_does_not_move_to_another() {
    let (mut s, wire) = open(Launch {
        resume: vec!["who"],
        resume_at: "A".into(),
        ..on("A")
    });
    s.game.path = "B".into();
    let resume = ProgramEvent::Resume {
        game: Some("A".into()),
        ids: vec!["who"],
        modules: Vec::new(),
    };
    let events = vec![Event::Program(resume), checked("B", None, false)];
    give(&mut s, &wire, events);
    assert!(installs(&wire).is_empty());
}

/* ---------- Voice: остановка ради обновления и возвращение ---------- */

use super::data::msg;
use super::env::{ModuleCommand, ModuleEvent, ModuleState, Scope};
use super::present::module_buttons;
use super::store::Can;

fn voice(state: ModuleState) -> Event {
    Event::Module {
        id: "voice",
        event: ModuleEvent::State(state),
    }
}

fn voice_row() -> AddonRow {
    AddonRow {
        id: "voice",
        installed: Some("0.4.1".into()),
        broken: false,
        target: None,
        blocked: None,
        excluded: false,
        revoked: None,
    }
}

fn voice_here(path: &str) -> Event {
    Event::Local {
        path: path.into(),
        rows: vec![voice_row()],
    }
}

fn starts(wire: &RefCell<Wire>) -> usize {
    let start = |c: &&Command| {
        matches!(
            c,
            Command::Module {
                command: ModuleCommand::Start,
                ..
            }
        )
    };
    wire.borrow().sent.iter().filter(start).count()
}

/// Voice работает, аддон `who` ждёт установки.
fn with_voice() -> (Store, Rc<RefCell<Wire>>) {
    let (mut s, wire) = open(on("A"));
    let events = vec![
        voice_here("A"),
        checked("A", None, false),
        voice(ModuleState::Running),
    ];
    give(&mut s, &wire, events);
    assert!(s.background_active());
    (s, wire)
}

#[test]
fn voice_returns_after_restart_even_when_nothing_is_left_to_install() {
    for (modules, want) in [(vec!["voice"], 1), (Vec::new(), 0)] {
        let (mut s, wire) = open(on("A"));
        let mut done = checked("A", None, false);
        if let Event::Checked { rows, .. } = &mut done {
            *rows = vec![voice_row()];
        }
        let resume = ProgramEvent::Resume {
            game: Some("A".into()),
            ids: vec!["who"],
            modules,
        };
        let events = vec![voice_here("A"), voice(ModuleState::Stopped), done];
        give(&mut s, &wire, events);
        assert_eq!(starts(&wire), 0);
        give(&mut s, &wire, vec![Event::Program(resume)]);
        assert!(installs(&wire).is_empty());
        assert_eq!(starts(&wire), want);
    }
}

#[test]
fn cancelled_update_returns_voice_even_while_it_is_still_stopping() {
    let (mut s, wire) = with_voice();
    s.install(&["who"]).unwrap();
    s.cancel_pending();
    assert_eq!(starts(&wire), 0, "ещё останавливается");
    assert!(s.keeps_alive(), "крестик прячет окно, а не бросает Voice");
    give(&mut s, &wire, vec![voice(ModuleState::Stopped)]);
    assert_eq!(starts(&wire), 1);
    assert!(installs(&wire).is_empty());
    give(&mut s, &wire, vec![voice(ModuleState::Running)]);
    s.stop_module("voice").unwrap();
    give(&mut s, &wire, vec![voice(ModuleState::Stopped)]);
    assert_eq!(starts(&wire), 1, "остановленное игроком не включается");
    assert!(!s.keeps_alive());
}

#[test]
fn voice_returns_when_the_game_opens_before_the_update() {
    let (mut s, wire) = with_voice();
    s.install(&["who"]).unwrap();
    let opened = Event::Running {
        path: "A".into(),
        running: true,
    };
    give(&mut s, &wire, vec![opened, voice(ModuleState::Stopped)]);
    assert!(s.pending.is_some() && installs(&wire).is_empty());
    assert_eq!(starts(&wire), 1, "обновление ждёт игру, Voice нужен в ней");
}

#[test]
fn update_goes_on_when_an_old_program_took_voice() {
    let (mut s, wire) = with_voice();
    s.install(&["who"]).unwrap();
    give(&mut s, &wire, vec![voice(ModuleState::OldProgram)]);
    assert_eq!(installs(&wire), ["A"]);
}

#[test]
fn switched_off_start_with_program_does_not_start_voice_later() {
    let (mut s, wire) = open(Launch {
        with_app: ["voice".to_string()].into(),
        ..on("A")
    });
    s.set_with_app("voice", false);
    give(&mut s, &wire, vec![voice_here("A")]);
    assert_eq!(starts(&wire), 0);
}

#[test]
fn working_voice_can_be_stopped_in_a_game_without_its_addon() {
    let (mut s, wire) = with_voice();
    give(&mut s, &wire, vec![Event::Selected(at("B"))]);
    assert_eq!(s.can(Can::StopModule("voice")), Ok(()));
    assert_eq!(module_buttons(false, ModuleState::Running), (false, true));
    assert_eq!(module_buttons(false, ModuleState::Stopped), (false, false));
    assert_eq!(module_buttons(true, ModuleState::Stopped), (true, false));
}

#[test]
fn second_click_does_not_open_a_second_game() {
    let (mut s, wire) = open(on("A"));
    s.play().unwrap();
    s.play().unwrap();
    let plays = |c: &&Command| matches!(c, Command::Play(_));
    assert_eq!(wire.borrow().sent.iter().filter(plays).count(), 1);
}

#[test]
fn game_cannot_change_under_an_open_removal() {
    let (mut s, wire) = with_voice();
    give(&mut s, &wire, vec![voice(ModuleState::Stopped)]);
    s.open_removal(Scope::Addon("voice")).unwrap();
    /* системное окно выбора папки открыли раньше */
    give(&mut s, &wire, vec![Event::Browsed("B".into())]);
    let select = |c: &Command| matches!(c, Command::Select(_));
    assert!(!wire.borrow().sent.iter().any(select));
    assert_eq!(s.can(Can::SetGame), Err(msg::BUSY));
}
