//! Ограниченная карточка состояния и журнал по запросу.
use super::{layout, raw_child, set_raw, theme};
use std::{cell::RefCell, collections::VecDeque, sync::OnceLock};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
    },
    core::w,
};

const MAX_ENTRIES: usize = 150;
const MAX_CHARS: usize = 8192;
#[derive(Default)]
struct Store {
    parent: HWND,
    body: HWND,
    current: String,
    entries: VecDeque<String>,
    journal: Option<(HWND, HWND)>,
}
thread_local! { static STORE: RefCell<Store> = RefCell::new(Store::default()); }
pub unsafe fn attach(parent: HWND, body: HWND, text: &str) {
    STORE.with(|s| {
        *s.borrow_mut() = Store {
            parent,
            body,
            ..Default::default()
        }
    });
    update(body, text);
}
pub fn lines(body: HWND, width: i32) -> Vec<String> {
    STORE.with(|s| {
        let s = s.borrow();
        if s.body == body {
            layout::status_lines(&s.current, width)
        } else {
            vec![String::new()]
        }
    })
}
pub unsafe fn paint(body: HWND, lines: &[String]) {
    let value = lines.join("\r\n");
    let mut old = vec![0u16; (GetWindowTextLengthW(body) + 1).max(1) as usize];
    let n = GetWindowTextW(body, &mut old) as usize;
    if String::from_utf16_lossy(&old[..n]) != value {
        set_raw(body, &value);
    }
}
fn contents(s: &Store) -> String {
    s.entries
        .iter()
        .cloned()
        .collect::<Vec<_>>()
        .join("\r\n\r\n")
}
pub unsafe fn update(body: HWND, text: &str) -> bool {
    let event = STORE.with(|s| {
        let mut s = s.borrow_mut();
        if s.body != body {
            return None;
        }
        let text: String = text.chars().take(MAX_CHARS).collect();
        if s.current == text {
            return Some(None);
        }
        s.current = text.clone();
        s.entries.push_back(text);
        while s.entries.len() > MAX_ENTRIES {
            s.entries.pop_front();
        }
        Some(Some((s.parent, s.journal.map(|j| (j.1, contents(&s))))))
    });
    match event {
        None => false,
        Some(None) => true,
        Some(Some((parent, journal))) => {
            if let Some((edit, text)) = journal {
                set_raw(edit, &text);
            }
            let _ = PostMessageW(Some(parent), WM_APP + 2, WPARAM(0), LPARAM(0));
            true
        }
    }
}
pub fn window() -> Option<HWND> {
    STORE.with(|s| s.borrow().journal.map(|j| j.0))
}
unsafe fn size_edit(hwnd: HWND, edit: HWND) {
    let mut r = RECT::default();
    let _ = GetClientRect(hwnd, &mut r);
    let pad = layout::scale(12, GetDpiForWindow(hwnd).max(96));
    let _ = MoveWindow(
        edit,
        pad,
        pad,
        (r.right - 2 * pad).max(1),
        (r.bottom - 2 * pad).max(1),
        true,
    );
}
pub unsafe fn open(parent: HWND) {
    if let Some(hwnd) = window() {
        let _ = SetForegroundWindow(hwnd);
        return;
    }
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    let Ok(instance) = GetModuleHandleW(None) else {
        return;
    };
    let class = w!("KikitaWoWManagerJournal");
    if !*REGISTERED.get_or_init(|| {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: HINSTANCE(instance.0),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        }) != 0
    }) {
        return;
    }
    let dpi = GetDpiForWindow(parent).max(96);
    let Ok(hwnd) = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        w!("Журнал Kikita WoW"),
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        layout::scale(640, dpi),
        layout::scale(420, dpi),
        Some(parent),
        None,
        Some(HINSTANCE(instance.0)),
        None,
    ) else {
        return;
    };
    theme::dark_frame(hwnd);
    let text = STORE.with(|s| contents(&s.borrow()));
    let edit = raw_child(
        hwnd,
        w!("EDIT"),
        &text,
        0,
        0,
        1,
        1,
        1,
        WS_BORDER.0
            | WS_TABSTOP.0
            | WS_VSCROLL.0
            | ES_MULTILINE as u32
            | ES_READONLY as u32
            | ES_AUTOVSCROLL as u32,
    );
    theme::surface(edit, theme::Surface::Input);
    STORE.with(|s| s.borrow_mut().journal = Some((hwnd, edit)));
    size_edit(hwnd, edit);
    let _ = ShowWindow(hwnd, SW_SHOW);
}
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => {
            let edit = STORE.with(|s| s.borrow().journal.filter(|j| j.0 == hwnd).map(|j| j.1));
            if let Some(edit) = edit {
                size_edit(hwnd, edit);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => {
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            FillRect(HDC(w.0 as _), &r, theme::brush(theme::PAGE));
            LRESULT(1)
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => theme::control_color(HWND(l.0 as _), HDC(w.0 as _)),
        WM_THEMECHANGED | WM_SETTINGCHANGE => {
            theme::dark_frame(hwnd);
            DefWindowProcW(hwnd, msg, w, l)
        }
        WM_DESTROY => {
            let edit = STORE.with(|s| s.borrow_mut().journal.take().map(|j| j.1));
            if let Some(edit) = edit {
                theme::forget(edit);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}
