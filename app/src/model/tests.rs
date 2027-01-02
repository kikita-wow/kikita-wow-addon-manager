use super::autostart::Autostart;
use super::cases::{Case, Spec};
use super::data::msg;
use super::env::{ModuleState, Scope};
use super::i18n::{Lang, join};
use super::present::{self, Filter};
use super::speech::Speech;
use super::store::*;
use kikita_game::uninstall::Step;

fn state(s: &Store) -> ModuleState {
    s.module("voice").unwrap().state
}

fn speech(s: &Store) -> &Speech {
    &s.module("voice").unwrap().speech
}

fn store(id: &str) -> Store {
    Store::scenario(id, || 45_296)
}

/// Прогоняет таймеры по порядку, пока они не кончатся.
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

#[test]
fn scenario_counts() {
    let s = store("updates");
    assert_eq!(
        s.counts(),
        Counts {
            install: 2,
            update: 3,
            repair: 0,
            current: 1,
            ..Default::default()
        }
    );
    assert_eq!(s.bulk_ids(), ["voice", "who", "ui"]);
    assert_eq!(store("fresh").bulk_ids().len(), 5, "пробное не входит");
    assert!(store("current").bulk_ids().is_empty());
    assert!(!store("first").game.valid);
    assert_eq!(store("repair").bulk_ids(), ["voice"]);
    assert_eq!(store("limit").addons[2].action, Action::Unavailable);
}

#[test]
fn install_all_updates() {
    let mut s = store("updates");
    let ids = s.bulk_ids();
    s.install(&ids).unwrap();
    assert_eq!(s.busy, Some(Busy::Installing));
    assert_eq!(s.can(Can::Check), Err(msg::BUSY));
    run(&mut s);
    assert_eq!(s.busy, None);
    assert_eq!(s.queue.done, 3);
    assert!(s.bulk_ids().is_empty());
    assert_eq!(s.summary().render(Lang::Ru), "Готово: 3 аддона");
    assert_eq!(s.summary().render(Lang::En), "Done: 3 addons");
    assert_eq!(s.status.0, Level::Ok);
}

#[test]
fn failure_rolls_back_and_continues() {
    let mut s = store("failure");
    let ids = s.bulk_ids();
    s.install(&ids).unwrap();
    run(&mut s);
    let who = &s.addons[1];
    assert_eq!(
        who.installed.as_deref(),
        Some("0.3.0"),
        "прежняя версия сохранена"
    );
    assert_eq!(who.job.as_ref().unwrap().status, JobStatus::Error);
    assert_eq!((s.queue.done, s.queue.failed), (2, 1));
    let (level, _, line, _) = present::last_event(&s).unwrap();
    assert_eq!(level, Level::Error);
    assert!(line.render(Lang::En).contains("Who Filter"));
    assert_eq!(
        present::steps(who)
            .iter()
            .filter(|x| x.1 == "error")
            .count(),
        1
    );
    /* повтор проходит */
    s.install(&["who"]).unwrap();
    run(&mut s);
    assert_eq!(s.addons[1].installed.as_deref(), Some("0.3.1"));
}

#[test]
fn game_running_blocks_and_defers() {
    let mut s = store("running");
    assert_eq!(s.install(&["who"]), Ok(()));
    assert!(s.pending.is_some());
    assert_eq!(s.busy, None);
    run(&mut s);
    assert!(!s.game.running);
    assert_eq!(
        s.addons[1].installed.as_deref(),
        Some("0.3.1"),
        "началось само"
    );
    let mut s = store("running");
    s.install(&["who"]).unwrap();
    s.cancel_pending();
    run(&mut s);
    assert_eq!(s.addons[1].installed.as_deref(), Some("0.3.0"));
    let mut s = store("updates");
    s.install(&["who"]).unwrap();
    s.set_game_running(true);
    run(&mut s);
    assert_eq!(
        s.addons[1].installed.as_deref(),
        Some("0.3.1"),
        "открытая игра откладывает, а не отменяет"
    );
}

#[test]
fn module_blocks_only_what_it_uses() {
    let mut s = store("current");
    s.start_module("voice").unwrap();
    assert!(s.background_active());
    run(&mut s);
    assert_eq!(state(&s), ModuleState::Running);
    assert_eq!(s.can(Can::Check), Ok(()), "проверке модуль не мешает");
    assert_eq!(s.can(Can::Speech("voice")), Ok(()), "язык меняется на ходу");
    s.stop_module("voice").unwrap();
    run(&mut s);
    assert_eq!(state(&s), ModuleState::Stopped);
    assert!(!s.background_active());
}

#[test]
fn update_stops_module_and_starts_it_again() {
    let mut s = store("updates");
    s.install(&["voice"]).unwrap();
    run(&mut s);
    s.start_module("voice").unwrap();
    run(&mut s);
    s.install(&["who"]).unwrap();
    assert_eq!(state(&s), ModuleState::Stopping);
    run(&mut s);
    assert_eq!(s.addons[1].installed.as_deref(), Some("0.3.1"));
    assert_eq!(state(&s), ModuleState::Running, "включился сам");
}

#[test]
fn stopped_by_player_stays_stopped_after_update() {
    let mut s = store("updates");
    s.install(&["voice"]).unwrap();
    run(&mut s);
    s.start_module("voice").unwrap();
    run(&mut s);
    s.stop_module("voice").unwrap();
    run(&mut s);
    s.install(&["who"]).unwrap();
    run(&mut s);
    assert_eq!(state(&s), ModuleState::Stopped);
}

#[test]
fn with_program_starts_the_module() {
    let mut s = store("voice-on");
    s.open();
    run(&mut s);
    assert_eq!(state(&s), ModuleState::Running);
}

#[test]
fn autostart_is_off_until_asked() {
    let mut s = store("current");
    assert_eq!(s.autostart, Some(Autostart::default()));
    s.set_minimized(true);
    assert_eq!(
        s.autostart,
        Some(Autostart::default()),
        "без автозапуска нечего сворачивать"
    );
    s.set_autostart(true);
    assert_eq!(
        s.autostart,
        Some(Autostart {
            on: true,
            minimized: true
        })
    );
    s.set_minimized(false);
    assert_eq!(
        s.autostart,
        Some(Autostart {
            on: true,
            minimized: false
        })
    );
    s.set_autostart(false);
    assert_eq!(s.autostart, Some(Autostart::default()));
}

#[test]
fn module_troubles_have_texts() {
    let mut s = store("voice-trouble");
    s.open();
    run(&mut s);
    let _ = s.start_module("voice");
    run(&mut s);
    assert!(!s.module("voice").unwrap().problems.is_empty());
    for p in &s.module("voice").unwrap().problems {
        let line = s.module_msg(module::problem_key(*p), "voice");
        for lang in [Lang::Ru, Lang::En] {
            let text = line.render(lang);
            assert!(
                text != module::problem_key(*p) && !text.contains('{'),
                "{text}"
            );
        }
    }
}

#[test]
fn folder_switch_keeps_main_state() {
    let mut s = store("updates");
    let folders = s.folder_choices();
    assert_eq!(s.set_game(&folders[2].0), Err(msg::INVALID_GAME));
    assert!(!s.game.valid);
    s.set_game(&folders[1].0).unwrap();
    run(&mut s);
    assert_eq!(s.counts().install, 6);
    s.set_game(&folders[0].0).unwrap();
    run(&mut s);
    assert_eq!(
        s.counts().update,
        3,
        "основной клиент восстанавливается при возврате"
    );
}

#[test]
fn selection_and_filter() {
    let mut s = store("updates");
    assert!(s.toggle("who"));
    assert!(!s.toggle("center"), "актуальный не отмечается");
    assert_eq!(s.selected_ids(), ["who"]);
    s.select_none();
    assert!(s.selected_ids().is_empty());
    let visible = |f: Filter, s: &Store| s.addons.iter().filter(|a| f.shows(a)).count();
    assert_eq!(visible(Filter::Update, &s), 3);
    assert_eq!(visible(Filter::Install, &s), 2);
    s.install(&["who"]).unwrap();
    run(&mut s);
    assert_eq!(visible(Filter::Update, &s), 3, "аддон с итогом остаётся");
}

#[test]
fn texts() {
    let s = store("updates");
    assert_eq!(
        present::row_state(&s.addons[0], &s).render(Lang::Ru),
        "0.4.0 → 0.4.1"
    );
    assert_eq!(
        present::check_time(&s).render(Lang::Ru),
        "Проверено в 12:34"
    );
    assert_eq!(present::check_time(&s).render(Lang::En), "Checked at 12:34");
    assert_eq!(present::row_mark(&s.addons[3], &s), ("check-circle", "ok"));
    /* журнал хранит ключи и переводится при показе */
    let lines: Vec<_> = s.journal.iter().map(|e| e.text.clone()).collect();
    assert!(join(Lang::En, &lines).contains("Updates checked"));
    assert!(join(Lang::Ru, &lines).contains("Обновления проверены"));
}

#[test]
fn first_run_finds_game() {
    for (id, valid, choices) in [
        ("first", false, 0),
        ("found", true, 1),
        ("several", false, 2),
    ] {
        let mut s = store(id);
        s.open();
        assert!(s.searching, "{id}");
        run(&mut s);
        assert_eq!((s.game.valid, s.found.len()), (valid, choices), "{id}");
    }
    let mut s = store("found");
    s.open();
    run(&mut s);
    assert_eq!(s.bulk_ids().len(), 5, "сразу «Установить всё»");
}

#[test]
fn offline_installs_bundled_and_download_retries_once() {
    let mut s = store("offline");
    s.open();
    run(&mut s);
    assert_eq!(s.banner().map(|b| b.case), Some(Case::O3));
    assert!(s.addons.iter().all(|a| a.bundled));
    let ids = s.bulk_ids();
    s.install(&ids).unwrap();
    run(&mut s);
    assert_eq!(s.queue.failed, 0);

    let mut s = store("download");
    s.install(&["who"]).unwrap();
    run(&mut s);
    assert_eq!(s.addons[1].job.as_ref().unwrap().error, Some(Case::C2));
    let retries = s
        .journal
        .iter()
        .filter(|e| e.text.key == "log.retry")
        .count();
    assert_eq!(retries, 2, "всего три попытки");
    s.install(&["who"]).unwrap();
    run(&mut s);
    assert_eq!(s.addons[1].installed.as_deref(), Some("0.3.1"));
}

#[test]
fn speech_download_switches_only_when_done() {
    let mut s = store("current");
    s.choose_speech("voice", "es").unwrap();
    assert_eq!(
        speech(&s).active,
        "ru",
        "до конца загрузки действует прежний"
    );
    assert_eq!(s.can(Can::StartModule("voice")), Err("speech.busy"));
    run(&mut s);
    assert_eq!(speech(&s).active, "es");
    assert!(speech(&s).sorted()[..6].iter().any(|l| l.code == "it"));
    let pack = |s: &Store, code: &str| speech(s).find(code).unwrap().pack.clone();
    let (es, ru) = (pack(&s, "es"), pack(&s, "ru"));
    assert_eq!(s.remove_pack("voice", &es), Err("speech.active"));
    s.choose_speech("voice", "en").unwrap();
    run(&mut s);
    s.remove_pack("voice", &es).unwrap();
    assert!(!speech(&s).find("es").unwrap().installed);
    assert_ne!(es, ru);
    s.choose_speech("voice", "pl").unwrap();
    s.cancel_speech("voice");
    run(&mut s);
    assert!(!speech(&s).find("pl").unwrap().installed);
    assert_eq!(speech(&s).active, "en");
}

#[test]
fn speech_jump_and_default() {
    let s = store("current");
    let list = speech(&s).sorted();
    assert_eq!(list[speech(&s).jump(0, "p").unwrap()].code, "pt");
    assert_eq!(list[speech(&s).jump(0, "р").unwrap()].code, "ru");
    let mut s = store("current");
    s.default_speech("de");
    assert_eq!(speech(&s).active, "en");
    s.default_speech("uk");
    assert_eq!(speech(&s).active, "uk");
}

#[test]
fn model_update_is_part_of_update_all() {
    let mut s = store("model");
    assert_eq!(s.bulk_ids(), ["voice"]);
    s.install(&["voice"]).unwrap();
    run(&mut s);
    assert!(s.bulk_ids().is_empty());
    let mut s = store("model-fail");
    s.install(&["voice"]).unwrap();
    run(&mut s);
    assert_eq!(s.addons[0].job.as_ref().unwrap().error, Some(Case::M3));
    assert_eq!(
        s.bulk_ids(),
        ["voice"],
        "старая модель осталась, можно повторить"
    );
    assert!(speech(&s).ready());
    assert!(store("model-program").bulk_ids().is_empty());
}

#[test]
fn every_shown_case_has_texts_and_action() {
    for &case in Case::ALL {
        assert_eq!(Case::parse(case.code()), Some(case));
        for lang in [Lang::Ru, Lang::En] {
            assert_ne!(super::i18n::tr(lang, case.key()), case.key());
            if let Spec::Shown(action) = case.spec() {
                let label = action.label();
                assert!(label.is_empty() || super::i18n::tr(lang, label) != label);
            }
        }
    }
    assert_eq!(Case::parse("s02"), Some(Case::C2));
}

/// Прогоняет таймеры по одному, пока условие не выполнится.
fn run_until(s: &mut Store, done: impl Fn(&Store) -> bool) {
    let mut queue = s.take_timers();
    for _ in 0..500 {
        if done(s) {
            /* остальные таймеры достанутся следующему прогону */
            queue.into_iter().for_each(|t| s.later(t.ms, t.event));
            return;
        }
        let t = queue.remove(0);
        s.fire(t.epoch, t.event);
        queue.extend(s.take_timers());
    }
    panic!("условие не наступило");
}

#[test]
fn download_line_only_while_downloading() {
    let mut s = store("slow");
    let ids = s.bulk_ids();
    s.install(&ids).unwrap();
    let start = present::download(&s, ids[0], Lang::Ru).unwrap();
    assert_eq!(start.line, "", "начало загрузки — без цифр");
    assert!(
        present::download(&s, ids[1], Lang::Ru).is_none(),
        "в очереди"
    );
    run_until(&mut s, |s| {
        present::download(s, ids[0], Lang::Ru).is_some_and(|d| d.line.contains("осталось"))
    });
    let shown = present::download(&s, ids[0], Lang::Ru).unwrap();
    assert!(shown.line.contains(" из "), "{}", shown.line);
    assert!(!shown.short.contains(" из "), "{}", shown.short);
    run_until(&mut s, |s| {
        s.installing()
            .and_then(|a| a.job.as_ref())
            .is_some_and(|j| j.stage == Stage::Verify)
    });
    assert!(present::download(&s, ids[0], Lang::Ru).is_none());
    let batch = present::batch(&s, Lang::Ru).unwrap();
    assert_eq!(batch.line, "Проверка файла");
    assert!(!batch.can_cancel);
}

#[test]
fn batch_counts_and_cancel_keeps_finished() {
    let mut s = store("updates");
    let ids = s.bulk_ids();
    s.install(&ids).unwrap();
    let batch = present::batch(&s, Lang::En).unwrap();
    assert!(batch.title.starts_with("1 of 3 · "), "{}", batch.title);
    run_until(&mut s, |s| {
        s.overall().is_some_and(|o| o.index == 2) && s.can_cancel_install()
    });
    s.cancel_install();
    assert!(present::batch(&s, Lang::En).is_none());
    assert_eq!(s.queue.total, 0, "итог после отмены не показывается");
    s.check().unwrap();
    run(&mut s);
    assert_eq!(s.bulk_ids(), ids[1..], "первый остался обновлённым");
}

#[test]
fn single_install_has_no_counter() {
    let mut s = store("updates");
    s.install(&["who"]).unwrap();
    let batch = present::batch(&s, Lang::Ru).unwrap();
    assert_eq!((batch.title.as_str(), batch.percent), ("Who Filter", None));
}

#[test]
fn folder_can_be_picked_while_searching() {
    let mut s = store("searching");
    s.open();
    assert!(s.searching);
    let path = s.folder_choices()[0].0.clone();
    s.set_game(&path).unwrap();
    assert!(!s.searching);
    run(&mut s);
    assert!(s.game.valid);
}

#[test]
fn long_path_keeps_the_drive_and_the_last_folder() {
    for (full, short) in [
        (
            r"D:\Games\Old\Wrath of the Lich King",
            r"D:\…\Wrath of the Lich King",
        ),
        (r"D:\WoW\Lich\", r"D:\…\Lich"),
        ("/home/me/games/wow", "/…/wow"),
        (r"\\nas\games\a\wow", r"\\nas\games\…\wow"),
        /* сокращать нечего */
        (r"D:\WoW", r"D:\WoW"),
        ("/wow", "/wow"),
    ] {
        assert_eq!(present::short_path(full), short, "{full}");
    }
}

#[test]
fn games_list_switches_renames_and_removes() {
    let mut s = store("multi");
    s.open();
    run(&mut s);
    let [first, second] = [0, 1].map(|i| s.installations[i].path.clone());
    assert_eq!(s.game_name(&second), "Wrath of the Lich King");
    s.rename_game(&second, "  Тестовый ");
    assert_eq!(s.game_name(&second), "Тестовый");
    s.rename_game(&second, "");
    assert_eq!(s.game_name(&second), "Wrath of the Lich King");
    assert_eq!(s.update_count(&first), Some(3));
    assert_eq!(s.update_count(&second), None, "без проверки не придумываем");

    let ids = s.bulk_ids();
    s.install(&ids).unwrap();
    assert_eq!(s.set_game(&second), Err("err.switch-installing"));
    assert_eq!(s.remove_game(&second), Err("err.switch-installing"));
    assert_eq!(s.can(Can::Play), Err("err.play-installing"));
    run(&mut s);
    assert_eq!(s.update_count(&first), Some(0));

    s.remove_game(&first).unwrap();
    run(&mut s);
    assert_eq!(s.game.path, second);
    assert_eq!(s.installations.len(), 1);
}

#[test]
fn play_hides_the_button_until_the_game_closes_without_warnings() {
    let mut s = store("updates");
    s.play().unwrap();
    assert!(s.game.running);
    assert_eq!(s.banner(), None);
    assert!(s.journal.iter().all(|e| e.level != Level::Warn));
    run(&mut s);
    assert!(!s.game.running, "игра закрылась");
}

#[test]
fn closing_the_game_is_mentioned_only_next_to_an_update() {
    let mut s = store("running");
    assert_eq!(s.banner(), None);
    let ids = s.bulk_ids();
    s.install(&ids).unwrap();
    assert_eq!(s.banner().map(|b| b.case), Some(Case::U4));
}

#[test]
fn a_running_game_is_detected_only_while_there_is_no_game() {
    let mut script = super::sim::scenario("first");
    script.running = true;
    let mut s = Store::simulated(script, &super::data::CATALOG, || 0);
    s.open();
    run(&mut s);
    assert!(s.game.valid);
}

/* ---------- Удаление в имитации: все исходы ---------- */

fn removal(s: &Store) -> &Removal {
    s.removal.as_ref().unwrap()
}

#[test]
fn simulated_full_removal() {
    let mut s = store("current");
    s.open_removal(Scope::All).unwrap();
    assert_eq!(removal(&s).phase, Phase::Planning);
    run(&mut s);
    assert_eq!(removal(&s).phase, Phase::Confirm);
    s.run_removal();
    run(&mut s);
    assert_eq!(removal(&s).phase, Phase::Done);
    assert!(removal(&s).wiped);
    assert!(s.close_removal(), "программа закрывается");
}

#[test]
fn simulated_partial_removal_and_retry() {
    let mut s = store("wipe-partial");
    s.open_removal(Scope::All).unwrap();
    run(&mut s);
    s.run_removal();
    run(&mut s);
    assert_eq!(removal(&s).phase, Phase::Partial);
    assert_eq!(removal(&s).left.len(), 2);
    /* «Повторить» сначала показывает новый список */
    s.run_removal();
    run(&mut s);
    assert_eq!(removal(&s).phase, Phase::Confirm);
    s.run_removal();
    run(&mut s);
    assert_eq!(removal(&s).phase, Phase::Done);
}

#[test]
fn simulated_removal_waits_for_the_game() {
    let mut s = store("running");
    s.open_removal(Scope::All).unwrap();
    run(&mut s);
    s.run_removal();
    assert_eq!(removal(&s).phase, Phase::Waiting);
    assert!(!s.close_removal());
    assert!(s.removal.is_none());
    run(&mut s);
    assert!(s.addons.iter().any(|a| a.installed.is_some()), "отменено");
}

#[test]
fn simulated_one_addon() {
    let mut s = store("current");
    assert_eq!(s.open_removal(Scope::Addon("ui")), Err("err.needed"));
    assert!(!s.removal_blockers("ui").is_empty());
    s.open_removal(Scope::Addon("who")).unwrap();
    run(&mut s);
    assert_eq!(removal(&s).plan.addons, ["who"]);
    assert!(
        !removal(&s)
            .plan
            .rows
            .iter()
            .any(|r| r.step == Step::Settings)
    );
    let shown = |s: &Store| {
        let v = crate::controller_removal::view(removal(s), &|m| m.render(Lang::Ru));
        let text = |s: &str| s.lines().count();
        (v.data.phase.to_string(), v.rows.len(), text(&v.data.note))
    };
    let before = shown(&s);
    s.toggle_removal_settings();
    /* пока список пересчитывается, окно не пустеет, но удалять ещё нельзя */
    assert_eq!(removal(&s).phase, Phase::Planning);
    assert_eq!(shown(&s), before);
    s.run_removal();
    assert_eq!(removal(&s).phase, Phase::Planning);
    run(&mut s);
    assert_eq!(shown(&s), before);
    assert!(
        removal(&s)
            .plan
            .rows
            .iter()
            .any(|r| r.step == Step::Settings)
    );
    s.run_removal();
    run(&mut s);
    assert_eq!(removal(&s).phase, Phase::Done);
    assert!(!s.close_removal());
    run(&mut s);
    let who = s.addons.iter().find(|a| a.id == "who").unwrap();
    assert_eq!(who.installed, None);
    assert_eq!(s.open_removal(Scope::Addon("ui")), Err("err.needed"));
}
