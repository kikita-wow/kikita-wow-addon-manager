//! Раздел Voice. Системные операции выполняет контроллер вне потока окна.
#[path = "controller.rs"]
mod controller;
#[path = "login.rs"]
mod login;
pub fn wizard_window() -> Option<HWND> {
    login::wizard_window()
}
use super::{layout::Layout, place, raw_child, set};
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
    raw_child(p, w!("BUTTON"), s, x, y, width, 36, id, WS_TABSTOP.0)
}
unsafe fn label(p: HWND, s: &str, x: i32, y: i32, width: i32, height: i32) -> HWND {
    raw_child(p, w!("STATIC"), s, x, y, width, height, 0, 0)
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
        let remove = button(parent, "Удалить модуль", 36, 306, 168, 32);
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
                    "Модуль установлен"
                } else {
                    "Модуль не установлен"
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
    pub fn advanced_ready(&self) -> bool {
        self.login.ready()
    }
    pub unsafe fn layout(&self, l: Layout, dpi: u32) {
        let width = l.width - 72;
        place(self.nav[0], dpi, 24, 78, 120, 36);
        place(self.nav[1], dpi, 152, 78, 140, 36);
        place(self.nav[2], dpi, 300, 78, 160, 36);
        self.login.layout(l, dpi);
        place(self.state, dpi, 36, 164, width, 50);
        place(self.start, dpi, 36, 280, 168, 36);
        place(self.stop, dpi, 212, 280, 142, 36);
        place(self.remove, dpi, 36, 332, 168, 36);
        place(self.controls[4], dpi, 36, 128, width, 26);
        place(self.controls[5], dpi, 36, 218, width, 52);
        place(self.controls[6], dpi, 220, 338, width - 184, 28);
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
    pub unsafe fn visibility(&self) {
        super::theme::checked(self.nav[0], !self.is_module());
        super::theme::checked(self.nav[1], self.voice);
        super::theme::checked(self.nav[2], self.login.visible());
        let _ = InvalidateRect(Some(self.nav[0]), None, true);
        let _ = InvalidateRect(Some(self.nav[1]), None, true);
        let _ = InvalidateRect(Some(self.nav[2]), None, true);
        for h in &self.controls {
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
        let _ = EnableWindow(self.nav[0], !self.busy());
        let _ = EnableWindow(self.nav[1], self.installed && !self.busy());
        let _ = EnableWindow(self.nav[2], self.login.installed() && !self.busy());
        let _ = EnableWindow(
            self.start,
            self.installed && !self.running && !self.login.running() && !self.busy(),
        );
        let _ = EnableWindow(self.stop, self.running && !self.busy());
        let _ = EnableWindow(self.remove, self.installed && !self.running && !self.busy());
        self.login
            .visibility((self.busy() && !self.login.busy()) || self.running || self.pending);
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
            }
            21 if self.installed => {
                self.voice = true;
                self.login.show(false);
            }
            22 if self.login.installed() => {
                self.voice = false;
                self.login.show(true);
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
