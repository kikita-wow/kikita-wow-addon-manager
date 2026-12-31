//! Небольшие окна настройки. Кадры существуют только в памяти до завершения мастера.
use super::super::super::{layout, theme};
use super::{forget_profiles, preferences, save_calibration, save_setup, selected_profile};
use kikita_wow_addon_manager::{advanced_state as state, login as runtime};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        mpsc::{self, Receiver, TryRecvError},
    },
};
use windows::{
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::EM_SETLIMITTEXT,
            Input::KeyboardAndMouse::{ReleaseCapture, SetCapture},
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

thread_local! {
    static WIZARD: RefCell<Option<Wizard>> = const { RefCell::new(None) };
    static RESULT: RefCell<Option<String>> = const { RefCell::new(None) };
}
struct Wizard {
    hwnd: HWND,
    game: PathBuf,
    controls: Vec<HWND>,
    positions: Vec<layout::Rect>,
    font: isize,
    dpi: u32,
    mode: Mode,
    notice: String,
}
enum Mode {
    Setup {
        wtf: HWND,
        server: HWND,
        account: HWND,
        password: HWND,
    },
    Capture {
        frames: Vec<runtime::CalibrationFrame>,
        waiting: bool,
        job: Option<Receiver<Result<runtime::CalibrationFrame, String>>>,
        identity: String,
    },
    Select {
        focused: runtime::CalibrationFrame,
        unfocused: runtime::CalibrationFrame,
        empty_focused: runtime::CalibrationFrame,
        empty_unfocused: runtime::CalibrationFrame,
        selection: runtime::CalibrationSelection,
        step: usize,
        identity: String,
        drag: Option<(u32, u32)>,
        candidate: Option<runtime::Rect>,
    },
    Confirm {
        uninstall: bool,
    },
}
const STEPS: [&str; 7] = [
    "Первый неподвижный ориентир интерфейса",
    "Второй независимый ориентир интерфейса",
    "Поле имени аккаунта целиком, без подписи",
    "Название сервера на экране, если оно видно",
    "Рамка фокуса вне поля пароля, если она меняется",
    "Пустое поле пароля целиком",
    "Кнопка входа",
];
fn rect_mut(s: &mut runtime::CalibrationSelection, step: usize) -> Option<&mut runtime::Rect> {
    match step {
        0 => Some(&mut s.anchor1),
        1 => Some(&mut s.anchor2),
        2 => Some(&mut s.account),
        3 => Some(&mut s.server),
        4 => Some(&mut s.focus),
        5 => Some(&mut s.password),
        6 => Some(&mut s.login),
        _ => None,
    }
}
fn rectangles(s: runtime::CalibrationSelection) -> [runtime::Rect; 7] {
    [
        s.anchor1, s.anchor2, s.account, s.server, s.focus, s.password, s.login,
    ]
}
pub fn is_open() -> bool {
    WIZARD.with(|w| w.borrow().is_some())
}
pub fn window() -> Option<HWND> {
    WIZARD.with(|w| w.borrow().as_ref().map(|v| v.hwnd))
}
pub fn take_result() -> Option<String> {
    RESULT.with(|r| r.borrow_mut().take())
}

unsafe fn create_window(
    parent: HWND,
    title: &str,
    width: i32,
    height: i32,
    game: &Path,
    mode: Mode,
) -> Result<(), String> {
    if is_open() {
        return Err("Мастер уже открыт.".into());
    }
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    let module = HINSTANCE(GetModuleHandleW(None).map_err(|e| e.to_string())?.0);
    let class = w!("KikitaAdvancedLoginWizard");
    if !*REGISTERED.get_or_init(|| {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: module,
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc) != 0
    }) {
        return Err("Не удалось зарегистрировать окно мастера.".into());
    }
    let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(parent).max(96);
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        &HSTRING::from(title),
        WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        layout::scale(width, dpi),
        layout::scale(height, dpi),
        Some(parent),
        None,
        Some(module),
        None,
    )
    .map_err(|e| e.to_string())?;
    theme::dark_frame(hwnd);
    let (font, title) = super::super::super::fonts(dpi);
    let _ = DeleteObject(HGDIOBJ(title as _));
    WIZARD.with(|w| {
        *w.borrow_mut() = Some(Wizard {
            hwnd,
            game: game.into(),
            controls: Vec::new(),
            positions: Vec::new(),
            font,
            dpi,
            mode,
            notice: String::new(),
        })
    });
    let init = WIZARD.with(|w| {
        let mut slot = w.borrow_mut();
        let win = slot.as_mut().unwrap();
        match &win.mode {
            Mode::Capture { .. } => controls_capture(win),
            Mode::Confirm { .. } => controls_confirm(win),
            _ => Ok(()),
        }
    });
    if let Err(e) = init {
        close(None);
        return Err(e);
    }
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetForegroundWindow(hwnd);
    Ok(())
}
unsafe fn child(
    win: &mut Wizard,
    class: PCWSTR,
    text: &str,
    x: i32,
    y: i32,
    wid: i32,
    hei: i32,
    id: isize,
    style: u32,
) -> Result<HWND, String> {
    let class_name = class.to_string().unwrap_or_default();
    let style = if class_name == "BUTTON" {
        (style & !0xF) | BS_OWNERDRAW as u32
    } else {
        style
    };
    let scale = |v| layout::scale(v, win.dpi);
    let h = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        &HSTRING::from(text),
        WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | style),
        scale(x),
        scale(y),
        scale(wid),
        scale(hei),
        Some(win.hwnd),
        Some(HMENU(id as _)),
        None,
        None,
    )
    .map_err(|e| e.to_string())?;
    SendMessageW(
        h,
        WM_SETFONT,
        Some(WPARAM(win.font as usize)),
        Some(LPARAM(0)),
    );
    if class_name == "EDIT" {
        theme::surface(h, theme::Surface::Input);
    }
    win.controls.push(h);
    win.positions.push(layout::Rect::new(x, y, wid, hei));
    Ok(h)
}
unsafe fn label(
    win: &mut Wizard,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) -> Result<(), String> {
    child(win, w!("STATIC"), text, x, y, w, h, 0, 0).map(|_| ())
}
unsafe fn button(
    win: &mut Wizard,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    id: isize,
) -> Result<(), String> {
    child(win, w!("BUTTON"), text, x, y, w, 32, id, WS_TABSTOP.0).map(|_| ())
}
unsafe fn primary_button(
    win: &mut Wizard,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    id: isize,
) -> Result<(), String> {
    let h = child(win, w!("BUTTON"), text, x, y, w, 32, id, WS_TABSTOP.0)?;
    theme::role(h, theme::Role::Primary);
    Ok(())
}
unsafe fn clear_controls(win: &mut Wizard) {
    for h in win.controls.drain(..) {
        theme::forget(h);
        let _ = DestroyWindow(h);
    }
    win.positions.clear();
}
pub unsafe fn setup(parent: HWND, game: &Path) -> Result<(), String> {
    kikita_wow_addon_manager::validate_game(game)?;
    let profiles = state::load_profiles()?;
    let old = selected_profile(game, &profiles).map(|i| &profiles[i]);
    let values = old
        .map(|p| {
            (
                p.wtf_account.as_str(),
                p.server.as_str(),
                p.account.as_str(),
            )
        })
        .unwrap_or(("", "", ""));
    let empty = HWND::default();
    create_window(
        parent,
        "Профиль Advanced Login",
        550,
        390,
        game,
        Mode::Setup {
            wtf: empty,
            server: empty,
            account: empty,
            password: empty,
        },
    )?;
    let result = WIZARD.with(|w| -> Result<(), String> {
        let mut slot = w.borrow_mut();
        let win = slot.as_mut().unwrap();
        label(
            win,
            "Пароль сохраняется в диспетчере учётных данных Windows.",
            20,
            14,
            500,
            25,
        )?;
        label(win, "Папка аккаунта в WTF\\Account", 20, 48, 490, 22)?;
        let style = WS_BORDER.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32;
        let wtf = child(win, w!("EDIT"), values.0, 20, 72, 500, 26, 0, style)?;
        label(win, "Адрес сервера из realmlist.wtf", 20, 104, 490, 22)?;
        let server = child(win, w!("EDIT"), values.1, 20, 128, 500, 26, 0, style)?;
        label(
            win,
            "Имя игрового аккаунта с точным регистром",
            20,
            160,
            490,
            22,
        )?;
        let account = child(win, w!("EDIT"), values.2, 20, 184, 500, 26, 0, style)?;
        label(
            win,
            "Пароль. Введите заново для сохранения.",
            20,
            216,
            490,
            22,
        )?;
        let password = child(
            win,
            w!("EDIT"),
            "",
            20,
            240,
            500,
            26,
            0,
            style | ES_PASSWORD as u32,
        )?;
        let _ = SendMessageW(password, EM_SETLIMITTEXT, Some(WPARAM(256)), None);
        for h in [wtf, server, account] {
            let _ = SendMessageW(h, EM_SETLIMITTEXT, Some(WPARAM(128)), None);
        }
        primary_button(win, "Сохранить", 20, 294, 150, 1)?;
        button(win, "Отмена", 180, 294, 120, 2)?;
        win.mode = Mode::Setup {
            wtf,
            server,
            account,
            password,
        };
        Ok(())
    });
    if let Err(e) = result {
        close(None);
        return Err(e);
    }
    Ok(())
}
pub unsafe fn calibration(parent: HWND, game: &Path) -> Result<(), String> {
    let profiles = state::load_profiles()?;
    let i = selected_profile(game, &profiles).ok_or("Сначала настройте профиль.")?;
    let pref = preferences(&profiles[i])?.ok_or("Настройки игры не получены.")?;
    state::validate_preferences(&profiles[i], pref)?;
    let identity = format!("{} · {}", profiles[i].account, profiles[i].server);
    create_window(
        parent,
        "Калибровка экрана входа",
        960,
        720,
        game,
        Mode::Capture {
            frames: Vec::new(),
            waiting: false,
            job: None,
            identity,
        },
    )
}
pub unsafe fn confirm(parent: HWND, game: &Path, uninstall: bool) -> Result<(), String> {
    create_window(
        parent,
        "Advanced Login",
        560,
        240,
        game,
        Mode::Confirm { uninstall },
    )
}
unsafe fn controls_capture(win: &mut Wizard) -> Result<(), String> {
    clear_controls(win);
    primary_button(win, "Снять кадр через 5 секунд", 20, 145, 225, 3)?;
    button(win, "Отмена", 255, 145, 120, 2)
}
unsafe fn controls_confirm(win: &mut Wizard) -> Result<(), String> {
    primary_button(win, "Удалить", 20, 125, 130, 1)?;
    button(win, "Отмена", 160, 125, 120, 2)
}
unsafe fn controls_select(win: &mut Wizard) -> Result<(), String> {
    clear_controls(win);
    let mut r = RECT::default();
    let _ = GetClientRect(win.hwnd, &mut r);
    let bottom = layout::logical(r.bottom, win.dpi);
    primary_button(win, "Далее", 20, bottom - 48, 120, 3)?;
    button(win, "Пропустить", 150, bottom - 48, 130, 4)?;
    button(win, "Назад", 290, bottom - 48, 110, 5)?;
    button(win, "Отмена", 410, bottom - 48, 120, 2)?;
    sync_select_controls(win);
    Ok(())
}
unsafe fn sync_select_controls(win: &Wizard) {
    let Mode::Select { step, .. } = &win.mode else {
        return;
    };
    if win.controls.len() < 4 {
        return;
    }
    let _ = SetWindowTextW(
        win.controls[0],
        if *step == 7 {
            w!("Сохранить")
        } else {
            w!("Далее")
        },
    );
    let _ = ShowWindow(
        win.controls[1],
        if *step == 3 || *step == 4 {
            SW_SHOW
        } else {
            SW_HIDE
        },
    );
    let _ = ShowWindow(win.controls[2], if *step > 0 { SW_SHOW } else { SW_HIDE });
}
struct Secret(Vec<u16>);
impl Drop for Secret {
    fn drop(&mut self) {
        for c in &mut self.0 {
            unsafe {
                std::ptr::write_volatile(c, 0);
            }
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}
unsafe fn field(h: HWND) -> String {
    let mut buf = [0u16; 130];
    let n = GetWindowTextW(h, &mut buf).max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}
unsafe fn save_fields(win: &mut Wizard) -> Result<(), String> {
    let Mode::Setup {
        wtf,
        server,
        account,
        password,
    } = win.mode
    else {
        return Err("Неверный режим.".into());
    };
    let mut secret = Secret(vec![0; 258]);
    let n = GetWindowTextW(password, &mut secret.0).max(0) as usize;
    let _ = SetWindowTextW(password, w!(""));
    save_setup(
        &win.game,
        &field(wtf),
        &field(server),
        &field(account),
        &secret.0[..n],
    )
}
unsafe fn close(message: Option<String>) {
    let win = WIZARD.with(|w| w.borrow_mut().take());
    if let Some(win) = win {
        if let Mode::Setup { password, .. } = win.mode {
            let _ = SetWindowTextW(password, w!(""));
        }
        let _ = KillTimer(Some(win.hwnd), 1);
        let _ = KillTimer(Some(win.hwnd), 2);
        let _ = DestroyWindow(win.hwnd);
        for h in win.controls {
            theme::forget(h);
        }
        let _ = DeleteObject(HGDIOBJ(win.font as _));
        RESULT.with(|r| *r.borrow_mut() = Some(message.unwrap_or_default()));
    }
}
fn viewport(client: RECT, frame: &runtime::CalibrationFrame, dpi: u32) -> (i32, i32, i32, i32) {
    let aw = (client.right - layout::scale(40, dpi)).max(1);
    let ah = (client.bottom - layout::scale(140, dpi)).max(1);
    let scale = (aw as f64 / frame.width as f64).min(ah as f64 / frame.height as f64);
    let w = (frame.width as f64 * scale).max(1.0) as i32;
    let h = (frame.height as f64 * scale).max(1.0) as i32;
    ((client.right - w) / 2, layout::scale(80, dpi), w, h)
}
fn point(hwnd: HWND, f: &runtime::CalibrationFrame, l: LPARAM) -> Option<(u32, u32)> {
    let mut c = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut c);
    }
    let (x, y, w, h) = viewport(
        c,
        f,
        unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd).max(96) },
    );
    let px = (l.0 as u16 as i16) as i32;
    let py = ((l.0 >> 16) as u16 as i16) as i32;
    if px < x || py < y || px >= x + w || py >= y + h {
        return None;
    }
    Some((
        ((px - x) as u64 * f.width as u64 / w as u64) as u32,
        ((py - y) as u64 * f.height as u64 / h as u64) as u32,
    ))
}
fn drag_rect(a: (u32, u32), b: (u32, u32)) -> runtime::Rect {
    runtime::Rect {
        x: a.0.min(b.0),
        y: a.1.min(b.1),
        width: a.0.abs_diff(b.0) + 1,
        height: a.1.abs_diff(b.1) + 1,
    }
}
unsafe fn paint(win: &Wizard) {
    let mut ps = PAINTSTRUCT::default();
    let dc = BeginPaint(win.hwnd, &mut ps);
    let previous = SelectObject(dc, HGDIOBJ(win.font as _));
    SetBkMode(dc, TRANSPARENT);
    SetTextColor(dc, theme::TEXT);
    let s = |v| layout::scale(v, win.dpi);
    let mut client = RECT::default();
    let _ = GetClientRect(win.hwnd, &mut client);
    let text = match &win.mode {
        Mode::Setup { .. } => String::new(),
        Mode::Confirm { uninstall } => {
            if *uninstall {
                "Удалить модуль, аддон выбранной игры и все пароли Advanced Login из Windows?\nНастройки в WTF останутся. Аддон будет перемещён в резервную копию.".into()
            } else {
                "Удалить пароль и калибровку выбранной игры?".into()
            }
        }
        Mode::Capture {
            frames,
            waiting,
            identity,
            ..
        } => {
            if *waiting {
                "Переключитесь в WoW. Кадр будет снят через 5 секунд.".into()
            } else {
                let instruction = match frames.len() {
                    0 => {
                        "Проверьте имя и сервер в WoW. Очистите пароль и установите фокус в его поле."
                    }
                    1 => "Оставьте имя заполненным и пароль пустым. Установите фокус в поле имени.",
                    2 => "Очистите имя и пароль. Установите фокус в поле имени.",
                    _ => "Оставьте имя и пароль пустыми. Установите фокус в поле пароля.",
                };
                format!(
                    "Кадр {} / 4 · {identity}\n{instruction}\nНажмите кнопку, за 5 секунд переключитесь в WoW и затем вернитесь сюда.\nЗахват Windows 10 1903+ может зависеть от режима отображения игры.",
                    frames.len() + 1
                )
            }
        }
        Mode::Select { step, identity, .. } => {
            if *step < 7 {
                format!(
                    "{} / 7. {}. Выделите область мышью, затем нажмите «Далее».",
                    step + 1,
                    STEPS[*step]
                )
            } else {
                format!("Профиль {identity}. Проверьте соответствие экрану и нажмите «Сохранить».")
            }
        }
    };
    let bottom = match win.mode {
        Mode::Capture { .. } => 140,
        Mode::Confirm { .. } => 118,
        _ => 56,
    };
    let mut bounds = RECT {
        left: s(20),
        top: s(12),
        right: client.right - s(20),
        bottom: s(bottom),
    };
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    DrawTextW(
        dc,
        &mut wide,
        &mut bounds,
        DT_LEFT | DT_WORDBREAK | DT_NOPREFIX,
    );
    if let Mode::Select {
        focused,
        selection,
        step,
        candidate,
        ..
    } = &win.mode
    {
        let mut c = RECT::default();
        let _ = GetClientRect(win.hwnd, &mut c);
        let (x, y, w, h) = viewport(c, focused, win.dpi);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: focused.width as i32,
                biHeight: -(focused.height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let _ = StretchDIBits(
            dc,
            x,
            y,
            w,
            h,
            0,
            0,
            focused.width as i32,
            focused.height as i32,
            Some(focused.bgra.as_ptr().cast()),
            &bmi,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
        let pen = CreatePen(PS_SOLID, 2, COLORREF(0x0000ff));
        let old_pen = SelectObject(dc, HGDIOBJ(pen.0));
        let old_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
        for r in rectangles(*selection)
            .into_iter()
            .take(*step)
            .chain(candidate.iter().copied())
        {
            if r.width == 0 || r.height == 0 {
                continue;
            }
            let xx = x + (r.x as u64 * w as u64 / focused.width as u64) as i32;
            let yy = y + (r.y as u64 * h as u64 / focused.height as u64) as i32;
            let rr = x + ((r.x + r.width) as u64 * w as u64 / focused.width as u64) as i32;
            let bb = y + ((r.y + r.height) as u64 * h as u64 / focused.height as u64) as i32;
            let _ = Rectangle(dc, xx, yy, rr, bb);
        }
        SelectObject(dc, old_brush);
        SelectObject(dc, old_pen);
        let _ = DeleteObject(HGDIOBJ(pen.0));
    }
    if !win.notice.is_empty() {
        let mut wide: Vec<u16> = win.notice.encode_utf16().collect();
        let top = if matches!(win.mode, Mode::Setup { .. }) {
            272
        } else {
            58
        };
        let mut bounds = RECT {
            left: s(20),
            top: s(top),
            right: client.right - s(20),
            bottom: s(top + 36),
        };
        SetTextColor(dc, theme::MUTED);
        DrawTextW(
            dc,
            &mut wide,
            &mut bounds,
            DT_LEFT | DT_WORDBREAK | DT_NOPREFIX,
        );
    }
    SelectObject(dc, previous);
    let _ = EndPaint(win.hwnd, &ps);
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => {
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            FillRect(HDC(w.0 as _), &r, theme::brush(theme::PAGE));
            return LRESULT(1);
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORBTN => {
            return theme::control_color(HWND(l.0 as _), HDC(w.0 as _));
        }
        WM_DRAWITEM => {
            theme::draw_button(&*(l.0 as *const windows::Win32::UI::Controls::DRAWITEMSTRUCT));
            return LRESULT(1);
        }
        WM_THEMECHANGED | WM_SETTINGCHANGE => {
            theme::dark_frame(hwnd);
        }
        WM_DPICHANGED => {
            let dpi = (w.0 & 0xffff) as u32;
            WIZARD.with(|slot| {
                if let Ok(mut slot) = slot.try_borrow_mut() {
                    if let Some(win) = slot.as_mut() {
                        let (font, title) = super::super::super::fonts(dpi);
                        let _ = DeleteObject(HGDIOBJ(title as _));
                        let old = std::mem::replace(&mut win.font, font);
                        win.dpi = dpi;
                        for (&h, &r) in win.controls.iter().zip(&win.positions) {
                            super::super::super::place_rect(h, dpi, r);
                            SendMessageW(
                                h,
                                WM_SETFONT,
                                Some(WPARAM(font as usize)),
                                Some(LPARAM(0)),
                            );
                        }
                        let _ = DeleteObject(HGDIOBJ(old as _));
                        let r = *(l.0 as *const RECT);
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            r.left,
                            r.top,
                            r.right - r.left,
                            r.bottom - r.top,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                        let _ = RedrawWindow(
                            Some(hwnd),
                            None,
                            None,
                            RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
                        );
                    }
                }
            });
            return LRESULT(0);
        }
        _ => {}
    }
    if msg == WM_CLOSE {
        close(None);
        return LRESULT(0);
    }
    if msg == WM_PAINT {
        let painted = WIZARD.with(|slot| {
            if let Ok(s) = slot.try_borrow() {
                if let Some(win) = s.as_ref() {
                    paint(win);
                    return true;
                }
            }
            false
        });
        if painted {
            return LRESULT(0);
        }
    }
    if msg == WM_TIMER && w.0 == 1 {
        let _ = KillTimer(Some(hwnd), 1);
        WIZARD.with(|slot| {
            let mut s = slot.borrow_mut();
            let Some(win) = s.as_mut() else {
                return;
            };
            let Mode::Capture { job, waiting, .. } = &mut win.mode else {
                return;
            };
            let game = win.game.clone();
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(runtime::capture_calibration(&game));
            });
            *job = Some(rx);
            if SetTimer(Some(hwnd), 2, 100, None) == 0 {
                *job = None;
                *waiting = false;
                win.notice = "Не удалось проверить кадр.".into();
            }
        });
        let _ = InvalidateRect(Some(hwnd), None, true);
        return LRESULT(0);
    }
    if msg == WM_TIMER && w.0 == 2 {
        WIZARD.with(|slot| {
            let mut s = slot.borrow_mut();
            let Some(win) = s.as_mut() else {
                return;
            };
            let Mode::Capture {
                frames,
                waiting,
                job,
                identity,
            } = &mut win.mode
            else {
                return;
            };
            let result = match job.as_ref().map(Receiver::try_recv) {
                Some(Ok(result)) => result,
                Some(Err(TryRecvError::Empty)) => return,
                _ => Err("Не удалось получить кадр.".into()),
            };
            let _ = KillTimer(Some(hwnd), 2);
            *job = None;
            *waiting = false;
            match result {
                Err(e) => win.notice = e,
                Ok(frame) => {
                    win.notice.clear();
                    frames.push(frame);
                    if frames.len() == 4 {
                        let empty_unfocused = frames.pop().unwrap();
                        let empty_focused = frames.pop().unwrap();
                        let unfocused = frames.pop().unwrap();
                        let focused = frames.pop().unwrap();
                        let identity = identity.clone();
                        win.mode = Mode::Select {
                            focused,
                            unfocused,
                            empty_focused,
                            empty_unfocused,
                            identity,
                            selection: Default::default(),
                            step: 0,
                            drag: None,
                            candidate: None,
                        };
                        if let Err(e) = controls_select(win) {
                            win.notice = e;
                        }
                    }
                }
            }
        });
        let _ = InvalidateRect(Some(hwnd), None, true);
        return LRESULT(0);
    }
    if msg == WM_COMMAND {
        // Уведомления EDIT игнорируются до обращения к состоянию мастера.
        if (w.0 >> 16) != 0 || l.0 == 0 {
            return LRESULT(0);
        }
        let id = w.0 & 0xffff;
        let mut finish: Option<Option<String>> = None;
        WIZARD.with(|slot| {
            let mut s = slot.borrow_mut();
            let Some(win) = s.as_mut() else {
                return;
            };
            if id == 2 {
                finish = Some(None);
                return;
            }
            let action: Result<(), String> = (|| {
                match &mut win.mode {
                    Mode::Setup { .. } if id == 1 => {
                        save_fields(win)?;
                        finish = Some(Some("Профиль сохранён.".into()));
                    }
                    Mode::Confirm { uninstall } if id == 1 => {
                        forget_profiles(&win.game, *uninstall)?;
                        finish = Some(Some(if *uninstall {
                            "Модуль и пароли удалены.".into()
                        } else {
                            "Пароль и калибровка удалены.".into()
                        }));
                    }
                    Mode::Capture { waiting, .. } if id == 3 && !*waiting => {
                        if SetTimer(Some(hwnd), 1, 5000, None) == 0 {
                            return Err("Не удалось запустить таймер.".into());
                        }
                        *waiting = true;
                        win.notice.clear();
                    }
                    Mode::Select {
                        focused,
                        unfocused,
                        empty_focused,
                        empty_unfocused,
                        selection,
                        step,
                        candidate,
                        drag,
                        ..
                    } => {
                        match id {
                            3 if *step < 7 => {
                                let r =
                                    candidate.take().ok_or("Сначала выделите область мышью.")?;
                                *rect_mut(selection, *step).unwrap() = r;
                                *step += 1;
                            }
                            3 if *step == 7 => {
                                save_calibration(
                                    &win.game,
                                    focused,
                                    unfocused,
                                    empty_focused,
                                    empty_unfocused,
                                    *selection,
                                )?;
                                finish = Some(Some("Калибровка сохранена.".into()));
                            }
                            4 if *step == 3 || *step == 4 => {
                                *rect_mut(selection, *step).unwrap() = Default::default();
                                *candidate = None;
                                *step += 1;
                            }
                            5 if *step > 0 => {
                                *step -= 1;
                                *candidate = Some(rectangles(*selection)[*step]);
                                *drag = None;
                            }
                            _ => {}
                        }
                        sync_select_controls(win);
                    }
                    _ => {}
                }
                Ok(())
            })();
            if let Err(e) = action {
                win.notice = e;
            } else if finish.is_none() {
                win.notice.clear();
            }
        });
        if let Some(message) = finish {
            close(message);
        } else {
            let _ = InvalidateRect(Some(hwnd), None, true);
        }
        return LRESULT(0);
    }
    if matches!(msg, WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP) {
        WIZARD.with(|slot| {
            let mut s = slot.borrow_mut();
            if let Some(Wizard {
                mode:
                    Mode::Select {
                        focused,
                        step,
                        drag,
                        candidate,
                        ..
                    },
                ..
            }) = s.as_mut()
            {
                if *step >= 7 {
                    return;
                }
                let p = point(hwnd, focused, l);
                match msg {
                    WM_LBUTTONDOWN => {
                        if let Some(p) = p {
                            *drag = Some(p);
                            *candidate = Some(drag_rect(p, p));
                            SetCapture(hwnd);
                        }
                    }
                    WM_MOUSEMOVE => {
                        if let (Some(a), Some(b)) = (*drag, p) {
                            *candidate = Some(drag_rect(a, b));
                        }
                    }
                    WM_LBUTTONUP => {
                        if let (Some(a), Some(b)) = (*drag, p) {
                            *candidate = Some(drag_rect(a, b));
                        }
                        if drag.take().is_some() {
                            let _ = ReleaseCapture();
                        }
                    }
                    _ => {}
                }
            }
        });
        let _ = InvalidateRect(Some(hwnd), None, true);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, w, l)
}
