//! Окно удаления: подписи и строки по состоянию модели.

use std::path::Path;

use kikita_game::uninstall::{Reason, Step};

use crate::model::data::{self, Panel};
use crate::model::env::Scope;
use crate::model::i18n::{Arg, Msg};
use crate::model::store::{Phase, Removal};
use crate::*;

/// Больше строк остатка окно не показывает: остальное есть в журнале.
const MAX_LEFT: usize = 8;

fn step_name(step: Step) -> &'static str {
    match step {
        Step::Voice => "wipe.step-voice",
        Step::Copies => "wipe.step-copies",
        Step::Addons => "wipe.step-addons",
        Step::Settings => "wipe.step-settings",
        Step::Models => "wipe.step-models",
        Step::Passwords => "wipe.step-passwords",
        Step::Shortcuts => "wipe.step-shortcuts",
        Step::Autostart => "wipe.step-autostart",
        Step::Data => "wipe.step-data",
        Step::Program => "wipe.step-program",
    }
}

fn reason_name(reason: Reason) -> &'static str {
    match reason {
        Reason::Busy => "reason.busy",
        Reason::Denied => "reason.denied",
        Reason::Link => "reason.link",
        Reason::NotEmpty => "reason.not-empty",
        Reason::OutsideRoot => "reason.outside",
        Reason::Unavailable => "reason.unavailable",
        Reason::AnotherOperation => "reason.other-operation",
        Reason::Kept => "reason.kept",
        Reason::Cancelled => "reason.cancelled",
        Reason::Io => "reason.io",
    }
}

fn size(bytes: u64) -> Msg {
    match bytes {
        0..1_000_000 => Msg::with("wipe.kb", [Arg::Num(bytes.div_ceil(1000) as usize)]),
        1_000_000..1_000_000_000 => Msg::with("wipe.mb", [Arg::Num((bytes / 1_000_000) as usize)]),
        _ => {
            let tenths = bytes / 100_000_000;
            let text = format!("{}.{}", tenths / 10, tenths % 10);
            Msg::with("wipe.gb", [Arg::Text(text)])
        }
    }
}

/// Папки аддонов одним списком по играм.
fn grouped(paths: &[String], show: &dyn Fn(Msg) -> String) -> String {
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for path in paths {
        let cut = path.rfind(['\\', '/']).unwrap_or(0);
        let (dir, name) = (&path[..cut], &path[cut..]);
        let name = name.trim_start_matches(['\\', '/']).to_string();
        match groups.iter_mut().find(|g| g.0 == dir) {
            Some(g) => g.1.push(name),
            None => groups.push((dir.into(), vec![name])),
        }
    }
    groups
        .into_iter()
        .map(|(dir, names)| {
            let names = show(Msg::with("raw", [Arg::Text(names.join(", "))]));
            format!("{dir}\n{names}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub struct View {
    pub title: Msg,
    pub data: WipeData,
    pub rows: Vec<WipeRow>,
}

fn addon_name(id: &str) -> Arg {
    data::ADDONS
        .iter()
        .find(|a| a.id == id)
        .map_or_else(|| Arg::from(""), |a| Arg::from(a.short))
}

pub fn view(r: &Removal, show: &dyn Fn(Msg) -> String) -> View {
    let all = r.scope == Scope::All;
    let name = match r.scope {
        Scope::All => Arg::from(""),
        Scope::Addon(id) => addon_name(id),
    };
    let mut rows = Vec::new();
    let mut text = Vec::new();
    let mut note = Vec::new();
    let mut add = |title: String, detail: String, state: &str| {
        rows.push(WipeRow {
            title: title.into(),
            detail: detail.into(),
            state: state.into(),
        });
    };
    let plan = &r.plan;
    let residue = !plan.left.is_empty() || !plan.unknown.is_empty();
    let empty = plan.rows.is_empty() && !residue;
    let phase = match r.phase {
        /* флажок не должен убирать содержимое окна: иначе оно прыгает */
        Phase::Planning if r.refreshing => "confirm",
        Phase::Planning => "planning",
        Phase::Confirm if empty => "nothing",
        Phase::Confirm if plan.rows.is_empty() => "blocked",
        Phase::Confirm => "confirm",
        Phase::Waiting => "waiting",
        Phase::Running => "running",
        Phase::Done => "done",
        Phase::Partial => "partial",
    };
    let title = match r.phase {
        Phase::Planning | Phase::Confirm if all => Msg::from("wipe.title"),
        Phase::Planning | Phase::Confirm => Msg::with("wipe.title-one", [name.clone()]),
        Phase::Waiting => Msg::from("wipe.title-wait"),
        Phase::Running => Msg::from("wipe.title-run"),
        Phase::Done => Msg::from("wipe.title-done"),
        Phase::Partial => Msg::from("wipe.title-partial"),
    };
    let remains = plan
        .remains
        .as_ref()
        .map(|p| show(Msg::with("wipe.exe", [Arg::Text(p.clone())])))
        .or_else(|| {
            plan.rows
                .iter()
                .any(|r| r.step == Step::Program)
                .then(|| show("wipe.exe-after".into()))
        });
    match phase {
        "planning" => text.push(show("wipe.planning".into())),
        "nothing" => {
            text.push(show("wipe.nothing".into()));
            note.extend(remains);
        }
        "confirm" | "blocked" => {
            if phase == "blocked" {
                text.push(show("wipe.blocked".into()));
            }
            /* о настройках одного аддона говорит строка под флажком: высота окна не меняется */
            for row in plan
                .rows
                .iter()
                .filter(|row| all || row.step != Step::Settings)
            {
                let bytes = show(size(row.bytes));
                let files = || Arg::Count("count.files", row.files);
                let detail = match row.step {
                    Step::Addons => format!("{}\n{bytes}", grouped(&row.paths, show)),
                    Step::Copies | Step::Models => bytes,
                    Step::Settings => show(Msg::with("wipe.in-wtf", [files()])),
                    Step::Data => row.paths.join("\n"),
                    Step::Passwords => {
                        show(Msg::with("raw", [Arg::Count("count.passwords", row.files)]))
                    }
                    _ => row.paths.join("\n"),
                };
                add(show(step_name(row.step).into()), detail, "");
            }
            /* что останется и почему — до подтверждения */
            if phase == "confirm" && residue {
                add(show("wipe.will-stay".into()), String::new(), "");
            }
            for (_, path, reason) in plan.left.iter().take(MAX_LEFT) {
                let key = match reason {
                    Reason::Kept => "reason.needed",
                    other => reason_name(*other),
                };
                add(path.clone(), show(key.into()), "");
            }
            if plan.left.len() > MAX_LEFT {
                let more = Arg::Num(plan.left.len() - MAX_LEFT);
                note.push(show(Msg::with("wipe.more", [more])));
            }
            for path in &plan.unknown {
                add(path.clone(), show("reason.unknown-client".into()), "");
            }
            if all {
                text.push(show("wipe.stays".into()));
                if phase == "confirm" {
                    note.extend(remains);
                }
            } else {
                let shared: Vec<&str> = data::ADDONS
                    .iter()
                    .filter(|a| a.library && a.panel == Panel::None)
                    .filter(|a| plan.addons.contains(&a.id) && r.scope != Scope::Addon(a.id))
                    .map(|a| a.short)
                    .collect();
                if !shared.is_empty() {
                    let names = Arg::Text(shared.join(", "));
                    text.push(show(Msg::with("wipe.shared", [names])));
                }
                let key = if r.settings {
                    "wipe.settings-go"
                } else {
                    "wipe.settings-stay"
                };
                text.push(show(key.into()));
                if plan.rows.iter().any(|row| row.step == Step::Passwords) {
                    text.push(show("wipe.profile-goes".into()));
                }
            }
        }
        "waiting" => text.push(show("wipe.waiting".into())),
        "running" => {
            let now = r.current;
            for row in &plan.rows {
                let state = match now {
                    Some(now) if row.step < now => "done",
                    Some(now) if row.step == now => "active",
                    _ => "wait",
                };
                add(show(step_name(row.step).into()), String::new(), state);
            }
        }
        "done" => {
            text.push(show(if all {
                "wipe.done".into()
            } else {
                Msg::with("wipe.done-one", [name.clone()])
            }));
            note.extend(remains);
        }
        _ => {
            text.push(show("wipe.left".into()));
            for (step, path, reason) in r.left.iter().take(MAX_LEFT) {
                add(
                    if path.is_empty() {
                        show(step_name(*step).into())
                    } else {
                        Path::new(path).display().to_string()
                    },
                    show(
                        /* «оставлено» из плана — это нужное чужому аддону */
                        if *reason == Reason::Kept
                            && plan.left.iter().any(|l| l.1 == *path && l.2 == *reason)
                        {
                            "reason.needed".into()
                        } else {
                            reason_name(*reason).into()
                        },
                    ),
                    "",
                );
            }
            for path in &plan.unknown {
                add(path.clone(), show("reason.unknown-client".into()), "");
            }
            if r.left.len() > MAX_LEFT {
                let more = Arg::Num(r.left.len() - MAX_LEFT);
                note.push(show(Msg::with("wipe.more", [more])));
            }
            if r.wiped {
                note.extend(remains);
            }
        }
    }
    /* в подтверждении сначала список, потом пояснения */
    if phase == "confirm" {
        note.splice(0..0, text.drain(..));
    }
    View {
        title,
        data: WipeData {
            phase: phase.into(),
            text: text.join("\n").into(),
            note: note.join("\n").into(),
            check: !all && phase == "confirm",
            checked: r.settings,
            quit: r.wiped,
        },
        rows,
    }
}
