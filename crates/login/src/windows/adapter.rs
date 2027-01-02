//! Окно запущенной нами игры: готовность экрана входа и ввод сообщениями в это окно.

use std::os::windows::io::AsRawHandle;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use kikita_game::Client;
use windows::Win32::Foundation::{FILETIME, HANDLE, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::System::Threading::GetProcessTimes;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_BACK, VK_DELETE, VK_HOME, VK_LBUTTON, VK_MENU, VK_RBUTTON, VK_RETURN,
    VK_SPACE, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindow,
    GetWindowRect, GetWindowThreadProcessId, IsWindow, IsWindowVisible, PostMessageW,
    SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_CHAR, WM_KEYDOWN, WM_KEYUP, WM_NULL,
};
use windows::core::BOOL;

use crate::client::{LoginClient, launch_error};
use crate::error::{ErrorCode as E, Res};
use crate::flow::{Answer, Key, Window};
use crate::gamefiles::Log;
use crate::identity::CredentialKey;
use crate::realmlist::verify_endpoint;
use crate::secret::wipe;

pub(super) struct GameWindow<'a> {
    client: &'static Client,
    login: &'static LoginClient,
    key: &'a CredentialKey,
    child: Child,
    screen: Log,
    connection: Log,
    window: Option<HWND>,
}

impl<'a> GameWindow<'a> {
    pub fn launch(
        client: &'static Client,
        login: &'static LoginClient,
        key: &'a CredentialKey,
    ) -> Res<Self> {
        verify_endpoint(client, key, None)?;
        let screen = Log::watch(key.game(), login.screen_log);
        let connection = Log::watch(key.game(), login.connection_log);
        let child = Command::new(key.exe_path())
            .current_dir(key.game())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(launch_error)?;
        // Прежние нажатия к экрану входа не относятся.
        pressed_since_last_call();
        Ok(Self {
            client,
            login,
            key,
            child,
            screen,
            connection,
            window: None,
        })
    }

    fn running(&mut self) -> Res<()> {
        match self.child.try_wait() {
            Ok(None) => Ok(()),
            Ok(Some(_)) => Err(E::GameClosed),
            Err(_) => Err(E::ProcessCheckFailed),
        }
    }

    fn created(&self) -> Res<u64> {
        let mut t = [FILETIME::default(); 4];
        let [c, e, k, u] = &mut t;
        // SAFETY: дескриптор принадлежит живому `child`.
        unsafe { GetProcessTimes(HANDLE(self.child.as_raw_handle()), c, e, k, u) }
            .map_err(|_| E::ProcessCheckFailed)?;
        Ok(((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64)
    }

    fn owned(&self, window: HWND) -> bool {
        let mut pid = 0;
        // SAFETY: чужой или закрытый HWND даёт отказ, а не ошибку памяти.
        unsafe {
            IsWindow(Some(window)).as_bool()
                && GetWindowThreadProcessId(window, Some(&mut pid)) != 0
                && pid == self.child.id()
        }
    }

    fn target(&self) -> Res<HWND> {
        self.window
            .filter(|w| self.owned(*w))
            .ok_or(E::WindowUnavailable)
    }

    fn post(&self, message: u32, w: usize, l: isize) -> Res<()> {
        // SAFETY: сообщения клавиатуры не несут указателей.
        unsafe { PostMessageW(Some(self.target()?), message, WPARAM(w), LPARAM(l)) }
            .map_err(|_| E::InputInterrupted)
    }
}

/// Главное окно игры: служебные окна процесса отличаются классом.
fn find_window(pid: u32, classes: &[&str]) -> Option<HWND> {
    struct Search<'a> {
        pid: u32,
        classes: &'a [&'a str],
        found: Option<HWND>,
    }
    unsafe extern "system" fn each(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: указатель на `Search` живёт всё время EnumWindows.
        unsafe {
            let search = &mut *(search.0 as *mut Search);
            let mut pid = 0;
            GetWindowThreadProcessId(window, Some(&mut pid));
            let main = IsWindowVisible(window).as_bool() && GetWindow(window, GW_OWNER).is_err();
            let mut name = [0u16; 64];
            let length = GetClassNameW(window, &mut name).max(0) as usize;
            let name = String::from_utf16_lossy(&name[..length]);
            let game = search.classes.iter().any(|c| name.starts_with(c));
            if pid == search.pid && main && game {
                search.found = Some(window);
                return false.into();
            }
            true.into()
        }
    }
    let mut search = Search {
        pid,
        classes,
        found: None,
    };
    // SAFETY: см. `each`. Остановка перебора возвращается как ошибка.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut search as isize)) };
    search.found
}

/// Щелчок и печать после прошлого вызова. Кнопки мыши могут быть переставлены, поэтому
/// считаются обе; Tab вместе с Alt — переход между окнами, не ввод в игру.
fn pressed_since_last_call() -> (bool, bool) {
    // SAFETY: функция без указателей.
    let pressed = |key: u16| unsafe { GetAsyncKeyState(i32::from(key)) } != 0;
    let click = pressed(VK_LBUTTON.0) | pressed(VK_RBUTTON.0);
    let alt = pressed(VK_MENU.0);
    let mut typed = false;
    // Без короткого замыкания: опрос заодно сбрасывает прежние нажатия.
    for key in (0x30..=0x5a).chain(0x60..=0x6f).chain(0xba..=0xe2) {
        typed |= pressed(key);
    }
    for key in [VK_TAB, VK_BACK, VK_RETURN, VK_SPACE, VK_DELETE] {
        typed |= pressed(key.0);
    }
    (click, typed && !alt)
}

impl Window for GameWindow<'_> {
    fn ready(&mut self) -> Res<bool> {
        self.running()?;
        if self.window.is_none_or(|w| !self.owned(w)) {
            self.window = find_window(self.child.id(), self.login.windows);
        }
        let Some(window) = self.window else {
            return Ok(false);
        };
        if !self.screen.changed() {
            return Ok(false);
        }
        // Пока экран грузится, игра на сообщения не отвечает.
        // SAFETY: WM_NULL ничего не делает, ожидание ограничено.
        let answered = unsafe {
            SendMessageTimeoutW(
                window,
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                250,
                None,
            )
        };
        Ok(answered.0 != 0)
    }

    fn disturbed(&mut self) -> bool {
        let (click, typed) = pressed_since_last_call();
        let Some(window) = self.window else {
            return false;
        };
        let (mut point, mut area) = (POINT::default(), RECT::default());
        // SAFETY: указатели на локальные значения.
        unsafe {
            if GetForegroundWindow() != window {
                return false;
            }
            let inside = GetCursorPos(&mut point).is_ok()
                && GetWindowRect(window, &mut area).is_ok()
                && (area.left..area.right).contains(&point.x)
                && (area.top..area.bottom).contains(&point.y);
            typed || (click && inside)
        }
    }

    fn verify(&mut self) -> Res<()> {
        self.running()?;
        self.target()?;
        verify_endpoint(self.client, self.key, Some(self.created()?))
    }

    fn key(&mut self, key: Key) -> Res<()> {
        let (code, scan) = match key {
            Key::Tab => (VK_TAB, 0x0f),
            // 0x100 — признак отдельных клавиш управления курсором.
            Key::Home => (VK_HOME, 0x147),
            Key::Delete => (VK_DELETE, 0x153),
            Key::Enter => (VK_RETURN, 0x1c),
        };
        let down = 1 | (scan << 16);
        self.post(WM_KEYDOWN, usize::from(code.0), down)?;
        self.post(WM_KEYUP, usize::from(code.0), down | 0xC000_0000)
    }

    fn text(&mut self, units: &[u16]) -> Res<()> {
        for unit in units {
            let mut value = [usize::from(*unit)];
            let sent = self.post(WM_CHAR, value[0], 1);
            wipe(&mut value);
            sent?;
        }
        Ok(())
    }

    fn answer(&mut self) -> Option<Answer> {
        self.connection.answer(self.login.rejections)
    }

    fn wait(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}
