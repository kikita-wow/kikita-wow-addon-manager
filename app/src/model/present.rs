//! Тексты и состояния, которые показывает окно (из `variant-b.js`).

use super::data::{Panel, msg};
use super::env::ModuleState;
use super::i18n::{Arg, Lang, Msg, tr};
use super::progress;
use super::store::{Action, Addon, Busy, JobStatus, Level, Stage, Store, module};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Filter {
    #[default]
    All,
    Update,
    Install,
}

impl Filter {
    pub const ALL: [Filter; 3] = [Filter::All, Filter::Update, Filter::Install];

    pub fn matches(self, a: &Addon) -> bool {
        match self {
            Filter::All => true,
            Filter::Update => matches!(a.action, Action::Update | Action::Repair),
            Filter::Install => a.action == Action::Install,
        }
    }

    /// Аддон с операцией остаётся в списке, пока виден её итог.
    pub fn shows(self, a: &Addon) -> bool {
        self.matches(a) || (self != Filter::All && a.job.is_some())
    }

    pub fn empty_text(self) -> &'static str {
        match self {
            Filter::All => "",
            Filter::Update => "filter.no-updates",
            Filter::Install => "filter.all-installed",
        }
    }
}

/// Подпись состояния модуля; `{1}` в ней — его имя.
pub fn module_status(state: ModuleState) -> &'static str {
    match state {
        ModuleState::Stopped => "module.stopped",
        ModuleState::Preparing => "module.preparing",
        ModuleState::Starting => "module.starting",
        ModuleState::Running => "module.running",
        ModuleState::Stopping => "module.stopping",
        ModuleState::OldProgram => "module.old",
        ModuleState::Unsupported => "module.unsupported",
    }
}

/// Кнопки модуля: `(запустить, остановить)`. Работающий можно остановить всегда,
/// даже когда в выбранной игре его аддона нет.
pub fn module_buttons(installed: bool, state: ModuleState) -> (bool, bool) {
    let on = module::active(state) || state == ModuleState::Stopping;
    (installed && !on, on)
}

pub fn action_label(a: Action) -> &'static str {
    match a {
        Action::Install => "action.install",
        Action::Update => "action.update",
        Action::Repair => "action.repair",
        Action::Current => "action.installed",
        Action::Unavailable => "action.unavailable",
    }
}

pub fn action_icon(a: Action) -> &'static str {
    match a {
        Action::Install => "download",
        Action::Update => "update",
        Action::Repair => "restore",
        Action::Current => "check-circle",
        Action::Unavailable => "x-circle",
    }
}

pub fn row_state(a: &Addon, s: &Store) -> Msg {
    let installed = a.installed.as_deref().unwrap_or("");
    let raw = |t: &str| Msg::with("raw", [Arg::from(t)]);
    if let Some(job) = &a.job {
        match job.status {
            JobStatus::Queued => return "row.queued".into(),
            JobStatus::Running => {
                let stage = Arg::Key(job.stage.short());
                return match job.percent {
                    Some(p) => Msg::with("row.running", [stage, Arg::Num(usize::from(p))]),
                    None => Msg::with("row.stage", [stage]),
                };
            }
            JobStatus::Error => return "row.error".into(),
            JobStatus::Done => {}
        }
    }
    if !s.game.valid {
        return Msg::with("row.available", [Arg::from(a.version())]);
    }
    if a.revoked.is_some() {
        return "revoked.row".into();
    }
    if a.excluded {
        return "row.not-in-build".into();
    }
    if let Some(m) = s.module(a.id)
        && m.state != ModuleState::Stopped
    {
        return s.module_msg(module_status(m.state), a.id);
    }
    let version = [Arg::from(installed)];
    match a.action {
        Action::Install => "row.missing".into(),
        Action::Update if a.model_only => "row.model-update".into(),
        Action::Update => raw(&format!("{installed} → {}", a.version())),
        Action::Repair => "row.repair".into(),
        Action::Unavailable if a.installed.is_none() => "row.missing".into(),
        Action::Unavailable => "row.unknown".into(),
        Action::Current if a.info.panel == Panel::Login && !s.login_configured() => {
            Msg::with("row.no-profile", version)
        }
        Action::Current => Msg::with("row.version", version),
    }
}

/// Значок состояния строки: (иконка или `spinner`, тон).
pub fn row_mark(a: &Addon, s: &Store) -> (&'static str, &'static str) {
    if a.running() {
        return ("spinner", "accent");
    }
    if a.job.as_ref().is_some_and(|j| j.status == JobStatus::Error) {
        return ("alert", "danger");
    }
    if !s.game.valid {
        return ("", "");
    }
    if a.revoked.is_some() {
        return ("alert", "warn");
    }
    if a.excluded {
        return ("x-circle", "muted");
    }
    if s.module(a.id)
        .is_some_and(|m| m.state == ModuleState::Running)
    {
        return ("mic", "ok");
    }
    match a.action {
        Action::Update => ("update", "accent"),
        Action::Repair => ("restore", "warn"),
        Action::Install => ("download", "muted"),
        Action::Unavailable => ("x-circle", "danger"),
        Action::Current if a.info.panel == Panel::Login && !s.login_configured() => {
            ("gear", "warn")
        }
        Action::Current => ("check-circle", "ok"),
    }
}

/// Итог последнего события для нижней строки: (уровень, значок, текст, полный текст).
pub fn last_event(s: &Store) -> Option<(Level, &'static str, &Msg, &[Msg])> {
    let (level, full) = (s.status.0, s.status.1.as_slice());
    let first = full.first()?;
    /* в итоге с ошибкой показываем строку об ошибке, а не первый успешный аддон */
    let line = if level == Level::Error {
        full.iter().find(|l| l.key != "log.done").unwrap_or(first)
    } else {
        first
    };
    let blocking = [
        msg::CLOSE_GAME,
        msg::STOP_VOICE,
        msg::OFFLINE,
        msg::LIMIT,
        "case.c8",
        "pending.game",
        msg::PICK_FOLDER,
        msg::INVALID_GAME,
    ];
    if s.busy.is_some() || blocking.contains(&line.key) {
        return None;
    }
    let icon = match level {
        Level::Ok => "check-circle",
        Level::Warn => "alert",
        Level::Error => "x-circle",
        Level::Info => "info",
    };
    Some((level, icon, line, full))
}

/// Этапы выбранного аддона: (подпись, состояние `done|active|error|wait`).
pub fn steps(a: &Addon) -> Vec<(&'static str, &'static str)> {
    let Some(job) = &a.job else { return Vec::new() };
    let mut names: Vec<(Stage, &'static str)> = Vec::new();
    if !job.repair && !a.model_only {
        names.extend([
            (Stage::Download, "step.download"),
            (Stage::Verify, "step.verify"),
            (Stage::Backup, "step.backup"),
            (Stage::Replace, "step.replace"),
        ]);
    }
    if a.info.panel != Panel::None && !a.model_only {
        names.push((Stage::Module, "step.module"));
    }
    if a.info.panel == Panel::Background {
        names.push((Stage::Model, "step.model"));
        if a.model_only {
            names.push((Stage::ModelCheck, "step.verify"));
        }
    }
    let failed = job.status == JobStatus::Error || job.stage == Stage::Rollback;
    let at = if job.status == JobStatus::Done {
        names.len() as isize
    } else {
        let stage = if failed {
            job.failed_stage
        } else {
            Some(job.stage)
        };
        /* проверка состоит из двух внутренних этапов */
        let stage = stage.map(|s| match s {
            Stage::Sha => Stage::Verify,
            Stage::ModelCheck if !a.model_only => Stage::Model,
            other => other,
        });
        names
            .iter()
            .position(|n| Some(n.0) == stage)
            .map_or(-1, |p| p as isize)
    };
    names
        .iter()
        .enumerate()
        .map(|(i, (_, label))| {
            let i = i as isize;
            let state = if i < at {
                "done"
            } else if i == at {
                if failed { "error" } else { "active" }
            } else {
                "wait"
            };
            (*label, state)
        })
        .collect()
}

/// Строка загрузки аддона: полная и для узкого окна.
#[derive(Debug)]
pub struct Download {
    pub line: String,
    pub short: String,
    /// `None` — размер неизвестен, полосы нет.
    pub percent: Option<u8>,
}

/// `None`, пока аддон не загружается: у проверки и установки процента нет.
pub fn download(s: &Store, id: &str, lang: Lang) -> Option<Download> {
    let view = s.job_view(id)?;
    Some(Download {
        line: progress::describe(lang, &view, false),
        short: progress::describe(lang, &view, true),
        percent: view.percent,
    })
}

/// Полоса хода установки с кнопкой «Отмена».
#[derive(Debug)]
pub struct Batch {
    pub title: String,
    pub line: String,
    /// Только для очереди из нескольких аддонов.
    pub percent: Option<u8>,
    pub can_cancel: bool,
}

pub fn batch(s: &Store, lang: Lang) -> Option<Batch> {
    let overall = s.overall()?;
    let addon = s.installing()?;
    let many = overall.total > 1;
    let title = if many {
        let count = Msg::with(
            "progress.overall",
            [Arg::Num(overall.index), Arg::Num(overall.total)],
        );
        format!("{} · {}", count.render(lang), addon.info.short)
    } else {
        addon.info.short.to_string()
    };
    let can_cancel = s.can_cancel_install();
    let line = match addon.job.as_ref() {
        Some(_) if can_cancel && many => progress::describe(lang, &overall.view, true),
        Some(job) => tr(lang, job.stage.label()).to_string(),
        None => String::new(),
    };
    Some(Batch {
        title,
        line,
        percent: overall.view.percent.filter(|_| many),
        can_cancel,
    })
}

pub fn check_time(s: &Store) -> Msg {
    match s.checked_at {
        _ if s.busy == Some(Busy::Checking) => "check.running".into(),
        Some(t) if s.checked => Msg::with(
            "check.at",
            [Arg::Text(format!(
                "{:02}:{:02}",
                t / 3600 % 24,
                t / 60 % 60
            ))],
        ),
        _ => "check.never".into(),
    }
}

/// Путь, не влезающий целиком: диск и последняя папка — `D:\…\Папка`, `/…/папка`.
pub fn short_path(path: &str) -> String {
    let sep = if path.contains('\\') { '\\' } else { '/' };
    let trimmed = path.trim_end_matches(['\\', '/']);
    /* у сетевой папки «диск» — это сервер и общая папка */
    let (head, rest) = match trimmed.strip_prefix("\\\\") {
        Some(unc) => {
            let end = unc.match_indices('\\').nth(1).map_or(unc.len(), |m| m.0);
            trimmed.split_at(end + 2)
        }
        None => trimmed.split_at(trimmed.find(sep).unwrap_or(trimmed.len())),
    };
    match rest.trim_start_matches(sep).rsplit_once(sep) {
        Some((_, last)) => format!("{head}{sep}…{sep}{last}"),
        None => path.to_string(),
    }
}

pub fn clock_text(t: u32) -> String {
    format!("{:02}:{:02}:{:02}", t / 3600 % 24, t / 60 % 60, t % 60)
}
