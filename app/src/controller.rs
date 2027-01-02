//! Связь модели с окном: действия из UI меняют модель, `render` обновляет свойства поэлементно.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, VecModel};

use crate::controller_removal;
use crate::model::cases::{Case, CaseAction, Spec};
use crate::model::data::{self, Panel, msg};
use crate::model::env::ModuleState;
use crate::model::env::Scope;
use crate::model::env::{ProgramEvent, Reasons};
use crate::model::i18n::{Arg, LANGUAGES, Lang, Msg, join, tr};
use crate::model::login::{error_key, stage_key};
use crate::model::present::{self, Filter};
use crate::model::report::{self, Report};
use crate::model::speech::ModelUpdate;
use crate::model::store::ProgramPhase;
use crate::model::store::login::Note;
use crate::model::store::module::problem_key;
use crate::model::store::{Action, Busy, Can, JobStatus, Level, Stage, Store, UNKNOWN};
use crate::platform::tray::{self, Tray};
use crate::prefs::{self, Mode};
use crate::*;
use kikita_login::{ErrorCode, Secret};

/// Заменяет содержимое модели, трогая только изменившиеся строки.
fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, items: Vec<T>) {
    while model.row_count() > items.len() {
        model.remove(model.row_count() - 1);
    }
    for (i, item) in items.into_iter().enumerate() {
        match model.row_data(i) {
            Some(old) if old == item => {}
            Some(_) => model.set_row_data(i, item),
            None => model.push(item),
        }
    }
}

fn s(text: impl AsRef<str>) -> SharedString {
    text.as_ref().into()
}

/// Один раз: куда делось окно.
const TRAY_HINT: &str = "tray.txt";

/// Тень, скругления и значок ставятся, когда окно winit уже создано.
pub fn dress(ui: &AppWindow) -> Result<(), slint::EventLoopError> {
    let weak = ui.as_weak();
    slint::spawn_local(async move {
        let Some(ui) = weak.upgrade() else { return };
        /* окно winit создаётся уже внутри цикла событий */
        if ui.window().winit_window().await.is_ok() {
            if let Some(light) = crate::platform::decorate(ui.window())
                && cfg!(not(windows))
            {
                ui.global::<Theme>().set_light(light);
            }
            ui.invoke_system_changed();
        }
    })?;
    Ok(())
}

fn level_name(l: Level) -> &'static str {
    match l {
        Level::Info => "info",
        Level::Ok => "ok",
        Level::Warn => "warn",
        Level::Error => "error",
    }
}

struct Models {
    rows: Rc<VecModel<Row>>,
    steps: Rc<VecModel<Step>>,
    notes: Rc<VecModel<SharedString>>,
    journal: Rc<VecModel<JournalRow>>,
    toasts: Rc<VecModel<ToastRow>>,
    paths: Rc<VecModel<PathRow>>,
    counts: Rc<VecModel<i32>>,
    packs: Rc<VecModel<PackRow>>,
    langs: Rc<VecModel<LangRow>>,
    problems: Rc<VecModel<SharedString>>,
    found: Rc<VecModel<PathRow>>,
    versions: Rc<VecModel<VersionRow>>,
    wipe: Rc<VecModel<WipeRow>>,
    games: Rc<VecModel<GameRow>>,
    lang_labels: Rc<VecModel<SharedString>>,
}

thread_local! {
    /// Язык для `Tr.get`: только поток окна.
    static CURRENT: std::cell::Cell<Lang> = const { std::cell::Cell::new(Lang::Ru) };
}

/// Начальные настройки окна.
pub struct Start {
    pub mode: Mode,
    pub forced: bool,
    pub system_light: bool,
    pub lang_choice: Option<Lang>,
    pub lang_forced: bool,
    pub system_lang: Lang,
    /// Данные имитируются: об этом сказано в заголовке и «О программе».
    pub simulated: bool,
    /// Где хранить выбор темы и языка.
    pub prefs: Vec<std::path::PathBuf>,
    /// Репозиторий программы и почта из описания источников.
    pub repository: String,
    pub author: String,
    pub support: String,
    pub contact: String,
}

/// Имя строки самой программы среди строк списка.
const APP_ROW: &str = "app";

#[derive(Default)]
struct DialogWords {
    title: &'static str,
    subtitle: &'static str,
    text: &'static str,
    confirm: &'static str,
    password_hint: &'static str,
    error: &'static str,
    /// Набор моделей, который просят удалить: `(имена языков, МБ)`.
    pack: Option<(String, usize)>,
}

pub struct Controller {
    ui: slint::Weak<AppWindow>,
    me: Weak<RefCell<Controller>>,
    pub store: Store,
    models: Models,
    filter: Filter,
    current: usize,
    mode: Mode,
    system_light: bool,
    system_lang: Lang,
    /// `None` — язык системы.
    lang_choice: Option<Lang>,
    lang_forced: bool,
    /// Действующий язык: от него зависят все подписи.
    lang: Lang,
    toast_texts: Vec<(i32, Msg)>,
    /// Тема задана аргументом: выбор не читается и не пишется.
    forced: bool,
    prefs_dirs: Vec<std::path::PathBuf>,
    seen_epoch: u32,
    was_busy: Option<Busy>,
    shown_card: Option<usize>,
    job_open: bool,
    cursor: i32,
    card_seq: i32,
    repeat: bool,
    speech_open: bool,
    settings_open: bool,
    icon_noted: bool,
    cursor_lang: usize,
    dialog_open: bool,
    dialog: DialogData,
    dialog_words: DialogWords,
    pending_confirm: String,
    repository: String,
    author: String,
    support: String,
    contact: String,
    report: Option<Report>,
    /// Данные имитируются.
    simulated: bool,
    journal_seen: u64,
    next_toast: i32,
    tray: Option<Tray>,
    /// Окно спрятано в значок.
    hidden: bool,
    /// Открыта карточка самой программы.
    program_selected: bool,
    /// Игрок сам выбирал строку: появление обновления программы его не уводит.
    chose: bool,
    /// Окно уже закрывается ради новой версии.
    restarting: bool,
    program_listed: bool,
}

impl Controller {
    pub fn new(ui: &AppWindow, store: Store, start: Start) -> Rc<RefCell<Self>> {
        let Start {
            mode,
            forced,
            system_light,
            lang_choice,
            lang_forced,
            system_lang,
            simulated,
            prefs: prefs_dirs,
            repository,
            author,
            support,
            contact,
        } = start;
        let lang = lang_choice.unwrap_or(system_lang);
        let models = Models {
            rows: Rc::new(VecModel::default()),
            steps: Rc::new(VecModel::default()),
            notes: Rc::new(VecModel::default()),
            journal: Rc::new(VecModel::default()),
            toasts: Rc::new(VecModel::default()),
            paths: Rc::new(VecModel::default()),
            counts: Rc::new(VecModel::from(vec![0, 0, 0])),
            packs: Rc::new(VecModel::default()),
            langs: Rc::new(VecModel::default()),
            problems: Rc::new(VecModel::default()),
            found: Rc::new(VecModel::default()),
            versions: Rc::new(VecModel::default()),
            wipe: Rc::new(VecModel::default()),
            games: Rc::new(VecModel::default()),
            lang_labels: Rc::new(VecModel::default()),
        };
        let app = ui.global::<AppData>();
        app.set_rows(ModelRc::from(models.rows.clone()));
        app.set_steps(ModelRc::from(models.steps.clone()));
        app.set_notes(ModelRc::from(models.notes.clone()));
        app.set_journal(ModelRc::from(models.journal.clone()));
        app.set_toasts(ModelRc::from(models.toasts.clone()));
        app.set_paths(ModelRc::from(models.paths.clone()));
        app.set_counts(ModelRc::from(models.counts.clone()));
        app.set_packs(ModelRc::from(models.packs.clone()));
        app.set_langs(ModelRc::from(models.langs.clone()));
        app.set_problems(ModelRc::from(models.problems.clone()));
        app.set_found(ModelRc::from(models.found.clone()));
        app.set_versions(ModelRc::from(models.versions.clone()));
        app.set_wipe_rows(ModelRc::from(models.wipe.clone()));
        app.set_games(ModelRc::from(models.games.clone()));
        app.set_lang_labels(ModelRc::from(models.lang_labels.clone()));
        app.set_simulated(simulated);
        app.set_app_version(s(data::APP_VERSION));
        app.set_client_names(s(store.catalog.client_names()));
        app.set_ui_langs(ModelRc::new(VecModel::from(
            LANGUAGES
                .iter()
                .map(|l| UiLang {
                    code: s(l.code),
                    name: s(l.name),
                })
                .collect::<Vec<_>>(),
        )));

        let c = Rc::new(RefCell::new(Controller {
            ui: ui.as_weak(),
            me: Weak::new(),
            store,
            models,
            filter: Filter::All,
            current: 0,
            mode,
            system_light,
            system_lang,
            lang_choice,
            lang_forced,
            lang,
            toast_texts: Vec::new(),
            forced,
            prefs_dirs,
            seen_epoch: 0,
            was_busy: None,
            shown_card: None,
            job_open: false,
            cursor: -1,
            card_seq: 0,
            repeat: false,
            speech_open: false,
            settings_open: false,
            icon_noted: false,
            cursor_lang: 0,
            dialog_open: false,
            dialog: DialogData::default(),
            dialog_words: DialogWords::default(),
            pending_confirm: String::new(),
            repository,
            author,
            support,
            contact,
            report: None,
            simulated,
            journal_seen: 0,
            next_toast: 0,
            tray: None,
            hidden: false,
            program_selected: false,
            chose: false,
            restarting: false,
            program_listed: false,
        }));
        c.borrow_mut().me = Rc::downgrade(&c);
        {
            let c = c.borrow();
            let data = ui.global::<AppData>();
            data.set_author(s(report::author(&c.author).unwrap_or_default()));
            data.set_support(c.support.starts_with("https://"));
        }

        let words = ui.global::<Tr>();
        words.on_get(|_, key| s(tr(CURRENT.get(), &key)));
        CURRENT.set(lang);

        let act = ui.global::<Act>();
        let weak = Rc::downgrade(&c);
        act.on_run(move |name, arg| {
            if let Some(c) = weak.upgrade() {
                c.borrow_mut().run(&name, &arg);
            }
        });
        let weak = Rc::downgrade(&c);
        act.on_rename(move |path, name| {
            if let Some(c) = weak.upgrade()
                && let Ok(mut c) = c.try_borrow_mut()
            {
                c.store.rename_game(&path, &name);
                c.render();
            }
        });
        let weak = Rc::downgrade(&c);
        act.on_save_profile(move |folder, server, account, password| {
            if let Some(c) = weak.upgrade() {
                c.borrow_mut()
                    .save_profile(&folder, &server, &account, password.into());
            }
        });
        c
    }

    pub fn attach_tray(&mut self, tray: Option<Tray>, hidden: bool) {
        self.tray = tray;
        self.hidden = hidden;
        self.sync_tray();
    }

    /// Значок есть, пока окно спрятано или работает модуль.
    fn sync_tray(&mut self) {
        let active: Vec<_> = self
            .store
            .modules
            .iter()
            .filter(|m| m.active())
            .map(|m| self.show(&self.store.module_msg("tray.stop", m.id)).into())
            .collect();
        let view = tray::View {
            visible: self.hidden || !active.is_empty(),
            open: self.text("tray.open").into(),
            items: active,
            exit: self.text("tray.exit").into(),
        };
        if let Some(tray) = &mut self.tray {
            tray.show(view);
        }
    }

    /// Крестик: при работающем модуле прячет окно в значок, иначе завершает программу.
    fn close_window(&mut self, ui: &AppWindow) {
        if self.tray.is_none() || !self.store.keeps_alive() {
            let _ = ui.hide();
            let _ = slint::quit_event_loop();
            return;
        }
        self.hidden = true;
        let _ = ui.hide();
        self.sync_tray();
        if prefs::load(&self.prefs_dirs, TRAY_HINT).is_empty() {
            let running: Vec<_> = self.store.modules.iter().filter(|m| m.active()).collect();
            if let (Some(tray), Some(m)) = (&self.tray, running.first()) {
                tray.balloon(&self.show(&self.store.module_msg("tray.hint", m.id)));
                if self.keeps_prefs() {
                    prefs::save(&self.prefs_dirs, TRAY_HINT, "shown");
                }
            }
        }
    }

    fn reveal(&mut self, ui: &AppWindow) {
        self.hidden = false;
        let _ = ui.show();
        ui.window().set_minimized(false);
        ui.window().with_winit_window(|w| w.focus_window());
        let _ = dress(ui);
        self.store.probe();
    }

    /// Окно получило внимание игрока.
    pub fn focused(&mut self) {
        self.store.probe();
        self.render();
    }

    /// Значок окна не поставлен: не терять молча.
    pub fn note_icon_missing(&mut self) {
        if !self.icon_noted
            && self
                .ui
                .upgrade()
                .is_some_and(|ui| ui.window().with_winit_window(|_| ()).is_some())
        {
            self.icon_noted = true;
            self.store.warn("log.icon-failed");
            self.render();
        }
    }

    pub fn system_light(&self) -> bool {
        self.system_light
    }

    /// Раскрывает «Подробности» для снимка.
    pub fn show_details(&mut self) {
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<AppData>().set_details(true);
        }
    }

    /// Наводит указатель для снимка подсказки.
    pub fn hover(&mut self, x: f32, y: f32) {
        if let Some(ui) = self.ui.upgrade() {
            let position = slint::LogicalPosition::new(x, y);
            ui.window()
                .dispatch_event(slint::platform::WindowEvent::PointerMoved { position });
        }
    }

    pub fn set_system_light(&mut self, light: bool) {
        if self.system_light != light {
            self.system_light = light;
            self.render();
        }
    }

    /// Строка по ключу; `{0}` в ней — название клиента.
    fn text(&self, key: &str) -> SharedString {
        s(tr(self.lang, key).replace("{0}", self.store.game.client.short))
    }

    fn why(&self, r: Result<(), &str>) -> (bool, SharedString) {
        match r {
            Ok(()) => (false, SharedString::new()),
            Err(key) => (true, self.text(key)),
        }
    }

    fn show(&self, msg: &Msg) -> SharedString {
        s(msg.render(self.lang))
    }

    /// Переключает язык окна на действующий.
    fn apply_lang(&mut self) {
        let lang = self.lang_choice.unwrap_or(self.system_lang);
        if lang == self.lang {
            return;
        }
        self.lang = lang;
        CURRENT.set(lang);
        self.journal_seen = u64::MAX;
        for i in 0..self.models.toasts.row_count() {
            let Some(mut row) = self.models.toasts.row_data(i) else {
                continue;
            };
            if let Some((_, msg)) = self.toast_texts.iter().find(|t| t.0 == row.id) {
                row.text = s(msg.render(lang));
                self.models.toasts.set_row_data(i, row);
            }
        }
        if let Some(ui) = self.ui.upgrade() {
            let words = ui.global::<Tr>();
            words.set_rev(words.get_rev() + 1);
        }
    }

    pub fn set_system_lang(&mut self, lang: Lang) {
        if self.system_lang != lang {
            self.system_lang = lang;
            self.apply_lang();
            self.render();
        }
    }

    fn later(&self, ms: u64, f: impl FnOnce(&mut Controller) + 'static) {
        let me = self.me.clone();
        Timer::single_shot(Duration::from_millis(ms), move || {
            if let Some(c) = me.upgrade() {
                f(&mut c.borrow_mut());
            }
        });
    }

    fn pump(&mut self) {
        for t in self.store.take_timers() {
            self.later(t.ms, move |c| {
                c.store.fire(t.epoch, t.event);
                c.render();
            });
        }
    }

    pub fn toast(&mut self, msg: impl Into<Msg>, tone: &str) {
        let mut msg = msg.into();
        if msg.args.is_empty() {
            msg.args.push(Arg::from(self.store.game.client.short));
        }
        self.next_toast += 1;
        let id = self.next_toast;
        self.models.toasts.push(ToastRow {
            id,
            text: self.show(&msg),
            tone: s(tone),
        });
        self.toast_texts.push((id, msg));
        if self.toast_texts.len() > 3 {
            self.toast_texts.remove(0);
        }
        while self.models.toasts.row_count() > 3 {
            self.models.toasts.remove(0);
        }
        self.later(4500, move |c| c.close_toast(id));
    }

    fn close_toast(&mut self, id: i32) {
        let find = move |m: &VecModel<ToastRow>| {
            (0..m.row_count()).find(|&i| m.row_data(i).is_some_and(|t| t.id == id))
        };
        let Some(i) = find(&self.models.toasts) else {
            return;
        };
        if let Some(mut row) = self.models.toasts.row_data(i) {
            row.tone = s("gone");
            self.models.toasts.set_row_data(i, row);
        }
        self.later(220, move |c| {
            if let Some(i) = find(&c.models.toasts) {
                c.models.toasts.remove(i);
            }
        });
    }

    /* ---------- Диалоги ---------- */
    fn open_dialog(&mut self, kind: &str, title: &'static str, subtitle: &'static str, width: f32) {
        self.dialog_words = DialogWords {
            title,
            subtitle,
            ..Default::default()
        };
        self.dialog = DialogData {
            open: true,
            kind: s(kind),
            width,
            ..Default::default()
        };
        self.dialog_open = true;
    }

    fn close_dialog(&mut self) {
        if !self.dialog_open {
            return;
        }
        self.dialog_open = false;
        self.dialog.open = false;
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Ui>().set_modal(false);
            ui.global::<AppData>().set_dialog(self.dialog.clone());
            let g = ui.global::<Ui>();
            g.set_restore_seq(g.get_restore_seq() + 1);
        }
    }

    fn deny_toast(&mut self, what: Can) -> bool {
        match self.store.can(what) {
            Ok(()) => false,
            Err(e) => {
                self.toast(e, "warn");
                true
            }
        }
    }

    fn confirm_pack(&mut self, pack: &str) {
        let id = self.store.addons[self.current].id;
        if let Err(e) = self.store.can_remove_pack(id, pack) {
            self.toast(e, "warn");
            return;
        }
        let found = self.store.module(id).and_then(|m| {
            let pack = m.speech.packs().into_iter().find(|p| p.key == pack)?;
            Some((pack.names, (pack.bytes / 1_000_000) as usize))
        });
        self.open_dialog("confirm", "dlg.remove-pack", "", 420.0);
        self.dialog_words.confirm = "dlg.delete";
        self.dialog_words.pack = found;
        self.pending_confirm = format!("pack:{pack}");
    }

    fn open_confirm(&mut self, what: &str) {
        if let Some(pack) = what.strip_prefix("pack:") {
            self.confirm_pack(pack);
            return;
        }
        let (can, title, text) = match what {
            "delete-profile" => (
                Can::DeleteProfile,
                "dlg.delete-profile",
                msg::CONFIRM_FORGET,
            ),
            _ => return,
        };
        if self.deny_toast(can) {
            return;
        }
        self.open_dialog("confirm", title, "", 420.0);
        self.dialog_words.text = text;
        self.dialog_words.confirm = "dlg.delete";
        self.pending_confirm = what.into();
    }

    fn do_confirm(&mut self) {
        if let Some(pack) = self.pending_confirm.strip_prefix("pack:").map(String::from) {
            self.pending_confirm.clear();
            self.close_dialog();
            let id = self.store.addons[self.current].id;
            if let Err(e) = self.store.remove_pack(id, &pack) {
                self.toast(e, "warn");
            }
            return;
        }
        let result = match self.pending_confirm.as_str() {
            "delete-profile" => self.store.delete_profile(),
            _ => return,
        };
        self.pending_confirm.clear();
        self.close_dialog();
        if let Err(e) = result {
            self.toast(e, "warn");
        }
    }

    /// Текст собирается при открытии и не меняется, пока окно открыто.
    fn open_report(&mut self) {
        let report = report::build(
            &self.store,
            self.lang,
            data::APP_VERSION,
            &crate::platform::system_name(),
        );
        let link = report::link(&self.repository, &report, tr(self.lang, "report.cut"));
        self.open_dialog("report", "report.title", "report.sub", 560.0);
        self.dialog.link = link.is_some();
        let mut notes = Vec::new();
        if link.is_some_and(|l| l.cut) {
            notes.push(Msg::from("report.long"));
        }
        if !self.contact.is_empty() {
            let contact = Arg::Text(self.contact.clone());
            notes.push(Msg::with("report.mail", [contact]));
        }
        self.dialog.note = s(join(self.lang, &notes));
        self.report = Some(report);
    }

    fn copy_report(&mut self, ui: &AppWindow) {
        if let Some(report) = &self.report {
            ui.invoke_copy_text(s(&report.body));
            self.toast("report.copied", "ok");
        }
    }

    fn report_to_github(&mut self) {
        let cut = tr(self.lang, "report.cut");
        let Some(link) = self
            .report
            .as_ref()
            .and_then(|r| report::link(&self.repository, r, cut))
        else {
            return;
        };
        /* имитация не трогает браузер */
        if self.simulated {
            self.toast("report.trial", "info");
        } else if !crate::platform::open_url(&link.url) {
            self.toast("report.failed", "warn");
        } else if link.cut {
            self.toast("report.long", "warn");
        }
    }

    fn open_page(&mut self, address: &str) {
        /* имитация не трогает браузер */
        if !self.simulated && address.starts_with("https://") && !crate::platform::open_url(address)
        {
            self.toast("report.failed", "warn");
        }
    }

    fn open_profile(&mut self) {
        if self.deny_toast(Can::SaveProfile) {
            return;
        }
        self.open_dialog("profile", "dlg.profile", "dlg.profile-sub", 500.0);
        let (folder, server, account) = match &self.store.login.profile {
            Some(p) => (p.wtf_account.clone(), p.server.clone(), p.account.clone()),
            None => {
                let (folder, server) = self.store.login_hints();
                (folder, server, String::new())
            }
        };
        self.dialog.folder = s(&folder);
        self.dialog.server = s(&server);
        self.dialog.account = s(&account);
        let saved = self
            .store
            .login
            .profile
            .as_ref()
            .is_some_and(|p| p.password_saved);
        self.dialog_words.password_hint = if saved {
            "dlg.password-keep"
        } else if self.simulated {
            "dlg.password-trial"
        } else {
            "login.vault"
        };
    }

    /// `password` сразу превращается в `Secret`; окно своё поле уже стёрло.
    fn save_profile(&mut self, folder: &str, server: &str, account: &str, password: String) {
        let password = (!password.is_empty()).then(|| Secret::from_string(password));
        if !self.dialog_open {
            return;
        }
        self.dialog.folder = s(folder);
        self.dialog.server = s(server);
        self.dialog.account = s(account);
        self.dialog.error_field = SharedString::new();
        self.dialog_words.error = "";
        if let Err(e) = self.store.save_profile(folder, server, account, password) {
            self.dialog.error_field = s(e.field);
            self.dialog_words.error = e.text;
        }
        self.render();
    }

    /// Ответы ядра, на которые должен отозваться открытый диалог.
    fn login_notes(&mut self) {
        for note in std::mem::take(&mut self.store.login.notes) {
            if !self.dialog_open {
                continue;
            }
            let profile = self.dialog.kind == "profile";
            match note {
                Note::Saved if profile => {
                    self.close_dialog();
                    self.toast(msg::PROFILE_SAVED, "ok");
                }
                Note::SaveFailed(code) if profile => {
                    self.dialog.error_field = s(match code {
                        ErrorCode::BadWtfAccount => "folder",
                        ErrorCode::BadServer => "server",
                        ErrorCode::BadAccount => "account",
                        ErrorCode::BadPassword | ErrorCode::PasswordRequired => "password",
                        _ => "",
                    });
                    self.dialog_words.error = error_key(code);
                }
                Note::GameChanged if profile || self.pending_confirm == "delete-profile" => {
                    self.pending_confirm.clear();
                    self.close_dialog();
                }
                _ => {}
            }
        }
    }

    /* ---------- Действия ---------- */
    fn visible(&self) -> Vec<usize> {
        (0..self.store.addons.len())
            .filter(|&i| self.filter.shows(&self.store.addons[i]))
            .collect()
    }

    fn install(&mut self, ids: Vec<&'static str>) {
        if let Some(first) = ids.first()
            && !ids.contains(&self.store.addons[self.current].id)
        {
            self.current = self.store.index(first).unwrap_or(self.current);
        }
        let _ = self.store.install(&ids);
    }

    /// Чем закончился запуск после обновления; затем — доделать сохранённое.
    pub fn program(&mut self, events: Vec<ProgramEvent>) {
        for event in events {
            self.store.program_event(event);
        }
        self.store.resume_update();
        self.render();
    }

    /// Строка программы есть в списке при этом фильтре.
    fn program_shown(&self) -> bool {
        self.store.program.is_some() && self.filter != Filter::Install
    }

    fn card_is_program(&self) -> bool {
        self.program_selected && self.program_shown()
    }

    pub fn run(&mut self, name: &str, arg: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        let app = ui.global::<AppData>();
        self.repeat = name == "move-repeat";
        let current_id = self.store.addons[self.current].id;
        /* модуль карточки: его команды не знают, какой он */
        let module = self.store.module(current_id).map(|m| (m.id, m.with_app));
        let on_program = self.card_is_program();
        if matches!(name, "select" | "open" | "move" | "move-repeat") {
            self.chose = true;
        }
        match name {
            "quit" => {
                self.close_window(&ui);
                return;
            }
            "tray-open" => self.reveal(&ui),
            "tray-exit" => {
                let _ = ui.hide();
                let _ = slint::quit_event_loop();
                return;
            }
            "tray-stop" => {
                let id = self
                    .store
                    .modules
                    .iter()
                    .filter(|m| m.active())
                    .nth(arg.parse().unwrap_or(0))
                    .map(|m| m.id);
                if let Some(id) = id {
                    let _ = self.store.stop_module(id);
                }
            }
            "wake" => self.store.wake(),
            "autostart" => {
                let on = self.store.autostart.is_some_and(|a| a.on);
                self.store.set_autostart(!on);
            }
            "minimized" => {
                let minimized = self.store.autostart.is_some_and(|a| a.minimized);
                self.store.set_minimized(!minimized);
            }
            "with-app" => {
                if let Some((id, on)) = module {
                    self.store.set_with_app(id, !on);
                }
            }
            /* плашка игры: при нескольких — список, иначе сразу выбор папки */
            "folder" => {
                if ui.get_game_menu() {
                    self.close_menu(&ui);
                } else if !self.deny_toast(Can::SetGame) {
                    if self.store.installations.len() > 1 {
                        ui.set_game_menu(true);
                    } else {
                        self.add_folder();
                    }
                }
            }
            "add-folder" => {
                self.close_menu(&ui);
                if !self.deny_toast(Can::SetGame) {
                    self.add_folder();
                }
            }
            "set-path" => {
                self.close_dialog();
                if let Err(e) = self.store.set_game(arg) {
                    self.toast(e, "danger");
                }
            }
            "pick-game" => {
                self.close_menu(&ui);
                if (arg != self.store.game.path || !self.store.game.valid)
                    && let Err(e) = self.store.set_game(arg)
                {
                    self.toast(e, "danger");
                }
            }
            "remove-game" => {
                if let Err(e) = self.store.remove_game(arg) {
                    self.toast(e, "warn");
                }
            }
            "play" => {
                if let Err(e) = self.store.play() {
                    self.toast(e, "warn");
                }
            }
            "settings" if !self.settings_open => {
                self.settings_open = true;
                app.set_journal_open(false);
            }
            "settings" | "close-settings" => self.close_settings(&ui),
            "check" => {
                let _ = self.store.check();
            }
            "author" => self.open_page(&self.author.clone()),
            "support" => self.open_page(&self.support.clone()),
            "journal" => app.set_journal_open(!app.get_journal_open()),
            "install-all" => {
                if self.store.program_in_all() {
                    self.program_selected = true;
                    let _ = self.store.update_all();
                } else {
                    let ids = self.store.bulk_ids();
                    self.install(ids);
                }
            }
            "cancel-program" => self.store.cancel_program(),
            "install-selected" => {
                let ids = self.store.selected_ids();
                self.install(ids);
            }
            "install" | "retry" if on_program => {
                if let Err(e) = self.store.update_program(Vec::new()) {
                    self.toast(e, "warn");
                }
            }
            "install" | "retry" => {
                let _ = self.store.install(&[current_id]);
            }
            "dismiss" => self.store.clear_error(),
            "cancel-install" => self.store.cancel_install(),
            "filter" => self.filter = Filter::ALL[arg.parse::<usize>().unwrap_or(0).min(2)],
            "select" => {
                self.settings_open = false;
                self.program_selected = arg == APP_ROW;
                self.current = self.store.index(arg).unwrap_or(self.current);
            }
            "open" => {
                self.settings_open = false;
                self.program_selected = arg == APP_ROW;
                self.current = self.store.index(arg).unwrap_or(self.current);
                app.set_detail(true);
            }
            "open-current" => {
                self.settings_open = false;
                app.set_detail(true);
            }
            "back" => app.set_detail(false),
            "move" | "move-repeat" => {
                self.settings_open = false;
                /* `None` — строка программы, она всегда первая */
                let list: Vec<Option<usize>> = self
                    .program_shown()
                    .then_some(None)
                    .into_iter()
                    .chain(self.visible().into_iter().map(Some))
                    .collect();
                let step: i64 = arg.parse().unwrap_or(0);
                if !list.is_empty() {
                    let now = (!on_program).then_some(self.current);
                    let at = list
                        .iter()
                        .position(|&i| i == now)
                        .map_or(0, |p| p as i64 + step);
                    let next = list[at.clamp(0, list.len() as i64 - 1) as usize];
                    self.program_selected = next.is_none();
                    self.current = next.unwrap_or(self.current);
                }
            }
            "toggle" => {
                self.store.toggle(arg);
            }
            "toggle-current" => {
                if !on_program {
                    self.store.toggle(current_id);
                }
            }
            "clear-selection" => self.store.select_none(),
            "module-start" => {
                if let Some((id, _)) = module {
                    let _ = self.store.start_module(id);
                }
            }
            "module-stop" => {
                if let Some((id, _)) = module {
                    let _ = self.store.stop_module(id);
                }
            }
            "launch" => {
                if let Err(e) = self.store.launch_with_login() {
                    self.toast(e, "warn");
                }
            }
            "login-cancel" => self.store.cancel_login(),
            "copy" => {
                let command = s(self.store.addons[self.current].info.command);
                ui.invoke_copy_text(command.clone());
                self.toast(Msg::with("toast.copied", [Arg::Text(command.into())]), "ok");
            }
            "profile" => self.open_profile(),
            "report" => self.open_report(),
            "report-copy" => self.copy_report(&ui),
            "report-github" => self.report_to_github(),
            "confirm" => self.open_confirm(arg),
            "do-confirm" => self.do_confirm(),
            "close-dialog" if self.dialog.kind == "wipe" => {
                if self.close_wipe(&ui) {
                    return;
                }
            }
            "close-dialog" => self.close_dialog(),
            "wipe" => self.open_wipe(Scope::All),
            "remove-addon" => self.open_wipe(Scope::Addon(current_id)),
            "wipe-run" => self.store.run_removal(),
            "wipe-settings" => self.store.toggle_removal_settings(),
            "wipe-close" => {
                if self.close_wipe(&ui) {
                    return;
                }
            }
            "close-toast" => self.close_toast(arg.parse().unwrap_or(0)),
            "speech-menu" | "speech-key" | "speech-jump" | "speech-pick" | "speech-cancel" => {
                if let Some((id, _)) = module {
                    self.speech(&ui, id, name, arg);
                }
            }
            "banner" => match self.store.case_action() {
                Some(CaseAction::PickFolder) => self.run("add-folder", ""),
                Some(CaseAction::Journal) => self.run("journal", ""),
                _ => {}
            },
            "language" => {
                self.lang_choice = prefs::parse_lang(arg);
                if !self.lang_forced && self.keeps_prefs() {
                    prefs::save(
                        &self.prefs_dirs,
                        prefs::LANGUAGE,
                        prefs::lang_name(self.lang_choice),
                    );
                }
                self.apply_lang();
                self.close_menu(&ui);
            }
            "lang-menu" => ui.set_lang_menu(!ui.get_lang_menu()),
            "theme" => self.set_mode(Mode::parse(arg)),
            "toggle-theme" => {
                let light = self.mode.light(self.system_light);
                self.set_mode(if light { Mode::Dark } else { Mode::Light });
            }
            "escape" => {
                if self.speech_open {
                    self.close_speech(&ui);
                } else if ui.get_lang_menu() || ui.get_game_menu() {
                    self.close_menu(&ui);
                } else if self.dialog_open && self.dialog.kind == "wipe" {
                    if self.close_wipe(&ui) {
                        return;
                    }
                } else if self.dialog_open {
                    self.close_dialog();
                } else if app.get_journal_open() {
                    app.set_journal_open(false);
                    let g = ui.global::<Ui>();
                    g.set_opener(s("journal"));
                    g.set_restore_seq(g.get_restore_seq() + 1);
                } else if self.settings_open {
                    self.close_settings(&ui);
                }
            }
            _ => {}
        }
        self.render();
    }

    fn speech(&mut self, ui: &AppWindow, id: &'static str, name: &str, arg: &str) {
        let Some(speech) = self.store.module(id).map(|m| &m.speech) else {
            return;
        };
        let list = speech.sorted();
        let code = |at: usize| list.get(at).map(|l| l.code.clone());
        match name {
            "speech-menu" => {
                let at = list.iter().position(|l| l.code == speech.active);
                if let Err(e) = self.store.can(Can::Speech(id)) {
                    self.toast(e, "warn");
                } else {
                    self.cursor_lang = at.unwrap_or(0);
                    self.speech_open = true;
                }
            }
            "speech-key" => {
                let last = (list.len() as i64 - 1).max(0);
                self.cursor_lang = (self.cursor_lang as i64 + arg.parse::<i64>().unwrap_or(0))
                    .clamp(0, last) as usize;
            }
            "speech-jump" => {
                if let Some(i) = speech.jump(self.cursor_lang, arg) {
                    self.cursor_lang = i;
                }
            }
            "speech-pick" => {
                let code = if arg.is_empty() {
                    code(self.cursor_lang)
                } else {
                    Some(arg.to_string())
                };
                self.close_speech(ui);
                if let Some(code) = code
                    && let Err(e) = self.store.choose_speech(id, &code)
                {
                    self.toast(e, "warn");
                }
            }
            _ => self.store.cancel_speech(id),
        }
    }

    fn open_wipe(&mut self, scope: Scope) {
        if let Err(e) = self.store.open_removal(scope) {
            self.toast(e, "warn");
        }
    }

    /// `true` — всё удалено, окно программы закрывается.
    fn close_wipe(&mut self, ui: &AppWindow) -> bool {
        let quit = self.store.close_removal();
        if quit {
            let _ = ui.hide();
            let _ = slint::quit_event_loop();
        }
        quit
    }

    /// Окно удаления живёт, пока модель удаляет.
    fn render_wipe(&mut self, app: &AppData) {
        let open = self.dialog_open && self.dialog.kind == "wipe";
        let Some(removal) = &self.store.removal else {
            if open {
                self.close_dialog();
            }
            return;
        };
        let view = controller_removal::view(removal, &|m| m.render(self.lang));
        sync(&self.models.wipe, view.rows);
        app.set_wipe(view.data);
        if !open {
            self.open_dialog("wipe", "wipe.title", "", 520.0);
        }
        self.dialog.title = self.show(&view.title);
        app.set_dialog(self.dialog.clone());
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Ui>().set_modal(true);
        }
    }

    fn close_speech(&mut self, ui: &AppWindow) {
        self.speech_open = false;
        let g = ui.global::<Ui>();
        g.set_modal(self.dialog_open);
        g.set_opener(s("speech"));
        g.set_restore_seq(g.get_restore_seq() + 1);
    }

    fn add_folder(&mut self) {
        /* выбирать не из чего — сразу системное окно */
        if self.store.folder_choices().is_empty() {
            let _ = self.store.set_game("");
        } else {
            self.open_dialog("folder", "dlg.folder", msg::PICK_FOLDER, 480.0);
        }
    }

    fn close_settings(&mut self, ui: &AppWindow) {
        if std::mem::take(&mut self.settings_open) {
            let g = ui.global::<Ui>();
            g.set_opener(s("gear"));
            g.set_restore_seq(g.get_restore_seq() + 1);
        }
    }

    fn close_menu(&mut self, ui: &AppWindow) {
        if !ui.get_lang_menu() && !ui.get_game_menu() {
            return;
        }
        ui.set_lang_menu(false);
        ui.set_game_menu(false);
        let g = ui.global::<Ui>();
        g.set_modal(self.dialog_open);
        g.set_restore_seq(g.get_restore_seq() + 1);
    }

    /// После полного удаления файлы настроек не создаются заново.
    fn keeps_prefs(&self) -> bool {
        !self.store.removal.as_ref().is_some_and(|r| r.wiped)
    }

    fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        if !self.forced && self.keeps_prefs() {
            prefs::save(&self.prefs_dirs, prefs::THEME, mode.name());
        }
    }

    /* ---------- Обновление окна ---------- */
    pub fn render(&mut self) {
        self.login_notes();
        let Some(ui) = self.ui.upgrade() else { return };
        let app = ui.global::<AppData>();
        let still = self.store.epoch != self.seen_epoch;
        if still {
            self.seen_epoch = self.store.epoch;
            let first = self
                .store
                .addons
                .iter()
                .position(|a| matches!(a.action, Action::Update | Action::Repair));
            self.current = first.unwrap_or(0);
            self.filter = Filter::All;
            self.shown_card = None;
            self.cursor = -1;
            self.was_busy = None;
            self.speech_open = false;
            self.settings_open = false;
            self.program_selected = false;
            self.chose = false;
            self.program_listed = false;
        }
        /* обновление программы, найденное при запуске, открывается само */
        let listed = self.store.program.is_some();
        if listed && !self.program_listed && !self.chose {
            self.program_selected = true;
        }
        self.program_listed = listed;
        /* в имитации окно не закрывается */
        if !self.simulated
            && !self.restarting
            && self
                .store
                .program
                .as_ref()
                .is_some_and(|p| p.phase == ProgramPhase::Restarting)
        {
            self.restarting = true;
            let _ = ui.hide();
            let _ = slint::quit_event_loop();
        }
        if self.was_busy == Some(Busy::Installing) && self.store.busy.is_none() {
            let tone = if self.store.queue.failed > 0 {
                "danger"
            } else {
                "ok"
            };
            /* пустая очередь — установку отменили или отложили */
            if self.store.queue.total > 0 {
                let summary = self.store.summary();
                self.toast(summary, tone);
            }
        }
        self.was_busy = self.store.busy;

        ui.global::<Theme>()
            .set_light(self.mode.light(self.system_light));
        app.set_theme_mode(match self.mode {
            Mode::System => 0,
            Mode::Light => 1,
            Mode::Dark => 2,
        });
        ui.global::<Ui>().set_modal(
            self.dialog_open || self.speech_open || ui.get_lang_menu() || ui.get_game_menu(),
        );
        app.set_settings_open(self.settings_open);
        self.render_games(&app);
        app.set_speech_open(self.speech_open);
        app.set_speech_cursor(self.cursor_lang as i32);
        if let Some((notice, level)) = self.store.notice.take() {
            self.toast(notice, level_name(level));
        }
        sync(
            &self.models.versions,
            self.store
                .addons
                .iter()
                .map(|a| VersionRow {
                    name: s(a.info.short),
                    version: s(a.version()),
                })
                .collect(),
        );
        app.set_lang_mode(self.lang_choice.map_or(0, |l| l.0 as i32 + 1));
        let startup = self.store.autostart;
        app.set_startup(StartupData {
            shown: startup.is_some(),
            on: startup.is_some_and(|a| a.on),
            minimized: startup.is_some_and(|a| a.minimized),
        });

        self.render_top(&app);
        self.render_batch(&app);
        self.render_list(&app, still);
        self.render_card(&app, still);
        self.render_journal(&app);

        match present::last_event(&self.store) {
            Some((level, icon, line, full)) => app.set_event(EventData {
                shown: true,
                text: self.show(line),
                full: s(join(self.lang, full)),
                icon: s(icon),
                tone: s(level_name(level)),
            }),
            None => app.set_event(EventData::default()),
        }

        sync(
            &self.models.paths,
            self.store
                .folder_choices()
                .into_iter()
                .map(|(path, note, valid)| PathRow {
                    current: path == self.store.game.path,
                    path: s(&path),
                    note: self.text(note),
                    valid,
                })
                .collect(),
        );
        self.render_wipe(&app);
        if self.dialog_open && self.dialog.kind != "wipe" {
            let words = &self.dialog_words;
            self.dialog.title = self.text(words.title);
            self.dialog.subtitle = self.text(words.subtitle);
            self.dialog.text = match &words.pack {
                _ if self.dialog.kind == "report" => {
                    s(self.report.as_ref().map_or("", |r| r.body.as_str()))
                }
                Some((names, mb)) => self.show(&Msg::with(
                    "dlg.remove-pack-text",
                    [Arg::Text(names.clone()), Arg::Num(*mb)],
                )),
                None => self.text(words.text),
            };
            self.dialog.confirm_label = self.text(words.confirm);
            self.dialog.password_hint = self.text(words.password_hint);
            self.dialog.error = self.text(words.error);
            self.dialog.busy = self.store.login.saving();
            app.set_dialog(self.dialog.clone());
        }
        /* спрятанное окно: помеха модуля — уведомлением у часов */
        if let Some(line) = self.store.alert.take()
            && self.hidden
            && let Some(tray) = &self.tray
        {
            tray.balloon(&self.show(&line));
        }
        self.sync_tray();
        self.pump();
    }

    fn render_games(&self, app: &AppData) {
        let st = &self.store;
        sync(
            &self.models.games,
            st.installations
                .iter()
                .map(|i| GameRow {
                    path: s(&i.path),
                    short: s(present::short_path(&i.path)),
                    name: s(st.game_name(&i.path)),
                    current: st.game.valid && i.path == st.game.path,
                    updates: match st.update_count(&i.path) {
                        Some(n) if n > 0 => {
                            self.show(&Msg::with("raw", [Arg::Count("count.updates", n)]))
                        }
                        _ => SharedString::new(),
                    },
                })
                .collect(),
        );
        let mut labels = vec![self.text("menu.system")];
        labels.extend(LANGUAGES.iter().map(|l| s(l.name)));
        sync(&self.models.lang_labels, labels);
        let (off, reason) = self.why(st.can(Can::SetGame));
        app.set_switch_off(off);
        app.set_switch_reason(reason);
    }

    fn render_top(&self, app: &AppData) {
        let st = &self.store;
        let g = &st.game;
        let bad = !g.error.is_empty();
        let t = |key: &str| self.text(key);
        let (check_off, check_reason) = self.why(st.can(Can::Check));
        let (all_off, all_reason) = self.why(st.can(Can::Install));
        let c = st.counts();
        let program = st.program_in_all();
        let n = if g.valid { st.bulk_ids().len() } else { 0 } + usize::from(program);
        let fresh = c.update + c.repair == 0 && !program;
        let updating = st.program_busy();
        /* одной программе игра не нужна */
        let (all_off, all_reason) = if program {
            self.why(st.can_update_program())
        } else {
            (all_off, all_reason)
        };
        let installing = st.busy == Some(Busy::Installing);
        let checking = st.busy == Some(Busy::Checking);
        let old = app.get_top();
        /* уходящая кнопка сохраняет прежнюю подпись */
        let running = st.modules.iter().find(|m| m.active());
        let (all_label, all_icon) = if installing {
            (t("top.installing"), s("download"))
        } else if updating {
            (t("program.updating"), s("update"))
        } else if n == 0 {
            (old.all_label, old.all_icon)
        } else if let Some(m) = running {
            (
                self.show(&st.module_msg("top.stop-module-update", m.id)),
                s("update"),
            )
        } else if fresh {
            (
                self.show(&Msg::with("top.install-all", [Arg::Num(n)])),
                s("download"),
            )
        } else {
            (
                self.show(&Msg::with("top.update-all", [Arg::Num(n)])),
                s("update"),
            )
        };
        let (play_off, play_reason) = self.why(st.can(Can::Play));
        let none = g.path.is_empty();
        app.set_top(TopData {
            path: if none { t("top.no-folder") } else { s(&g.path) },
            short: if none {
                t("top.no-folder")
            } else {
                s(present::short_path(&g.path))
            },
            name: if g.valid && st.installations.len() > 1 {
                s(st.game_name(&g.path))
            } else {
                SharedString::new()
            },
            state: t(if g.valid { "top.client" } else { "top.invalid" }),
            /* открытая игра — не ошибка: значок обычный, кнопка просто скрыта */
            tone: s(if g.valid {
                "ok"
            } else if bad {
                "danger"
            } else {
                "warn"
            }),
            show_play: g.valid && !g.running,
            play_off,
            play_reason,
            check_time: self.show(&present::check_time(st)),
            check_off: check_off && !checking,
            check_loading: checking,
            check_reason,
            show_all: n > 0 || installing || updating,
            all_label,
            all_icon,
            all_off: !updating && ((all_off && !installing) || (st.pending.is_some() && !program)),
            all_loading: installing || updating,
            all_reason,
            block: st
                .banner()
                .map(|b| self.show(&st.case_msg(b.case, &b.args)))
                .unwrap_or_default(),
            block_action: match st.banner().map(|b| b.case.spec()) {
                _ if st.pending.is_some() => t("banner.cancel"),
                Some(Spec::Shown(a)) if a != CaseAction::Wait && !checking => t(a.label()),
                _ => SharedString::new(),
            },
        });
    }

    fn render_batch(&self, app: &AppData) {
        let Some(b) = present::batch(&self.store, self.lang) else {
            /* уходящая полоса сохраняет подписи */
            let old = app.get_batch();
            app.set_batch(BatchData {
                shown: false,
                ..old
            });
            return;
        };
        app.set_batch(BatchData {
            shown: true,
            title: s(b.title),
            line: s(b.line),
            bar: b.percent.is_some(),
            percent: b.percent.map_or(0, i32::from),
            cancel_off: !b.can_cancel,
        });
    }

    fn render_list(&mut self, app: &AppData, still: bool) {
        let on_program = self.card_is_program();
        let program_shown = self.program_shown();
        let st = &self.store;
        let valid = st.game.valid;
        let extra = i32::from(st.program.is_some());
        sync(
            &self.models.counts,
            Filter::ALL
                .iter()
                .map(|&f| {
                    let addons = if valid || f == Filter::All {
                        st.addons.iter().filter(|a| f.matches(a)).count() as i32
                    } else {
                        0
                    };
                    addons + if f == Filter::Install { 0 } else { extra }
                })
                .collect(),
        );
        let mut pos = i32::from(program_shown);
        let mut cursor = if on_program { 0 } else { -1 };
        let mut rows: Vec<Row> = st
            .addons
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let old = self.models.rows.row_data(i).unwrap_or_default();
                let shown = self.filter.shows(a);
                let mark = present::row_mark(a, st);
                let can = valid && a.action.actionable() && st.busy.is_none();
                let mine = if shown {
                    if i == self.current && !on_program {
                        cursor = pos;
                    }
                    pos += 1;
                    pos - 1
                } else {
                    old.pos
                };
                Row {
                    id: s(a.id),
                    name: s(a.info.short),
                    sub: self.show(&present::row_state(a, st)),
                    icon: s(a.info.icon),
                    mark_icon: s(mark.0),
                    mark_tone: s(mark.1),
                    checkable: can,
                    checked: a.selected,
                    shown,
                    pos: mine,
                    slide: shown && old.shown && !still,
                }
            })
            .collect();
        /* место задаёт `pos`, поэтому строка программы может идти в модели последней */
        if let Some(p) = &st.program {
            let (tone, icon) = match p.phase {
                ProgramPhase::Available => ("accent", "update"),
                ProgramPhase::Failed => ("danger", "alert"),
                ProgramPhase::Downloading | ProgramPhase::Restarting => ("accent", "spinner"),
            };
            let (from, to) = (
                Arg::from(p.offer.from.as_str()),
                Arg::from(p.offer.to.as_str()),
            );
            let sub = match (p.phase, p.view.percent) {
                (ProgramPhase::Downloading, Some(done)) => Msg::with(
                    "program.row-progress",
                    [from, to, Arg::Num(usize::from(done))],
                ),
                _ => Msg::with("program.row", [from, to]),
            };
            rows.push(Row {
                id: s(APP_ROW),
                name: self.text("program.name"),
                sub: self.show(&sub),
                icon: s("logo"),
                mark_icon: s(icon),
                mark_tone: s(tone),
                checkable: false,
                checked: false,
                shown: program_shown,
                pos: 0,
                slide: false,
            });
        }
        sync(&self.models.rows, rows);
        let selected = st.selected_ids().len();
        let old = app.get_side();
        let (sel_off, sel_reason) = self.why(st.can(Can::Install));
        let cursor_still = still || self.cursor < 0 || self.repeat;
        self.cursor = cursor;
        app.set_side(SideData {
            selecting: selected > 0,
            show_selbar: selected > 0 && st.busy != Some(Busy::Installing),
            sel_label: if selected > 0 {
                self.show(&Msg::with("list.install-selected", [Arg::Num(selected)]))
            } else {
                old.sel_label
            },
            sel_off,
            sel_reason,
            clear_off: st.busy.is_some(),
            filter: self.filter as i32,
            cursor,
            cursor_still,
            empty_text: self.text(self.filter.empty_text()),
            count: pos,
        });
    }

    /// Причина отзыва на языке окна.
    fn reason(&self, reasons: &Reasons) -> String {
        let (own, other) = if self.lang == Lang::Ru {
            (&reasons.ru, &reasons.en)
        } else {
            (&reasons.en, &reasons.ru)
        };
        let text = if own.is_empty() { other } else { own };
        let text = text.trim().trim_end_matches('.');
        if text.is_empty() {
            String::new()
        } else {
            format!("{text}.")
        }
    }

    fn render_program(&mut self, app: &AppData, still: bool) {
        /* номер карточки аддона здесь занят не бывает */
        let mine = usize::MAX;
        let old = app.get_card();
        let changed = self.shown_card != Some(mine);
        if changed {
            if self.shown_card.is_some() && !still && !self.repeat {
                self.card_seq += 1;
            }
            self.shown_card = Some(mine);
            self.job_open = false;
        }
        let Some(p) = &self.store.program else { return };
        let downloading = p.phase == ProgramPhase::Downloading;
        let percent = p.view.percent.filter(|_| downloading);
        let status = match p.phase {
            ProgramPhase::Downloading if percent == Some(100) => self.text("program.verify-status"),
            ProgramPhase::Downloading => {
                s(crate::model::progress::describe(self.lang, &p.view, false))
            }
            ProgramPhase::Restarting => self.text("program.restart-status"),
            ProgramPhase::Available | ProgramPhase::Failed => SharedString::new(),
        };
        let (off, reason) = self.why(self.store.can_update_program());
        let busy = p.busy();
        let failed = p.phase == ProgramPhase::Failed;
        let desc = Msg::with(
            "program.desc",
            [
                Arg::from(p.offer.from.as_str()),
                Arg::from(p.offer.to.as_str()),
            ],
        );
        app.set_card(CardData {
            valid: true,
            still: still || changed || !old.valid,
            seq: self.card_seq,
            icon: s("logo"),
            title: self.text("program.name"),
            desc: self.show(&desc),
            app: true,
            show_button: !busy && !p.offer.too_old,
            button_label: self.text(if failed {
                "card.retry"
            } else {
                "program.button"
            }),
            button_icon: s("update"),
            button_off: off,
            button_reason: reason.clone(),
            main_reason: if off && !busy && !p.offer.too_old {
                reason
            } else {
                SharedString::new()
            },
            app_status: status,
            app_error: if failed {
                self.text(p.error)
            } else {
                SharedString::new()
            },
            app_cancel: downloading,
            job_bar: percent.is_some(),
            progress: percent.map_or(0, i32::from),
            warn: p.revoked.as_ref().map_or_else(SharedString::new, |r| {
                let reason = Arg::Text(self.reason(r));
                self.show(&Msg::with("program.revoked-reason", [reason]))
            }),
            ..CardData::default()
        });
        sync(&self.models.steps, Vec::new());
        sync(&self.models.notes, Vec::new());
    }

    fn render_card(&mut self, app: &AppData, still: bool) {
        if self.card_is_program() {
            self.render_program(app, still);
            return;
        }
        sync(
            &self.models.found,
            self.store
                .found
                .iter()
                .map(|p| PathRow {
                    path: s(&p.path),
                    note: SharedString::new(),
                    valid: true,
                    current: false,
                })
                .collect(),
        );
        let st = &self.store;
        let valid = st.game.valid;
        self.current = self.current.min(st.addons.len().saturating_sub(1));
        let a = &st.addons[self.current];
        let old = app.get_card();
        let was_hidden = !old.valid;
        let changed = self.shown_card != Some(self.current);
        let card_still = still || was_hidden || changed;
        if changed {
            /* первый показ и смена сценария — без анимации */
            if self.shown_card.is_some() && !still && !self.repeat {
                self.card_seq += 1;
            }
            self.shown_card = Some(self.current);
            self.job_open = false;
        }
        let job = a.job.as_ref();
        let busy_job = a.running();
        let error_job = job.is_some_and(|j| j.status == JobStatus::Error);
        let (install_off, install_reason) = self.why(st.can(Can::Install));
        let show_button = (a.action.actionable() || busy_job) && !error_job;
        let job_still = card_still || !self.job_open;
        self.job_open = job.is_some();
        let reason = if show_button
            && !busy_job
            && st.busy != Some(Busy::Checking)
            && install_off
            && st.pending.is_none()
        {
            install_reason.clone()
        } else {
            SharedString::new()
        };
        sync(
            &self.models.notes,
            if a.version() == a.info.version && !a.excluded {
                a.info.notes.iter().map(|k| self.text(k)).collect()
            } else {
                Vec::new()
            },
        );
        sync(
            &self.models.steps,
            present::steps(a)
                .into_iter()
                .map(|(label, state)| Step {
                    label: self.text(label),
                    state: s(state),
                })
                .collect(),
        );
        let installed = match a.installed.as_deref() {
            None => self.text("version.none"),
            Some(UNKNOWN) => self.text("version.unknown"),
            Some(v) => s(v),
        };
        let pill_text = if a.excluded {
            "note.not-in-build"
        } else if a.action == Action::Current {
            "card.current"
        } else {
            present::action_label(a.action)
        };
        let download = present::download(st, a.id, self.lang);
        let done = job.is_some_and(|j| j.status == JobStatus::Done);
        let warn = a.revoked.as_ref().filter(|_| valid).map(|r| {
            let key = if a.action.actionable() {
                "revoked.card"
            } else {
                "revoked.card-no-fix"
            };
            self.show(&Msg::with(key, [Arg::Text(self.reason(r))]))
        });
        app.set_card(CardData {
            warn: warn.unwrap_or_default(),
            app: false,
            app_status: SharedString::new(),
            app_error: SharedString::new(),
            app_cancel: false,
            valid,
            still: card_still,
            seq: self.card_seq,
            icon: s(a.info.icon),
            title: s(a.info.name),
            desc: self.text(a.info.description),
            show_button,
            button_label: match st.modules.iter().find(|m| m.active()) {
                Some(m) if !busy_job && a.action.actionable() => {
                    self.show(&st.module_msg("top.stop-module-update", m.id))
                }
                _ => self.text(if busy_job {
                    if job.is_some_and(|j| j.status == JobStatus::Queued) {
                        "card.queued"
                    } else {
                        "card.installing"
                    }
                } else {
                    present::action_label(a.action)
                }),
            },
            button_icon: s(present::action_icon(a.action)),
            button_off: !busy_job && (install_off || st.pending.is_some()),
            button_loading: busy_job,
            button_reason: install_reason.clone(),
            show_pill: !show_button && !error_job && a.revoked.is_none(),
            pill_text: self.text(pill_text),
            pill_tone: s(if a.excluded {
                "muted"
            } else if a.action == Action::Current {
                "ok"
            } else {
                "danger"
            }),
            pill_icon: s(present::action_icon(a.action)),
            main_reason: reason,
            job: job.is_some(),
            job_still,
            job_title: self.text(match job {
                Some(j) if j.status == JobStatus::Done => "card.done",
                Some(_) if error_job => "card.failed",
                Some(j) => j.stage.label(),
                None => "",
            }),
            job_line: s(download.as_ref().map_or("", |d| d.line.as_str())),
            job_line_short: s(download.as_ref().map_or("", |d| d.short.as_str())),
            job_bar: done || download.as_ref().is_some_and(|d| d.percent.is_some()),
            progress: if done {
                100
            } else {
                download
                    .as_ref()
                    .and_then(|d| d.percent)
                    .map_or(0, i32::from)
            },
            progress_tone: s(match job {
                Some(j) if j.status == JobStatus::Done => "ok",
                Some(j) if error_job || j.stage == Stage::Rollback => "danger",
                _ => "",
            }),
            error: match job.and_then(|j| j.error) {
                Some(case) if error_job => self.show(&st.case_msg(case, &[])),
                _ => SharedString::new(),
            },
            error_detail: match job {
                Some(j) if error_job => j.detail.as_ref().map_or_else(SharedString::new, |d| {
                    let text = Arg::Text(d.render(self.lang));
                    self.show(&Msg::with("card.error-details", [text]))
                }),
                _ => SharedString::new(),
            },
            searching: st.searching,
            several: !valid && !st.searching && st.found.len() > 1,
            retry_off: install_off,
            installed,
            available: s(if a.excluded { "—" } else { a.version() }),
            source: if a.bundled {
                self.text("card.bundled")
            } else {
                s("GitHub")
            },
            command: s(a.info.command),
            folder: s(a.info.folder),
            note: if a.excluded {
                SharedString::new()
            } else {
                self.text(a.note)
            },
            notes_title: if a.version() == a.info.version && !a.excluded {
                self.show(&Msg::with("card.whats-new", [Arg::from(a.version())]))
            } else {
                SharedString::new()
            },
            removable: a.installed.is_some(),
            trial: a.info.trial,
            remove_off: st.can_remove(Scope::Addon(a.id)).is_err(),
            remove_reason: match st.can_remove(Scope::Addon(a.id)) {
                Ok(()) => SharedString::new(),
                Err("err.needed") => self.show(&Msg::with(
                    "err.needed",
                    [Arg::Text(st.removal_blockers(a.id).join(", "))],
                )),
                Err(key) => self.text(key),
            },
            module: a.info.panel == Panel::Background && !a.excluded,
            login: a.info.panel == Panel::Login && !a.excluded,
            find_run: !valid && !(st.found.len() > 1 && !st.searching),
            empty_title: self.text(if st.searching {
                "card.searching"
            } else if st.game.error == Case::Z7.key() {
                st.game.error
            } else if st.found.len() > 1 {
                "card.several"
            } else {
                "card.pick-title"
            }),
            empty_text: {
                let find = || {
                    let exe = Arg::from(st.game.client.fallback_exe);
                    Msg::with("card.find-text", [exe]).render(self.lang)
                };
                if st.searching {
                    SharedString::new()
                } else if !st.game.error.is_empty() {
                    s(format!("{} {}", self.text("card.find-bad"), find()))
                } else if st.found.len() > 1 {
                    self.text("card.several-text")
                } else {
                    s(find())
                }
            },
        });
        let shown = if a.excluded {
            Panel::None
        } else {
            a.info.panel
        };
        match shown {
            Panel::Background => self.render_module(app, a.id),
            Panel::Login => self.render_login(app),
            Panel::None => {}
        }
    }

    fn render_module(&self, app: &AppData, id: &'static str) {
        let st = &self.store;
        let Some(m) = st.module(id) else { return };
        let sp = &m.speech;
        let installed = st.addons[self.current].installed.is_some();
        let (speech_off, speech_reason) = self.why(st.can(Can::Speech(id)));
        let (update_off, update_reason) = self.why(st.can(Can::Install));
        let (dl_text, dl_stats, dl_percent) = self.download_texts(id);
        let active_pack = sp.current().map(|l| l.pack.as_str());
        sync(
            &self.models.packs,
            sp.packs()
                .into_iter()
                .filter(|p| p.installed && Some(p.key.as_str()) != active_pack)
                .map(|p| {
                    let (off, reason) = self.why(st.can_remove_pack(id, &p.key));
                    let text = self.show(&Msg::with(
                        "speech.pack",
                        [Arg::Text(p.names), Arg::Num((p.bytes / 1_000_000) as usize)],
                    ));
                    PackRow {
                        id: s(&p.key),
                        text,
                        off,
                        reason,
                    }
                })
                .collect(),
        );
        sync(
            &self.models.langs,
            sp.sorted()
                .into_iter()
                .map(|l| LangRow {
                    code: s(&l.code),
                    name: s(&l.name),
                    note: if l.installed {
                        self.text("speech.downloaded")
                    } else {
                        let mb = (l.bytes / 1_000_000) as usize;
                        self.show(&Msg::with("speech.size", [Arg::Num(mb)]))
                    },
                    active: l.code == sp.active,
                })
                .collect(),
        );
        sync(
            &self.models.problems,
            m.problems
                .iter()
                .map(|&p| self.show(&st.module_msg(problem_key(p), id)))
                .collect(),
        );
        let words = |key: &'static str| self.show(&st.module_msg(key, id));
        let (start_off, start_reason) = self.why(st.can(Can::StartModule(id)));
        let (stop_off, stop_reason) = self.why(st.can(Can::StopModule(id)));
        let (show_start, show_stop) = present::module_buttons(installed, m.state);
        let on = show_stop;
        let reason = if installed && !on && st.busy.is_none() {
            start_reason.clone()
        } else {
            SharedString::new()
        };
        app.set_module(ModuleData {
            title: words("module.title"),
            hint: words("module.hint"),
            status: words(if installed || on {
                present::module_status(m.state)
            } else {
                "module.none"
            }),
            meta: if installed {
                let model = if sp.ready() {
                    "module.model-yes"
                } else {
                    "module.model-no"
                };
                self.show(&Msg::with(
                    "module.meta",
                    [Arg::Key(model), Arg::from(sp.active_name())],
                ))
            } else {
                words("module.meta-none")
            },
            tone: s(match m.state {
                _ if !installed && !on => "muted",
                ModuleState::Running if m.problems.is_empty() => "ok",
                ModuleState::Running | ModuleState::OldProgram => "warn",
                ModuleState::Stopped | ModuleState::Unsupported => "muted",
                _ => "accent",
            }),
            show_start,
            show_stop,
            start_off,
            start_reason,
            stop_off,
            stop_reason,
            busy: matches!(
                m.state,
                ModuleState::Preparing | ModuleState::Starting | ModuleState::Stopping
            ),
            with_app: m.with_app,
            why: reason,
            installed,
            speech_name: s(sp.active_name()),
            speech_off,
            speech_reason,
            dl: sp.download.is_some(),
            dl_text,
            dl_stats,
            dl_percent,
            update: match sp.update {
                ModelUpdate::Available => {
                    let mb = sp.current().map_or(0, |l| (l.bytes / 1_000_000) as usize);
                    self.show(&Msg::with("speech.update", [Arg::Num(mb)]))
                }
                ModelUpdate::NeedsProgram => self.text("speech.needs-program"),
                ModelUpdate::None => SharedString::new(),
            },
            update_button: sp.update == ModelUpdate::Available,
            update_off,
            update_reason,
        });
    }

    fn download_texts(&self, id: &str) -> (SharedString, SharedString, i32) {
        let speech = self.store.module(id).map(|m| &m.speech);
        let Some((sp, d)) = speech.and_then(|sp| Some((sp, sp.download.as_ref()?))) else {
            return (SharedString::new(), SharedString::new(), 0);
        };
        let name = sp.find(&d.code).map_or("", |l| &l.name);
        let percent = d.view.percent.map_or(-1, i32::from);
        if d.checking {
            return (self.text("speech.checking"), SharedString::new(), -1);
        }
        let text = self.show(&Msg::with(
            "speech.progress",
            [
                Arg::from(name),
                Arg::Num(usize::from(d.view.percent.unwrap_or(0))),
            ],
        ));
        let stats = s(crate::model::progress::describe(self.lang, &d.view, false));
        (text, stats, percent)
    }

    fn render_login(&self, app: &AppData) {
        let st = &self.store;
        let login = &st.login;
        let p = login.profile.as_ref();
        let has_profile = p.is_some_and(|p| p.password_saved);
        let installed = st.login_installed();
        let remember = login.consent.is_some_and(|c| c.remember);
        let (profile_off, profile_reason) = self.why(st.can(Can::SaveProfile));
        let (launch_off, launch_reason) = self.why(st.can(Can::LaunchGame));
        let (forget_off, forget_reason) = self.why(st.can(Can::DeleteProfile));
        let why = match login.problem.or(login.error.map(error_key)) {
            Some(key) => self.text(key),
            None if installed && profile_off && st.busy.is_none() && !login.busy() => {
                profile_reason.clone()
            }
            None => SharedString::new(),
        };
        app.set_login(LoginData {
            done1: installed && remember,
            done2: has_profile,
            text1: self.text(if !installed {
                "login.install-first"
            } else if remember {
                "login.remember-on"
            } else {
                "msg.login-hint"
            }),
            text2: p.map_or_else(
                || self.text("login.vault"),
                |p| s(format!("{} · {}", p.account, p.server)),
            ),
            profile_label: self.text(if p.is_some() {
                "login.change"
            } else {
                "login.setup"
            }),
            profile_off,
            profile_reason,
            show_launch: installed && !st.game.running && !login.launching(),
            launch_off,
            launch_reason,
            launch_primary: has_profile
                && st.addons[self.current].action == Action::Current
                && st.bulk_ids().is_empty(),
            why,
            launching: login.launching(),
            stage: if login.launching() {
                self.text(login.stage.map_or("login.stage.launching", stage_key))
            } else {
                SharedString::new()
            },
            foot: p.is_some() || login.error.is_some(),
            forget_off,
            forget_reason,
        });
    }

    fn render_journal(&mut self, app: &AppData) {
        if self.journal_seen == self.store.journal_seq {
            return;
        }
        self.journal_seen = self.store.journal_seq;
        sync(
            &self.models.journal,
            self.store
                .journal
                .iter()
                .map(|e| JournalRow {
                    time: s(present::clock_text(e.time)),
                    level: s(level_name(e.level)),
                    text: self.show(&e.text),
                })
                .collect(),
        );
        app.set_journal_seq(app.get_journal_seq().wrapping_add(1));
    }
}
