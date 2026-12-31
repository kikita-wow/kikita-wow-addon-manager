//! Раздел Voice. Системные операции выполняет контроллер вне потока окна.
#[path = "controller.rs"]
mod controller;
#[path = "login.rs"]
mod login;
pub fn wizard_window() -> Option<HWND> {
    login::wizard_window()
}
use super::{layout::Layout, place_rect, raw_child, set, theme};
use controller::{Command, Controller, Event};
use kikita_wow_addon_manager::modules;
use std::path::Path;
use windows::Win32::{
    Foundation::HWND,
    Graphics::Gdi::InvalidateRect,
    UI::{Input::KeyboardAndMouse::EnableWindow, WindowsAndMessaging::*},
};
use windows::core::w;

pub struct Views {
    voice: bool,
    parent: HWND,
    nav: [HWND; 3],
    controls: Vec<HWND>,
    state: HWND,
    start: HWND,
    stop: HWND,
    remove: HWND,
    status: HWND,
    controller: Controller,
    installed: bool,
    running: bool,
    pending: bool,
    closing: bool,
    closed: bool,
    login: login::Views,
}
unsafe fn button(p: HWND, s: &str, x: i32, y: i32, width: i32, id: isize) -> HWND {
    let h = raw_child(p, w!("BUTTON"), s, x, y, width, 36, id, WS_TABSTOP.0);
    if id >= 30 {
        theme::surface(h, theme::Surface::Panel);
    }
    h
}
unsafe fn label(p: HWND, s: &str, x: i32, y: i32, width: i32, height: i32) -> HWND {
    let h = raw_child(p, w!("STATIC"), s, x, y, width, height, 0, 0);
    theme::surface(h, theme::Surface::Panel);
    h
}
impl Views {
    pub unsafe fn new(parent: HWND, status: HWND) -> Self {
        let nav = [
            button(parent, "Аддоны", 24, 76, 120, 20),
            button(parent, "Voice Input", 152, 76, 140, 21),
            button(parent, "Advanced Login", 300, 76, 160, 22),
        ];
        let state = label(parent, "", 36, 160, 690, 52);
        let start = button(parent, "Запустить Voice", 36, 238, 168, 40);
        let stop = button(parent, "Остановить", 212, 238, 142, 41);
        let remove = button(parent, "Удалить из программы", 36, 306, 168, 32);
        theme::role(start, theme::Role::Primary);
        let controls = vec![
            state,
            start,
            stop,
            remove,
            label(parent, "Kikita WoW Voice Input", 36, 128, 680, 26),
            label(
                parent,
                "Настройки каналов, клавиш и речи доступны в игре через /kiv.\r\nМикрофон включается только после запуска Voice.",
                36,
                210,
                690,
                42,
            ),
            label(
                parent,
                "Удаление сохраняет настройки и модель.",
                220,
                314,
                490,
                25,
            ),
        ];
        let installed = modules::root()
            .and_then(|r| modules::installed(&r))
            .is_ok_and(|m| m.is_some());
        let mut this = Self {
            voice: false,
            parent,
            nav,
            controls,
            state,
            start,
            stop,
            remove,
            status,
            controller: Controller::new(),
            installed,
            running: false,
            pending: false,
            closing: false,
            closed: false,
            login: login::Views::new(parent),
        };
        this.login.refresh_installed();
        this.describe();
        this
    }
    unsafe fn describe(&self) {
        let model = kikita_wow_voice_input::speech::model_ready();
        set(
            self.state,
            &format!(
                "{} · Модель {}\r\n{}",
                if self.installed {
                    "Установлено"
                } else {
                    "Требуется восстановление"
                },
                if model {
                    "установлена"
                } else {
                    "отсутствует"
                },
                if self.running {
                    "Voice работает"
                } else {
                    "Voice остановлен"
                }
            ),
        );
    }
    pub fn busy(&self) -> bool {
        self.pending || self.closing || self.login.busy()
    }
    pub fn module_busy(&self) -> bool {
        self.login.busy()
    }
    pub fn voice_active(&self) -> bool {
        self.running || self.pending || self.login.running()
    }
    pub fn closed(&self) -> bool {
        self.closed && !self.login.running()
    }
    pub unsafe fn set_game(&mut self, game: &Path) {
        self.login.set_game(game);
    }
    pub fn voice_ready(&self) -> bool {
        modules::root()
            .and_then(|r| modules::installed(&r))
            .ok()
            .flatten()
            .is_some_and(|m| m.version == modules::voice_bundle().version)
            && kikita_wow_voice_input::speech::model_ready()
    }
    pub fn is_module(&self) -> bool {
        self.voice || self.login.visible()
    }
    pub fn has_nav(&self) -> bool {
        self.installed || self.login.installed()
    }
    pub fn advanced_ready(&self) -> bool {
        self.login.ready()
    }
    pub unsafe fn layout(&self, l: Layout, dpi: u32) {
        let mut slot = 0;
        if self.has_nav() {
            place_rect(self.nav[0], dpi, l.nav_rect(slot));
            slot += 1;
            if self.installed {
                place_rect(self.nav[1], dpi, l.nav_rect(slot));
                slot += 1;
            }
            if self.login.installed() {
                place_rect(self.nav[2], dpi, l.nav_rect(slot));
            }
        }
        self.login.layout(l, dpi);
        place_rect(self.controls[4], dpi, l.section_title());
        place_rect(self.state, dpi, l.section_state());
        place_rect(self.controls[5], dpi, l.section_hint());
        let buttons = l.section_buttons(&[168, 142, 190]);
        for (h, r) in [self.start, self.stop, self.remove]
            .into_iter()
            .zip(buttons)
        {
            place_rect(h, dpi, r);
        }
        // Подсказка об удалении находится в общем описании раздела.
        let _ = ShowWindow(self.controls[6], SW_HIDE);
    }
    pub unsafe fn refresh_installed(&mut self) {
        self.installed = modules::root()
            .and_then(|r| modules::installed(&r))
            .is_ok_and(|m| m.is_some());
        if !self.installed {
            self.voice = false;
        }
        self.login.refresh_installed();
        self.describe();
    }
    pub unsafe fn visibility(
        &self,
        voice_game_ready: bool,
        login_game_ready: bool,
        host_busy: bool,
    ) {
        for (h, active) in
            self.nav
                .into_iter()
                .zip([!self.is_module(), self.voice, self.login.visible()])
        {
            theme::role(h, theme::Role::Navigation { active });
            let _ = InvalidateRect(Some(h), None, false);
        }
        let _ = ShowWindow(self.nav[0], if self.has_nav() { SW_SHOW } else { SW_HIDE });
        for (i, h) in self.controls.iter().enumerate() {
            if i == 6 {
                continue;
            }
            let _ = ShowWindow(*h, if self.voice { SW_SHOW } else { SW_HIDE });
        }
        let _ = ShowWindow(self.nav[1], if self.installed { SW_SHOW } else { SW_HIDE });
        let _ = ShowWindow(
            self.nav[2],
            if self.login.installed() {
                SW_SHOW
            } else {
                SW_HIDE
            },
        );
        let _ = EnableWindow(self.nav[0], !self.busy() && !host_busy);
        let _ = EnableWindow(self.nav[1], self.installed && !self.busy() && !host_busy);
        let _ = EnableWindow(
            self.nav[2],
            self.login.installed() && !self.busy() && !host_busy,
        );
        let _ = EnableWindow(
            self.start,
            self.voice_ready()
                && voice_game_ready
                && !self.running
                && !self.login.running()
                && !self.busy()
                && !host_busy,
        );
        let _ = EnableWindow(self.stop, self.running && !self.busy() && !host_busy);
        let _ = EnableWindow(
            self.remove,
            self.installed && !self.running && !self.busy() && !host_busy,
        );
        self.login.visibility(
            (self.busy() && !self.login.busy()) || self.running || self.pending || host_busy,
            login_game_ready && self.login.ready(),
        );
    }
    pub unsafe fn handle(&mut self, id: usize, game: &Path) -> bool {
        if self.busy() {
            return false;
        }
        if (50..=54).contains(&id) && self.running {
            set(
                self.status,
                "Остановите Voice перед настройкой Advanced Login.",
            );
            return true;
        }
        if self.login.handle(id, self.parent, game, self.status) {
            return true;
        }
        match id {
            20 => {
                self.voice = false;
                self.login.show(false);
                set(self.status, "Каталог аддонов.");
            }
            21 if self.installed => {
                self.voice = true;
                self.login.show(false);
                set(self.status, "Раздел Voice Input.");
            }
            22 if self.login.installed() => {
                self.voice = false;
                self.login.show(true);
                set(self.status, "Раздел Advanced Login.");
            }
            40 if self.installed && !self.running && !self.login.running() => {
                self.pending = true;
                let _ = self
                    .controller
                    .commands
                    .send(Command::Start(game.to_path_buf()));
                set(self.status, "Запускаю Voice…");
            }
            41 if self.running => {
                self.pending = true;
                let _ = self.controller.commands.send(Command::Stop);
                set(self.status, "Останавливаю Voice…");
            }
            32 if self.installed && !self.running => {
                self.pending = true;
                let result = modules::root().and_then(|r| modules::remove(&r));
                self.pending = false;
                self.refresh_installed();
                set(
                    self.status,
                    &result.map_or_else(
                        |e| e,
                        |_| "Модуль удалён. Настройки и модель сохранены.".into(),
                    ),
                );
            }
            _ => return false,
        }
        true
    }
    pub unsafe fn poll(&mut self) -> bool {
        let events: Vec<_> = self.controller.events.try_iter().collect();
        let login_changed = self.login.poll(self.status);
        let changed = !events.is_empty() || login_changed;
        for event in events {
            match event {
                Event::Running(result) => {
                    self.pending = false;
                    self.running = result.is_ok();
                    set(
                        self.status,
                        &result.map_or_else(
                            |e| e,
                            |_| "Voice запущен. Микрофон включается при нажатии клавиши.".into(),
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
                Event::Notice(m) => set(self.status, &m),
                Event::Closed => {
                    self.closed = true;
                    self.controller.join();
                }
            }
        }
        if changed {
            self.describe();
        }
        changed
    }
    pub unsafe fn begin_close(&mut self) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.login.begin_close();
        let _ = self.controller.commands.send(Command::Shutdown);
        set(self.status, "Останавливаю Voice…");
    }
}
