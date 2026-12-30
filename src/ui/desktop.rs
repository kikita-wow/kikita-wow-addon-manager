//! Представления настольных модулей в общем окне.

#[path = "controller.rs"]
mod controller;

use super::{raw_child, set};
use controller::{Command, Controller, Event};
use kikita_wow_addon_manager::{self as core, modules};
use kikita_wow_voice_input::{config::Config, platform::Microphone};
use std::{
    path::Path,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};
use windows::{
    Win32::{
        Foundation::*,
        UI::{Controls::*, Input::KeyboardAndMouse::EnableWindow, WindowsAndMessaging::*},
    },
    core::{HSTRING, w},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Addons,
    Modules,
    Voice,
}
enum ModuleEvent {
    Checked(Result<core::Release, String>),
    Progress(String),
    Done(Result<(), String>),
}

pub struct Views {
    view: View,
    nav: [HWND; 3],
    module_controls: Vec<HWND>,
    voice_controls: Vec<HWND>,
    module_status: HWND,
    module_install: HWND,
    module_check: HWND,
    module_remove: HWND,
    game: HWND,
    mic: HWND,
    lang: HWND,
    mode: HWND,
    key: HWND,
    words: HWND,
    send: HWND,
    sounds: HWND,
    overlay: HWND,
    start: HWND,
    stop: HWND,
    save: HWND,
    microphones: HWND,
    controller: Controller,
    module_rx: Option<Receiver<ModuleEvent>>,
    installed: bool,
    installed_version: Option<String>,
    installed_error: Option<String>,
    release: core::Release,
    running: bool,
    pending: bool,
    closing: bool,
    closed: bool,
    draft: Option<Config>,
    mic_ids: Vec<String>,
    status: HWND,
}

unsafe fn label(parent: HWND, text: &str, x: i32, y: i32, w: i32, h: i32) -> HWND {
    raw_child(parent, w!("STATIC"), text, x, y, w, h, 0, 0)
}
unsafe fn button(parent: HWND, text: &str, x: i32, y: i32, w: i32, id: isize) -> HWND {
    raw_child(parent, w!("BUTTON"), text, x, y, w, 30, id, WS_TABSTOP.0)
}
unsafe fn edit(parent: HWND, x: i32, y: i32, w: i32, id: isize, limit: usize) -> HWND {
    let h = raw_child(
        parent,
        w!("EDIT"),
        "",
        x,
        y,
        w,
        26,
        id,
        WS_BORDER.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32,
    );
    SendMessageW(h, EM_SETLIMITTEXT, Some(WPARAM(limit)), None);
    h
}
unsafe fn combo(parent: HWND, x: i32, y: i32, w: i32, id: isize) -> HWND {
    raw_child(
        parent,
        w!("COMBOBOX"),
        "",
        x,
        y,
        w,
        180,
        id,
        WS_TABSTOP.0 | CBS_DROPDOWNLIST as u32,
    )
}
unsafe fn combo_fill(h: HWND, values: &[&str], selected: usize) {
    SendMessageW(h, CB_RESETCONTENT, None, None);
    for value in values {
        let text = HSTRING::from(*value);
        SendMessageW(h, CB_ADDSTRING, None, Some(LPARAM(text.as_ptr() as isize)));
    }
    SendMessageW(h, CB_SETCURSEL, Some(WPARAM(selected)), None);
}
unsafe fn selected(h: HWND) -> usize {
    SendMessageW(h, CB_GETCURSEL, None, None).0.max(0) as usize
}
unsafe fn text(h: HWND) -> String {
    let n = GetWindowTextLengthW(h).clamp(0, 8192) as usize;
    let mut buf = vec![0u16; n + 1];
    let n = GetWindowTextW(h, &mut buf) as usize;
    String::from_utf16_lossy(&buf[..n])
}
unsafe fn checked(h: HWND) -> bool {
    SendMessageW(h, BM_GETCHECK, None, None).0 == BST_CHECKED.0 as isize
}
unsafe fn check(h: HWND, yes: bool) {
    SendMessageW(
        h,
        BM_SETCHECK,
        Some(WPARAM(
            if yes { BST_CHECKED.0 } else { BST_UNCHECKED.0 } as usize
        )),
        None,
    );
}
unsafe fn checkbox(parent: HWND, text: &str, x: i32, y: i32, id: isize) -> HWND {
    raw_child(
        parent,
        w!("BUTTON"),
        text,
        x,
        y,
        300,
        26,
        id,
        WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32,
    )
}
unsafe fn visible(h: HWND, show: bool) {
    let _ = ShowWindow(h, if show { SW_SHOW } else { SW_HIDE });
}

impl Views {
    pub unsafe fn new(parent: HWND, status: HWND) -> Self {
        let nav = [
            button(parent, "Аддоны", 24, 78, 130, 20),
            button(parent, "Модули", 164, 78, 130, 21),
            button(parent, "Voice Input", 304, 78, 150, 22),
        ];
        let module_status = label(parent, "", 44, 184, 680, 62);
        let module_install = button(parent, "Установить / обновить", 44, 260, 205, 30);
        let module_check = button(parent, "Проверить обновления", 259, 260, 205, 31);
        let module_remove = button(parent, "Удалить модуль", 474, 260, 160, 32);
        let module_controls = vec![
            label(parent, "Kikita WoW Voice Input", 44, 145, 680, 28),
            module_status,
            module_install,
            module_check,
            module_remove,
            label(
                parent,
                "Модуль использует встроенную реализацию. Для обновления кода нужна новая версия Kikita WoW.\r\nИгровой аддон устанавливается отдельно во вкладке «Аддоны».",
                44,
                315,
                680,
                60,
            ),
        ];
        let game = label(parent, "Папка игры не выбрана", 44, 147, 525, 26);
        let browse = button(parent, "Папка игры…", 588, 142, 145, 11);
        let mic = combo(parent, 200, 184, 385, 50);
        let microphones = button(parent, "Обновить", 595, 181, 138, 43);
        let lang = combo(parent, 200, 220, 200, 51);
        let mode = combo(parent, 200, 256, 200, 52);
        let key = edit(parent, 200, 292, 200, 53, 64);
        let words = edit(parent, 200, 328, 525, 54, 4096);
        let send = checkbox(parent, "Сразу отправлять в чат", 44, 368, 55);
        let sounds = checkbox(parent, "Звуки записи", 44, 398, 56);
        let overlay = checkbox(parent, "Показывать распознавание поверх игры", 44, 428, 57);
        let start = button(parent, "Запустить Voice", 44, 470, 155, 40);
        let stop = button(parent, "Остановить", 209, 470, 145, 41);
        let save = button(parent, "Сохранить настройки", 364, 470, 190, 42);
        let voice_controls = vec![
            game,
            browse,
            mic,
            microphones,
            lang,
            mode,
            key,
            words,
            send,
            sounds,
            overlay,
            start,
            stop,
            save,
            label(parent, "Микрофон", 44, 188, 150, 24),
            label(parent, "Язык речи", 44, 224, 150, 24),
            label(parent, "Режим клавиши", 44, 260, 150, 24),
            label(parent, "Клавиша", 44, 296, 150, 24),
            label(parent, "Слова", 44, 332, 150, 24),
        ];
        combo_fill(lang, &["Русский", "English", "Українська"], 0);
        combo_fill(mode, &["Удерживать", "Переключать"], 0);
        combo_fill(mic, &["По умолчанию"], 0);
        let (installed, installed_version, installed_error) = Self::read_installed();
        let this = Self {
            view: View::Addons,
            nav,
            module_controls,
            voice_controls,
            module_status,
            module_install,
            module_check,
            module_remove,
            game,
            mic,
            lang,
            mode,
            key,
            words,
            send,
            sounds,
            overlay,
            start,
            stop,
            save,
            microphones,
            controller: Controller::new(),
            module_rx: None,
            installed,
            installed_version,
            installed_error,
            release: modules::voice_bundle(),
            running: false,
            pending: false,
            closing: false,
            closed: false,
            draft: None,
            mic_ids: vec![String::new()],
            status,
        };
        this.module_label();
        this
    }

    pub fn busy(&self) -> bool {
        self.module_rx.is_some() || self.pending || self.closing
    }
    pub fn module_busy(&self) -> bool {
        self.module_rx.is_some()
    }
    pub fn voice_active(&self) -> bool {
        self.running || self.pending
    }
    pub fn closed(&self) -> bool {
        self.closed
    }
    pub unsafe fn set_game(&self, path: &Path) {
        set(self.game, &format!("Игра: {}", path.display()));
    }

    fn read_installed() -> (bool, Option<String>, Option<String>) {
        match modules::root().and_then(|r| modules::installed(&r)) {
            Ok(Some(m)) => (true, Some(m.version), None),
            Ok(None) => (false, None, None),
            Err(e) => (false, None, Some(e)),
        }
    }

    unsafe fn module_label(&self) {
        let state = if let Some(error) = &self.installed_error {
            format!("Ошибка чтения установленного модуля: {error}")
        } else if let Some(version) = &self.installed_version {
            format!("Установлен {version}")
        } else {
            "Не установлен".into()
        };
        set(
            self.module_status,
            &format!("{state} · доступный пакет {} · API 1", self.release.version),
        );
    }

    pub unsafe fn visibility(&self, addons: &[HWND]) {
        for h in addons {
            visible(*h, self.view == View::Addons);
        }
        for h in &self.module_controls {
            visible(*h, self.view == View::Modules);
        }
        for h in &self.voice_controls {
            visible(*h, self.view == View::Voice);
        }
        visible(self.nav[2], self.installed);
        for (h, view) in self
            .nav
            .iter()
            .zip([View::Addons, View::Modules, View::Voice])
        {
            let _ = EnableWindow(*h, self.view != view && !self.busy());
        }
        for h in [self.module_install, self.module_check] {
            let _ = EnableWindow(h, !self.busy() && !self.running);
        }
        let _ = EnableWindow(
            self.module_remove,
            (self.installed || self.installed_error.is_some()) && !self.busy() && !self.running,
        );
        let _ = EnableWindow(self.start, self.installed && !self.running && !self.busy());
        let _ = EnableWindow(self.stop, self.running && !self.busy());
        let _ = EnableWindow(self.save, self.draft.is_some() && !self.busy());
        let _ = EnableWindow(self.microphones, !self.busy());
        let _ = EnableWindow(
            self.key,
            self.draft.as_ref().is_some_and(|c| c.bindings.is_empty()) && !self.busy(),
        );
    }

    unsafe fn command(&self, command: Command) {
        if self.controller.commands.send(command).is_err() {
            set(self.status, "Контроллер Voice остановлен.");
        }
    }

    pub unsafe fn handle(&mut self, id: usize, game: &Path) -> bool {
        if self.busy() {
            return false;
        }
        match id {
            20 => self.view = View::Addons,
            21 => {
                self.view = View::Modules;
                self.module_label();
            }
            22 if self.installed => {
                self.view = View::Voice;
                self.pending = true;
                self.command(Command::Read);
                self.set_game(game);
                set(self.status, "Читаю настройки Voice…");
            }
            30 if !self.running => {
                let (tx, rx) = mpsc::channel();
                self.module_rx = Some(rx);
                let release = self.release.clone();
                thread::spawn(move || {
                    let result = modules::root()
                        .and_then(|root| {
                            modules::install(
                                &root,
                                &release,
                                || {
                                    kikita_wow_voice_input::speech::install_model(&|done, total| {
                                        if total > 0 {
                                            let _ = tx.send(ModuleEvent::Progress(format!(
                                                "Модель Voice: {}%",
                                                done.saturating_mul(100) / total
                                            )));
                                        }
                                    })
                                },
                                |m| {
                                    let _ = tx.send(ModuleEvent::Progress(m));
                                },
                            )
                        })
                        .map(|_| ());
                    let _ = tx.send(ModuleEvent::Done(result));
                });
                set(self.status, "Устанавливаю пакет и модель Voice…");
            }
            31 => {
                let (tx, rx) = mpsc::channel();
                self.module_rx = Some(rx);
                thread::spawn(move || {
                    let _ = tx.send(ModuleEvent::Checked(modules::voice_latest()));
                });
                set(self.status, "Проверяю релиз модуля на GitHub…");
            }
            32 if (self.installed || self.installed_error.is_some()) && !self.running => {
                let (tx, rx) = mpsc::channel();
                self.module_rx = Some(rx);
                thread::spawn(move || {
                    let result = modules::root().and_then(|r| modules::remove(&r));
                    let _ = tx.send(ModuleEvent::Done(result));
                });
                set(
                    self.status,
                    "Удаляю описание модуля. Настройки и модель сохраняются…",
                );
            }
            40 if !self.running => {
                if core::validate_game(game).is_err() {
                    set(self.status, "Сначала выберите папку игры.");
                } else {
                    self.pending = true;
                    self.command(Command::Start(game.to_path_buf()));
                    set(self.status, "Запускаю Voice…");
                }
            }
            41 if self.running => {
                self.pending = true;
                self.command(Command::Stop);
                set(self.status, "Останавливаю Voice…");
            }
            42 => {
                if let Some(mut c) = self.draft.clone() {
                    c.key = text(self.key);
                    c.words = text(self.words);
                    c.lang = ["ru", "en", "uk"][selected(self.lang).min(2)].into();
                    c.mode = ["hold", "toggle"][selected(self.mode).min(1)].into();
                    c.mic = self
                        .mic_ids
                        .get(selected(self.mic))
                        .cloned()
                        .unwrap_or_default();
                    c.auto_send = checked(self.send);
                    c.sounds = checked(self.sounds);
                    c.overlay = checked(self.overlay);
                    self.pending = true;
                    self.command(Command::Save(c));
                    set(self.status, "Сохраняю настройки Voice…");
                }
            }
            43 => {
                self.pending = true;
                self.command(Command::Microphones);
                set(self.status, "Получаю список микрофонов…");
            }
            _ => return false,
        }
        true
    }

    unsafe fn show_config(&mut self, c: Config) {
        set(self.key, &c.key);
        set(self.words, &c.words);
        SendMessageW(
            self.lang,
            CB_SETCURSEL,
            Some(WPARAM(match c.lang.as_str() {
                "en" => 1,
                "uk" => 2,
                _ => 0,
            })),
            None,
        );
        SendMessageW(
            self.mode,
            CB_SETCURSEL,
            Some(WPARAM(usize::from(c.mode == "toggle"))),
            None,
        );
        check(self.send, c.auto_send);
        check(self.sounds, c.sounds);
        check(self.overlay, c.overlay);
        self.mic_ids = vec![String::new()];
        if !c.mic.is_empty() {
            self.mic_ids.push(c.mic.clone());
        }
        let labels = if c.mic.is_empty() {
            vec!["По умолчанию"]
        } else {
            vec!["По умолчанию", "Сохранённый микрофон"]
        };
        combo_fill(self.mic, &labels, usize::from(!c.mic.is_empty()));
        self.draft = Some(c);
    }

    pub unsafe fn poll(&mut self) -> bool {
        let mut changed = false;
        let events: Vec<_> = self
            .module_rx
            .as_ref()
            .map(|rx| rx.try_iter().collect())
            .unwrap_or_default();
        for event in events {
            changed = true;
            match event {
                ModuleEvent::Progress(m) => set(self.status, &m),
                ModuleEvent::Checked(result) => {
                    self.module_rx = None;
                    match result {
                        Ok(release) => {
                            self.release = release;
                            self.module_label();
                            set(
                                self.status,
                                "Проверка модуля завершена. Совместимость проверяется при установке.",
                            );
                        }
                        Err(e) => {
                            self.release = modules::voice_bundle();
                            self.module_label();
                            set(self.status, &format!("{e}. Доступен встроенный пакет."));
                        }
                    }
                }
                ModuleEvent::Done(result) => {
                    self.module_rx = None;
                    (self.installed, self.installed_version, self.installed_error) =
                        Self::read_installed();
                    self.module_label();
                    set(
                        self.status,
                        &result.map_or_else(|e| e, |_| "Операция с модулем завершена.".into()),
                    );
                }
            }
        }
        let events: Vec<_> = self.controller.events.try_iter().collect();
        for event in events {
            changed = true;
            match event {
                Event::Running(result) => {
                    self.pending = false;
                    self.running = result.is_ok();
                    set(
                        self.status,
                        &result.map_or_else(
                            |e| e,
                            |_| "Voice запущен. При закрытии программы он остановится.".into(),
                        ),
                    );
                }
                Event::Stopped(result) => {
                    self.pending = false;
                    self.running = false;
                    set(
                        self.status,
                        &result.map_or_else(|e| e, |_| "Voice остановлен.".into()),
                    );
                }
                Event::Settings(result) => {
                    self.pending = false;
                    match result {
                        Ok(c) => {
                            self.show_config(c);
                            set(self.status, "Настройки Voice открыты.");
                        }
                        Err(e) => {
                            self.draft = None;
                            set(self.status, &e);
                        }
                    }
                }
                Event::Saved(result) => {
                    self.pending = false;
                    match result {
                        Ok(()) => {
                            self.pending = true;
                            self.command(Command::Read);
                        }
                        Err(e) => set(self.status, &e),
                    }
                }
                Event::Microphones(result) => {
                    self.pending = false;
                    match result {
                        Ok(mics) => self.show_microphones(mics),
                        Err(e) => set(self.status, &e),
                    }
                }
                Event::Notice(m) => set(self.status, &m),
                Event::Closed => {
                    self.closed = true;
                    self.controller.join();
                }
            }
        }
        if self
            .module_rx
            .as_ref()
            .is_some_and(|rx| matches!(rx.try_recv(), Err(TryRecvError::Disconnected)))
        {
            self.module_rx = None;
            changed = true;
            set(self.status, "Операция с модулем прервана.");
        }
        changed
    }

    unsafe fn show_microphones(&mut self, mics: Vec<Microphone>) {
        let current = self
            .mic_ids
            .get(selected(self.mic))
            .cloned()
            .unwrap_or_default();
        self.mic_ids = vec![String::new()];
        let mut names = vec!["По умолчанию".to_string()];
        for m in mics {
            self.mic_ids.push(m.id);
            names.push(m.name);
        }
        if !current.is_empty() && !self.mic_ids.contains(&current) {
            self.mic_ids.push(current);
            names.push("Сохранённый микрофон (недоступен)".into());
        }
        let selected = self
            .mic_ids
            .iter()
            .position(|id| id == self.draft.as_ref().map_or("", |c| c.mic.as_str()))
            .unwrap_or(0);
        combo_fill(
            self.mic,
            &names.iter().map(String::as_str).collect::<Vec<_>>(),
            selected,
        );
        set(self.status, "Список микрофонов обновлён.");
    }

    pub unsafe fn begin_close(&mut self) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.command(Command::Shutdown);
        set(self.status, "Останавливаю Voice и закрываю программу…");
    }
}
