//! Значок у часов: отдельный поток со скрытым окном. Окно программы говорит, что
//! показать, а нажатия получает обратно. Не под Windows значка нет.

/// Что нажали в значке.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Click {
    Open,
    /// Пункт меню по номеру в списке `View::items`.
    Item(usize),
    Exit,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct View {
    pub visible: bool,
    pub open: String,
    /// Пункты между «Открыть» и «Выйти».
    pub items: Vec<String>,
    pub exit: String,
}

#[cfg(windows)]
pub use windows::Tray;

#[cfg(not(windows))]
pub struct Tray;

#[cfg(not(windows))]
impl Tray {
    pub fn new(_click: impl Fn(Click) + Send + 'static) -> Option<Tray> {
        None
    }
    pub fn show(&mut self, _view: View) {}
    pub fn balloon(&self, _text: &str) {}
}

#[cfg(windows)]
mod windows {
    use std::cell::RefCell;
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex, PoisonError};
    use std::thread::JoinHandle;

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
        NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    use super::{Click, View};

    const ICON_MESSAGE: u32 = WM_APP + 1;
    const REFRESH: u32 = WM_APP + 2;
    /// Щелчок по уведомлению (`WM_USER + 5`).
    const NIN_BALLOONUSERCLICK: u32 = WM_USER + 5;
    const NAME: &str = "Kikita WoW Addon Manager";

    #[derive(Default)]
    struct Wanted {
        view: View,
        balloon: Option<String>,
    }

    struct Local {
        wanted: Arc<Mutex<Wanted>>,
        click: Box<dyn Fn(Click)>,
        added: bool,
        /// Проводник перезапустился: значок надо поставить заново.
        restarted: u32,
    }

    thread_local! {
        static LOCAL: RefCell<Option<Local>> = const { RefCell::new(None) };
    }

    pub struct Tray {
        window: usize,
        wanted: Arc<Mutex<Wanted>>,
        thread: Option<JoinHandle<()>>,
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// Строка в поле фиксированной длины с нулём в конце.
    fn copy<const N: usize>(to: &mut [u16; N], text: &str) {
        for (slot, c) in to.iter_mut().zip(text.encode_utf16().take(N - 1)) {
            *slot = c;
        }
    }

    fn data(window: HWND) -> NOTIFYICONDATAW {
        // SAFETY: нулевая структура допустима, дальше заполняются нужные поля.
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = window;
        data.uID = 1;
        data
    }

    fn refresh(window: HWND, local: &mut Local) {
        let (view, balloon) = {
            let mut w = local.wanted.lock().unwrap_or_else(PoisonError::into_inner);
            (w.view.clone(), w.balloon.take())
        };
        let mut icon = data(window);
        if !view.visible {
            if std::mem::take(&mut local.added) {
                // SAFETY: структура описывает свой значок.
                unsafe { Shell_NotifyIconW(NIM_DELETE, &icon) };
            }
            return;
        }
        icon.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        icon.uCallbackMessage = ICON_MESSAGE;
        // SAFETY: значок программы — ресурс №1 своего модуля; общий, освобождать не нужно.
        icon.hIcon = unsafe {
            LoadImageW(
                GetModuleHandleW(std::ptr::null()),
                1 as _,
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_SHARED,
            )
        };
        copy(&mut icon.szTip, NAME);
        if let Some(text) = &balloon {
            icon.uFlags |= NIF_INFO;
            icon.dwInfoFlags = NIIF_INFO;
            copy(&mut icon.szInfoTitle, "Kikita WoW");
            copy(&mut icon.szInfo, text);
        }
        let message = if local.added { NIM_MODIFY } else { NIM_ADD };
        // SAFETY: структура заполнена, строки заканчиваются нулём.
        local.added = unsafe { Shell_NotifyIconW(message, &icon) } != 0;
    }

    fn menu(window: HWND, view: &View) -> Option<Click> {
        // SAFETY: меню создаётся, показывается и удаляется в этом же потоке.
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return None;
            }
            let add = |id: usize, text: &str| AppendMenuW(menu, MF_STRING, id, wide(text).as_ptr());
            add(1, &view.open);
            for (i, item) in view.items.iter().enumerate() {
                add(100 + i, item);
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            add(2, &view.exit);
            SetMenuDefaultItem(menu, 1, 0);
            let mut at = POINT { x: 0, y: 0 };
            GetCursorPos(&mut at);
            /* без этого меню не закрывается щелчком мимо */
            SetForegroundWindow(window);
            let chosen = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                at.x,
                at.y,
                0,
                window,
                std::ptr::null(),
            );
            DestroyMenu(menu);
            match chosen as usize {
                1 => Some(Click::Open),
                2 => Some(Click::Exit),
                n if n >= 100 => Some(Click::Item(n - 100)),
                _ => None,
            }
        }
    }

    unsafe extern "system" fn procedure(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            ICON_MESSAGE => {
                match (lparam as u32) & 0xffff {
                    WM_LBUTTONUP | NIN_BALLOONUSERCLICK => send(Click::Open),
                    WM_RBUTTONUP => {
                        /* меню крутит свой цикл сообщений: состояние не держим занятым */
                        let view = LOCAL.with_borrow(|l| {
                            let l = l.as_ref()?;
                            let w = l.wanted.lock().unwrap_or_else(PoisonError::into_inner);
                            Some(w.view.clone())
                        });
                        if let Some(click) = view.and_then(|v| menu(window, &v)) {
                            send(click);
                        }
                    }
                    _ => {}
                }
                0
            }
            REFRESH => {
                LOCAL.with_borrow_mut(|l| {
                    if let Some(l) = l {
                        refresh(window, l);
                    }
                });
                0
            }
            WM_CLOSE => {
                // SAFETY: своё окно в своём потоке.
                unsafe {
                    Shell_NotifyIconW(NIM_DELETE, &data(window));
                    DestroyWindow(window);
                }
                0
            }
            WM_DESTROY => {
                // SAFETY: завершает цикл этого потока.
                unsafe { PostQuitMessage(0) };
                0
            }
            other => {
                LOCAL.with_borrow_mut(|l| {
                    if let Some(l) = l
                        && other == l.restarted
                    {
                        l.added = false;
                        refresh(window, l);
                    }
                });
                // SAFETY: остальное — как обычно.
                unsafe { DefWindowProcW(window, message, wparam, lparam) }
            }
        }
    }

    fn send(click: Click) {
        LOCAL.with_borrow(|l| {
            if let Some(l) = l {
                (l.click)(click);
            }
        });
    }

    impl Tray {
        pub fn new(click: impl Fn(Click) + Send + 'static) -> Option<Tray> {
            let wanted = Arc::new(Mutex::new(Wanted::default()));
            let shared = wanted.clone();
            let (ready, window) = mpsc::channel();
            let thread = std::thread::Builder::new()
                .name("kikita-tray".into())
                .spawn(move || {
                    let class = wide("KikitaWoWManagerTray");
                    // SAFETY: класс и окно живут в этом потоке до конца его цикла.
                    let window = unsafe {
                        let instance = GetModuleHandleW(std::ptr::null());
                        let mut info: WNDCLASSW = std::mem::zeroed();
                        info.lpfnWndProc = Some(procedure);
                        info.hInstance = instance;
                        info.lpszClassName = class.as_ptr();
                        RegisterClassW(&info);
                        let restarted = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
                        LOCAL.set(Some(Local {
                            wanted: shared,
                            click: Box::new(click),
                            added: false,
                            restarted,
                        }));
                        CreateWindowExW(
                            0,
                            class.as_ptr(),
                            class.as_ptr(),
                            WS_OVERLAPPED,
                            0,
                            0,
                            0,
                            0,
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                            instance,
                            std::ptr::null(),
                        )
                    };
                    let _ = ready.send(window as usize);
                    if window.is_null() {
                        return;
                    }
                    // SAFETY: обычный цикл сообщений своего потока.
                    unsafe {
                        let mut message: MSG = std::mem::zeroed();
                        while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                            DispatchMessageW(&message);
                        }
                    }
                })
                .ok()?;
            let window = window.recv().ok().filter(|&w| w != 0)?;
            Some(Tray {
                window,
                wanted,
                thread: Some(thread),
            })
        }

        fn post(&self, message: u32) {
            // SAFETY: сообщение своему окну; дескриптор жив, пока жив `Tray`.
            unsafe { PostMessageW(self.window as HWND, message, 0, 0) };
        }

        pub fn show(&mut self, view: View) {
            {
                let mut w = self.wanted.lock().unwrap_or_else(PoisonError::into_inner);
                if w.view == view {
                    return;
                }
                w.view = view;
            }
            self.post(REFRESH);
        }

        /// Уведомление у часов; без значка не показывается.
        pub fn balloon(&self, text: &str) {
            self.wanted
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .balloon = Some(text.into());
            self.post(REFRESH);
        }
    }

    impl Drop for Tray {
        fn drop(&mut self) {
            self.post(WM_CLOSE);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
}
