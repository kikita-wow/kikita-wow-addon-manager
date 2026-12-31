mod desktop;
mod status;
mod theme;

use kikita_wow_addon_manager::{self as core, Row, desktop_view as layout};
use layout::{Layout, ProductAction, Rect};
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    thread,
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{Com::*, LibraryLoader::GetModuleHandleW, SystemServices::*},
        UI::{
            Controls::*, HiDpi::*, Input::KeyboardAndMouse::EnableWindow, Shell::*,
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, HSTRING, PCWSTR, w},
};

enum Event {
    Rows(Vec<Row>),
    Status(String),
    Done(String),
}
struct State {
    views: desktop::Views,
    logo: HWND,
    heading: HWND,
    subtitle: HWND,
    path_label: HWND,
    path: HWND,
    browse: HWND,
    list_title: HWND,
    status_title: HWND,
    status_body: HWND,
    journal: HWND,
    action: HWND,
    refresh: HWND,
    scrollbar: HWND,
    dpi: u32,
    width: i32,
    height: i32,
    offset: usize,
    boxes: Vec<HWND>,
    chosen: HashSet<String>,
    rows: Vec<Row>,
    rx: Option<Receiver<Event>>,
    busy: bool,
    installing: bool,
    game: PathBuf,
}
thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static FONTS: Cell<(isize,isize)> = const { Cell::new((0,0)) };
}

unsafe fn set_raw(hwnd: HWND, text: &str) {
    let mut old = vec![0u16; (GetWindowTextLengthW(hwnd) + 1).max(1) as usize];
    let n = GetWindowTextW(hwnd, &mut old) as usize;
    if String::from_utf16_lossy(&old[..n]) != text {
        let _ = SetWindowTextW(hwnd, &HSTRING::from(text));
    }
}
unsafe fn set(hwnd: HWND, text: &str) {
    if !status::update(hwnd, text) {
        set_raw(hwnd, text);
    }
}
unsafe fn place(hwnd: HWND, dpi: u32, x: i32, y: i32, w: i32, h: i32) {
    let s = |v| layout::scale(v, dpi);
    let _ = MoveWindow(hwnd, s(x), s(y), s(w.max(1)), s(h.max(1)), false);
}
unsafe fn place_rect(hwnd: HWND, dpi: u32, r: Rect) {
    place(hwnd, dpi, r.x, r.y, r.w, r.h);
}
unsafe fn fonts(dpi: u32) -> (isize, isize) {
    let mut font = LOGFONTW {
        lfHeight: -layout::scale(15, dpi),
        ..Default::default()
    };
    for (slot, code) in font.lfFaceName.iter_mut().zip("Segoe UI".encode_utf16()) {
        *slot = code;
    }
    let body = CreateFontIndirectW(&font);
    font.lfHeight = -layout::scale(23, dpi);
    font.lfWeight = 700;
    let title = CreateFontIndirectW(&font);
    (body.0 as isize, title.0 as isize)
}
unsafe extern "system" fn child_font(hwnd: HWND, font: LPARAM) -> BOOL {
    SendMessageW(
        hwnd,
        WM_SETFONT,
        Some(WPARAM(font.0 as usize)),
        Some(LPARAM(0)),
    );
    BOOL(1)
}
unsafe fn change_fonts(hwnd: HWND, heading: HWND, dpi: u32) {
    let new = fonts(dpi);
    let old = FONTS.with(|f| f.replace(new));
    let _ = EnumChildWindows(Some(hwnd), Some(child_font), LPARAM(new.0));
    SendMessageW(
        heading,
        WM_SETFONT,
        Some(WPARAM(new.1 as usize)),
        Some(LPARAM(0)),
    );
    for f in [old.0, old.1] {
        if f != 0 {
            let _ = DeleteObject(HGDIOBJ(f as _));
        }
    }
    let _ = InvalidateRect(Some(hwnd), None, true);
}
unsafe fn raw_child(
    parent: HWND,
    class: PCWSTR,
    text: &str,
    x: i32,
    y: i32,
    wid: i32,
    hei: i32,
    id: isize,
    style: u32,
) -> HWND {
    let style = if class.to_string().ok().as_deref() == Some("BUTTON") {
        (style & !0xF) | BS_OWNERDRAW as u32
    } else {
        style
    };
    let h = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        &HSTRING::from(text),
        WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_CLIPSIBLINGS.0 | style),
        x,
        y,
        wid,
        hei,
        Some(parent),
        Some(HMENU(id as _)),
        None,
        None,
    )
    .unwrap();
    let font = FONTS.with(|f| f.get().0);
    SendMessageW(h, WM_SETFONT, Some(WPARAM(font as usize)), Some(LPARAM(0)));
    h
}
unsafe fn panel_label(parent: HWND, text: &str) -> HWND {
    let h = raw_child(parent, w!("STATIC"), text, 0, 0, 1, 1, 0, SS_NOPREFIX.0);
    theme::surface(h, theme::Surface::Panel);
    h
}
unsafe fn config_path() -> PathBuf {
    std::env::current_exe()
        .unwrap_or_default()
        .with_file_name("KikitaWoWAddonManager.json")
}
fn initial() -> PathBuf {
    if let Ok(text) = std::fs::read_to_string(unsafe { config_path() }) {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
            if let Some(path) = json["game"].as_str() {
                if core::validate_game(std::path::Path::new(path)).is_ok() {
                    return path.into();
                }
            }
        }
    }
    if let Some(home) = std::env::var_os("LOCALAPPDATA") {
        if let Ok(text) =
            std::fs::read_to_string(PathBuf::from(home).join("KikitaWoWVoice/config.json"))
        {
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(games) = json["games"].as_array() {
                    for game in games {
                        if let Some(path) = game.as_str() {
                            if core::validate_game(std::path::Path::new(path)).is_ok() {
                                return path.into();
                            }
                        }
                    }
                }
            }
        }
    }
    PathBuf::new()
}
unsafe fn pick(parent: HWND) -> Option<PathBuf> {
    (|| -> windows::core::Result<PathBuf> {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        d.SetOptions(d.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
        d.SetTitle(w!("Выберите папку WoW 3.3.5a, где находится Wow.exe"))?;
        d.Show(Some(parent))?;
        let raw = d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(raw.to_string().unwrap_or_default());
        CoTaskMemFree(Some(raw.0 as _));
        Ok(path)
    })()
    .ok()
}
fn linked(row: &Row) -> bool {
    matches!(
        row.addon.folder.as_str(),
        "KikitaWoWVoiceInput" | "KikitaWoWAdvancedLogin"
    )
}
fn action(row: &Row, views: &desktop::Views) -> ProductAction {
    let ready = match row.addon.folder.as_str() {
        "KikitaWoWVoiceInput" => views.voice_ready(),
        "KikitaWoWAdvancedLogin" => views.advanced_ready(),
        _ => true,
    };
    let host = linked(row)
        .then(|| row.release.as_ref().map(|r| r.version.as_str()))
        .flatten();
    layout::product_action(row, host, ready)
}
fn game_ready(rows: &[Row], folder: &str) -> bool {
    rows.iter()
        .find(|r| r.addon.folder == folder)
        .is_some_and(|r| {
            r.installed
                .as_ref()
                .is_some_and(|v| r.release.as_ref().is_some_and(|rel| rel.version == *v))
        })
}
unsafe fn render(s: &State) {
    let lines = status::lines(s.status_body, s.width - 48);
    let l = Layout::new(
        s.width,
        s.height,
        s.rows.len(),
        s.views.has_nav(),
        lines.len(),
    );
    let dpi = s.dpi;
    let module = s.views.is_module();
    place(s.logo, dpi, 24, 14, 42, 42);
    place(s.heading, dpi, 78, 12, s.width - 102, 30);
    place(s.subtitle, dpi, 78, 46, s.width - 102, 24);
    s.views.layout(l, dpi);
    for (h, r) in [
        (s.path_label, l.path_label()),
        (s.path, l.path()),
        (s.browse, l.browse()),
        (s.list_title, l.list_title()),
    ] {
        place_rect(h, dpi, r);
        let _ = ShowWindow(h, if module { SW_HIDE } else { SW_SHOW });
    }
    place_rect(s.status_title, dpi, l.status_title());
    place_rect(s.status_body, dpi, l.status_text());
    place_rect(s.journal, dpi, l.journal());
    place_rect(s.refresh, dpi, l.action_refresh());
    place_rect(s.action, dpi, l.action_primary());
    for h in [s.refresh, s.action] {
        let _ = ShowWindow(h, if module { SW_HIDE } else { SW_SHOW });
    }
    let scale_rect = |r: Rect| RECT {
        left: layout::scale(r.x, dpi),
        top: layout::scale(r.y, dpi),
        right: layout::scale(r.right(), dpi),
        bottom: layout::scale(r.bottom(), dpi),
    };
    theme::panels(vec![
        scale_rect(if module { l.section_card() } else { l.card }),
        scale_rect(l.status),
    ]);
    let info = SCROLLINFO {
        cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
        fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
        nMin: 0,
        nMax: s.rows.len().saturating_sub(1) as i32,
        nPage: l.page_rows as u32,
        nPos: s.offset.min(l.max_offset) as i32,
        ..Default::default()
    };
    SetScrollInfo(s.scrollbar, SB_CTL, &info, true);
    let scroll = Rect::new(l.card.right() - 26, l.list.y, 16, l.list.h);
    place_rect(s.scrollbar, dpi, scroll);
    let _ = ShowWindow(
        s.scrollbar,
        if !module && l.max_offset > 0 {
            SW_SHOW
        } else {
            SW_HIDE
        },
    );
    let mut selectable = false;
    for (i, (row, &h)) in s.rows.iter().zip(&s.boxes).enumerate() {
        let plan = action(row, &s.views);
        let checked = s.chosen.contains(&row.addon.folder);
        selectable |= checked && plan.actionable();
        theme::role(h, layout::product_role(row, plan, linked(row), checked));
        let r = l.row(i, s.offset);
        if let Some(r) = r {
            place_rect(h, dpi, r);
        }
        let visible = !module && r.is_some();
        let _ = ShowWindow(h, if visible { SW_SHOW } else { SW_HIDE });
        let _ = EnableWindow(h, visible && !s.busy && (plan.actionable() || checked));
        let _ = InvalidateRect(Some(h), None, false);
    }
    let _ = EnableWindow(s.action, !s.busy && selectable);
    for h in [s.refresh, s.browse] {
        let _ = EnableWindow(h, !s.busy && !s.views.busy() && !s.views.voice_active());
    }
    s.views.visibility(
        game_ready(&s.rows, "KikitaWoWVoiceInput"),
        game_ready(&s.rows, "KikitaWoWAdvancedLogin"),
        s.busy,
    );
    status::paint(s.status_body, &lines);
    // Родитель рисует фон только в областях, свободных от дочерних окон.
    if let Ok(parent) = GetParent(s.status_body) {
        let _ = RedrawWindow(
            Some(parent),
            None,
            None,
            RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
        );
    }
}
unsafe fn create_rows(parent: HWND, rows: &[Row]) -> Vec<HWND> {
    rows.iter()
        .map(|r| {
            // Команда определяется по HWND, поэтому число строк не ограничено диапазоном ID.
            let h = raw_child(
                parent,
                w!("BUTTON"),
                &r.addon.name,
                0,
                0,
                1,
                1,
                100,
                WS_TABSTOP.0,
            );
            theme::surface(h, theme::Surface::Panel);
            theme::role(
                h,
                theme::Role::Product {
                    checked: false,
                    detail: String::new(),
                },
            );
            h
        })
        .collect()
}
unsafe fn check(s: &mut State) {
    if let Err(e) = core::validate_game(&s.game) {
        set(s.status_body, &e);
        return;
    }
    let (tx, rx) = mpsc::channel();
    s.rx = Some(rx);
    s.busy = true;
    s.installing = false;
    set(
        s.status_body,
        "Проверяю установленные аддоны и релизы GitHub…",
    );
    render(s);
    let game = s.game.clone();
    thread::spawn(move || {
        let _ = tx.send(Event::Rows(core::check(&game)));
    });
}
unsafe fn install_selected(s: &mut State) {
    if s.busy {
        return;
    }
    let rows: Vec<_> = s
        .rows
        .iter()
        .filter_map(|r| {
            let plan = action(r, &s.views);
            (s.chosen.contains(&r.addon.folder) && plan.actionable()).then(|| (r.clone(), plan))
        })
        .collect();
    if rows.is_empty() {
        return;
    }
    if let Err(e) = core::validate_game(&s.game) {
        set(s.status_body, &e);
        return;
    }
    if core::game_running() {
        set(
            s.status_body,
            "Закройте World of Warcraft перед установкой.",
        );
        return;
    }
    if s.views.voice_active() || s.views.module_busy() {
        set(
            s.status_body,
            "Остановите Voice и завершите настройку входа перед установкой.",
        );
        return;
    }
    let (tx, rx) = mpsc::channel();
    s.rx = Some(rx);
    s.busy = true;
    s.installing = true;
    set(s.status_body, "Начинаю установку выбранных аддонов…");
    render(s);
    let game = s.game.clone();
    thread::spawn(move || {
        let mut results = Vec::new();
        for (row, plan) in rows {
            let progress = |m: String| {
                let _ = tx.send(Event::Status(m));
            };
            let result = (if plan == ProductAction::Repair {
                Ok(())
            } else {
                core::install(&game, &row, &progress)
            })
            .and_then(|_| match row.addon.folder.as_str() {
                "KikitaWoWVoiceInput" => core::modules::root().and_then(|root| {
                    core::modules::install(
                        &root,
                        &core::modules::voice_bundle(),
                        || {
                            kikita_wow_voice_input::speech::install_model(&|done, total| {
                                if total > 0 {
                                    progress(format!(
                                        "Модель Voice: {}%",
                                        done.saturating_mul(100) / total
                                    ));
                                }
                            })
                        },
                        &progress,
                    )
                    .map(|_| ())
                }),
                "KikitaWoWAdvancedLogin" => core::modules::root()
                    .and_then(|root| core::modules::advanced_install(&root).map(|_| ())),
                _ => Ok(()),
            });
            results.push(match result {
                Ok(()) => format!("{}: готово", row.addon.name),
                Err(e) => format!(
                    "{}: {e}. Повторите установку для восстановления.",
                    row.addon.name
                ),
            });
        }
        let _ = tx.send(Event::Done(results.join("\r\n")));
    });
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // Уведомления от EDIT и STATIC могут приходить синхронно во время render.
    let command = if msg == WM_COMMAND {
        if l.0 == 0 || (w.0 >> 16) != BN_CLICKED as usize {
            return LRESULT(0);
        }
        Some((w.0 & 0xffff, HWND(l.0 as _)))
    } else {
        None
    };
    if command.is_some_and(|(id, _)| id == 11) {
        let allowed = STATE.with(|c| {
            c.borrow()
                .as_ref()
                .is_some_and(|s| !s.busy && !s.views.busy() && !s.views.voice_active())
        });
        if allowed {
            if let Some(game) = pick(hwnd) {
                STATE.with(|c| {
                    if let Some(s) = c.borrow_mut().as_mut() {
                        s.game = game;
                        set_raw(s.path, &s.game.display().to_string());
                        s.views.set_game(&s.game);
                        let json = serde_json::json!({"game":s.game});
                        let _ = std::fs::write(config_path(), json.to_string());
                        // Список относится к выбранной папке, даже если сеть недоступна.
                        s.rows = core::local_rows(&s.game);
                        s.offset = 0;
                        s.chosen.clear();
                        s.views.refresh_installed();
                        check(s);
                    }
                });
            }
        }
        return LRESULT(0);
    }
    match msg {
        WM_GETMINMAXINFO => {
            let dpi = GetDpiForWindow(hwnd).max(96);
            let mut r = RECT {
                left: 0,
                top: 0,
                right: layout::scale(layout::MIN_WIDTH, dpi),
                bottom: layout::scale(layout::MIN_HEIGHT, dpi),
            };
            let _ = AdjustWindowRectExForDpi(
                &mut r,
                WS_OVERLAPPEDWINDOW,
                false,
                WINDOW_EX_STYLE(0),
                dpi,
            );
            let info = &mut *(l.0 as *mut MINMAXINFO);
            info.ptMinTrackSize.x = r.right - r.left;
            info.ptMinTrackSize.y = r.bottom - r.top;
            LRESULT(0)
        }
        WM_SIZE => {
            STATE.with(|c| {
                if let Some(s) = c.borrow_mut().as_mut() {
                    let mut r = RECT::default();
                    let _ = GetClientRect(hwnd, &mut r);
                    s.width = layout::logical(r.right, s.dpi).max(layout::MIN_WIDTH);
                    s.height = layout::logical(r.bottom, s.dpi).max(layout::MIN_HEIGHT);
                    let l = Layout::new(
                        s.width,
                        s.height,
                        s.rows.len(),
                        s.views.has_nav(),
                        status::lines(s.status_body, s.width - 48).len(),
                    );
                    s.offset = s.offset.min(l.max_offset);
                    render(s);
                }
            });
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = (w.0 & 0xffff) as u32;
            let heading = STATE.with(|c| {
                c.borrow_mut().as_mut().map(|s| {
                    s.dpi = dpi;
                    s.heading
                })
            });
            if let Some(heading) = heading {
                change_fonts(hwnd, heading, dpi);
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
            }
            LRESULT(0)
        }
        WM_THEMECHANGED | WM_SETTINGCHANGE => {
            theme::dark_frame(hwnd);
            let _ = InvalidateRect(Some(hwnd), None, true);
            DefWindowProcW(hwnd, msg, w, l)
        }
        WM_VSCROLL | WM_MOUSEWHEEL => {
            STATE.with(|c| {
                if let Some(s) = c.borrow_mut().as_mut() {
                    if s.views.is_module() || (msg == WM_VSCROLL && l.0 != s.scrollbar.0 as isize) {
                        return;
                    }
                    let layout = Layout::new(
                        s.width,
                        s.height,
                        s.rows.len(),
                        s.views.has_nav(),
                        status::lines(s.status_body, s.width - 48).len(),
                    );
                    let offset = if msg == WM_MOUSEWHEEL {
                        let delta = ((w.0 >> 16) as u16 as i16) as i32;
                        (s.offset as i32 - delta / WHEEL_DELTA as i32).max(0) as usize
                    } else {
                        match (w.0 & 0xffff) as i32 {
                            n if n == SB_LINEUP.0 => s.offset.saturating_sub(1),
                            n if n == SB_LINEDOWN.0 => s.offset.saturating_add(1),
                            n if n == SB_PAGEUP.0 => s.offset.saturating_sub(layout.page_rows),
                            n if n == SB_PAGEDOWN.0 => s.offset.saturating_add(layout.page_rows),
                            n if n == SB_TOP.0 => 0,
                            n if n == SB_BOTTOM.0 => layout.max_offset,
                            n if n == SB_THUMBTRACK.0 || n == SB_THUMBPOSITION.0 => {
                                let mut info = SCROLLINFO {
                                    cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
                                    fMask: SIF_TRACKPOS,
                                    ..Default::default()
                                };
                                let _ = GetScrollInfo(s.scrollbar, SB_CTL, &mut info);
                                info.nTrackPos.max(0) as usize
                            }
                            _ => s.offset,
                        }
                    };
                    s.offset = offset.min(layout.max_offset);
                    render(s);
                }
            });
            LRESULT(0)
        }
        WM_COMMAND => {
            let Some((id, control)) = command else {
                return LRESULT(0);
            };
            if id == 14 {
                status::open(hwnd);
                return LRESULT(0);
            }
            STATE.with(|c| {
                if let Some(s) = c.borrow_mut().as_mut() {
                    if let Some(i) = s.boxes.iter().position(|h| *h == control) {
                        if !s.busy && action(&s.rows[i], &s.views).actionable() {
                            let key = s.rows[i].addon.folder.clone();
                            if !s.chosen.remove(&key) {
                                s.chosen.insert(key);
                            }
                        } else if !s.busy {
                            s.chosen.remove(&s.rows[i].addon.folder);
                        }
                        render(s);
                        return;
                    }
                    if s.busy {
                        return;
                    }
                    if s.views.handle(id, &s.game) {
                        render(s);
                        return;
                    }
                    match id {
                        12 => check(s),
                        13 => install_selected(s),
                        _ => {}
                    }
                }
            });
            LRESULT(0)
        }
        WM_DRAWITEM => {
            let item = &*(l.0 as *const DRAWITEMSTRUCT);
            if item.CtlID == 15 {
                theme::draw_status(item);
            } else {
                theme::draw_button(item);
            }
            LRESULT(1)
        }
        WM_ERASEBKGND => {
            theme::background(hwnd, HDC(w.0 as _));
            LRESULT(1)
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORBTN => {
            theme::control_color(HWND(l.0 as _), HDC(w.0 as _))
        }
        n if n == WM_APP + 1 => {
            STATE.with(|c| {
                if let Some(s) = c.borrow_mut().as_mut() {
                    if !s.busy && !s.views.handle(52, &s.game) {
                        set(
                            s.status_body,
                            "Advanced Login не установлен. Выберите папку игры и установите аддон.",
                        );
                    }
                    render(s);
                }
            });
            LRESULT(0)
        }
        n if n == WM_APP + 2 => {
            STATE.with(|c| {
                if let Some(s) = c.borrow().as_ref() {
                    render(s);
                }
            });
            LRESULT(0)
        }
        WM_TIMER => {
            STATE.with(|c| {
                if let Some(s) = c.borrow_mut().as_mut() {
                    if s.views.poll() {
                        render(s);
                    }
                    if s.views.closed() {
                        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                    let events: Vec<_> =
                        s.rx.as_ref()
                            .map(|rx| rx.try_iter().collect())
                            .unwrap_or_default();
                    for event in events {
                        match event {
                            Event::Rows(rows) => {
                                if rows
                                    .iter()
                                    .map(|r| &r.addon.folder)
                                    .ne(s.rows.iter().map(|r| &r.addon.folder))
                                {
                                    for h in s.boxes.drain(..) {
                                        theme::forget(h);
                                        let _ = DestroyWindow(h);
                                    }
                                    s.boxes = create_rows(hwnd, &rows);
                                }
                                s.rows = rows;
                                s.busy = false;
                                s.rx = None;
                                let mut message =
                                    "Проверка завершена. Отметьте нужные аддоны.".to_owned();
                                for row in &s.rows {
                                    if let Some(note) =
                                        row.network_note.as_ref().or(row.error.as_ref())
                                    {
                                        message
                                            .push_str(&format!("\r\n{}: {note}", row.addon.name));
                                    }
                                }
                                set(s.status_body, &message);
                                render(s);
                            }
                            Event::Status(m) => set(s.status_body, &m),
                            Event::Done(m) => {
                                s.busy = false;
                                s.rx = None;
                                s.views.refresh_installed();
                                for row in &mut s.rows {
                                    row.installed = core::installed(&s.game, &row.addon);
                                }
                                set(s.status_body, &m);
                                render(s);
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            let (busy, closed) = STATE.with(|c| {
                c.borrow().as_ref().map_or((false, true), |s| {
                    (
                        s.installing && s.busy || s.views.module_busy(),
                        s.views.closed(),
                    )
                })
            });
            if busy {
                STATE.with(|c| {
                    if let Some(s) = c.borrow().as_ref() {
                        set(s.status_body, "Дождитесь завершения текущей операции.");
                    }
                });
            } else if closed {
                let _ = DestroyWindow(hwnd);
            } else {
                STATE.with(|c| {
                    if let Some(s) = c.borrow_mut().as_mut() {
                        s.views.begin_close();
                        render(s);
                    }
                });
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(Some(hwnd), 1);
            STATE.with(|c| *c.borrow_mut() = None);
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            FONTS.with(|f| {
                let (a, b) = f.replace((0, 0));
                for h in [a, b] {
                    if h != 0 {
                        let _ = DeleteObject(HGDIOBJ(h as _));
                    }
                }
            });
            theme::release();
            DefWindowProcW(hwnd, msg, w, l)
        }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}

pub fn run() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            return;
        }
        InitCommonControls();
        let dpi = GetDpiForSystem().max(96);
        let (body, title) = fonts(dpi);
        FONTS.with(|f| f.set((body, title)));
        let module = HINSTANCE(GetModuleHandleW(None).unwrap().0);
        let class = w!("KikitaWoWAddonsPortable");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: module,
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: LoadIconW(Some(module), PCWSTR(1 as _)).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            &HSTRING::from(format!("Kikita WoW {} Beta", env!("CARGO_PKG_VERSION"))),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            layout::scale(800, dpi),
            layout::scale(780, dpi),
            None,
            None,
            Some(module),
            None,
        )
        .unwrap();
        theme::dark_frame(window);
        let logo = raw_child(
            window,
            w!("STATIC"),
            "",
            0,
            0,
            1,
            1,
            0,
            SS_ICON.0 | SS_REALSIZECONTROL.0,
        );
        let icon = LoadIconW(Some(module), PCWSTR(1 as _)).unwrap_or_default();
        SendMessageW(logo, STM_SETICON, Some(WPARAM(icon.0 as usize)), None);
        let heading = raw_child(
            window,
            w!("STATIC"),
            "Kikita WoW",
            0,
            0,
            1,
            1,
            0,
            SS_NOPREFIX.0,
        );
        theme::surface(heading, theme::Surface::Title);
        SendMessageW(
            heading,
            WM_SETFONT,
            Some(WPARAM(title as usize)),
            Some(LPARAM(0)),
        );
        let subtitle = raw_child(
            window,
            w!("STATIC"),
            "Аддоны для WoW 3.3.5a",
            0,
            0,
            1,
            1,
            0,
            SS_NOPREFIX.0,
        );
        let path_label = panel_label(window, "Папка игры");
        let game = initial();
        let path = raw_child(
            window,
            w!("EDIT"),
            &game.display().to_string(),
            0,
            0,
            1,
            1,
            10,
            WS_BORDER.0 | ES_READONLY as u32 | ES_AUTOHSCROLL as u32,
        );
        theme::surface(path, theme::Surface::Input);
        let browse = raw_child(
            window,
            w!("BUTTON"),
            "Выбрать папку…",
            0,
            0,
            1,
            1,
            11,
            WS_TABSTOP.0,
        );
        theme::surface(browse, theme::Surface::Panel);
        let list_title = panel_label(window, "Выберите аддоны");
        let refresh = raw_child(
            window,
            w!("BUTTON"),
            "Проверить обновления",
            0,
            0,
            1,
            1,
            12,
            WS_TABSTOP.0,
        );
        let action = raw_child(
            window,
            w!("BUTTON"),
            "Установить выбранные",
            0,
            0,
            1,
            1,
            13,
            WS_TABSTOP.0,
        );
        theme::role(action, theme::Role::Primary);
        let status_title = panel_label(window, "Состояние");
        let status_body = raw_child(window, w!("STATIC"), "", 0, 0, 1, 1, 15, SS_OWNERDRAW.0);
        theme::surface(status_body, theme::Surface::Panel);
        let journal = raw_child(
            window,
            w!("BUTTON"),
            "Журнал…",
            0,
            0,
            1,
            1,
            14,
            WS_TABSTOP.0,
        );
        theme::surface(journal, theme::Surface::Panel);
        status::attach(
            window,
            status_body,
            "Выберите папку игры, чтобы проверить установленные аддоны.",
        );
        let scrollbar = raw_child(
            window,
            w!("SCROLLBAR"),
            "",
            0,
            0,
            1,
            1,
            18,
            SBS_VERT as u32 | WS_TABSTOP.0,
        );
        let mut views = desktop::Views::new(window, status_body);
        views.set_game(&game);
        let rows = core::local_rows(&game);
        let boxes = create_rows(window, &rows);
        let mut client = RECT::default();
        let _ = GetClientRect(window, &mut client);
        let width = layout::logical(client.right, dpi).max(layout::MIN_WIDTH);
        let height = layout::logical(client.bottom, dpi).max(layout::MIN_HEIGHT);
        STATE.with(|c| {
            *c.borrow_mut() = Some(State {
                views,
                logo,
                heading,
                subtitle,
                path_label,
                path,
                browse,
                list_title,
                status_title,
                status_body,
                journal,
                action,
                refresh,
                scrollbar,
                dpi,
                width,
                height,
                offset: 0,
                boxes,
                chosen: HashSet::new(),
                rows,
                rx: None,
                busy: false,
                installing: false,
                game,
            })
        });
        STATE.with(|c| {
            if let Some(s) = c.borrow_mut().as_mut() {
                render(s);
                if !s.game.as_os_str().is_empty()
                    && !std::env::args_os().any(|a| a == "--launch-game")
                {
                    check(s);
                }
            }
        });
        SetTimer(Some(window), 1, 150, None);
        let _ = ShowWindow(window, SW_SHOW);
        if std::env::args_os().any(|a| a == "--launch-game") {
            let _ = PostMessageW(Some(window), WM_APP + 1, WPARAM(0), LPARAM(0));
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let dialog = desktop::wizard_window()
                .or_else(status::window)
                .unwrap_or(window);
            if !IsDialogMessageW(dialog, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        CoUninitialize();
    }
}
