#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(unsafe_op_in_unsafe_fn)]
#[cfg(windows)]
mod ui {
    mod desktop;
    mod layout;
    mod theme;
    use kikita_wow_addon_manager::{self as core, Row};
    use std::{
        cell::{Cell, RefCell},
        path::PathBuf,
        sync::mpsc::{self, Receiver},
        thread,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
    use windows::{
        Win32::{
            Foundation::*,
            Graphics::Gdi::*,
            System::{Com::*, LibraryLoader::GetModuleHandleW, SystemServices::*},
            UI::{Controls::*, HiDpi::*, Shell::*, WindowsAndMessaging::*},
        },
        core::{BOOL, HSTRING, PCWSTR, w},
    };
    enum Event {
        Rows(Vec<Row>),
        Status(String),
        Done(String),
    }
    fn module_package_needed(row: &Row, voice_ready: bool, login_ready: bool) -> bool {
        ((row.addon.folder == "KikitaWoWVoiceInput" && !voice_ready)
            || (row.addon.folder == "KikitaWoWAdvancedLogin" && !login_ready))
            && row
                .installed
                .as_ref()
                .is_some_and(|v| row.release.as_ref().is_some_and(|r| r.version == *v))
    }
    struct State {
        views: desktop::Views,
        addon_controls: Vec<HWND>,
        logo: HWND,
        heading: HWND,
        subtitle: HWND,
        path: HWND,
        tab: HWND,
        status: HWND,
        action: HWND,
        refresh: HWND,
        browse: HWND,
        footer: HWND,
        scrollbar: HWND,
        dpi: u32,
        width: i32,
        height: i32,
        offset: usize,
        boxes: Vec<HWND>,
        labels: Vec<HWND>,
        chosen: Vec<bool>,
        rows: Vec<Row>,
        rx: Option<Receiver<Event>>,
        busy: bool,
        installing: bool,
        updating: bool,
        game: PathBuf,
    }
    thread_local! {static STATE:RefCell<Option<State>>=const{RefCell::new(None)};}
    thread_local! {static FONTS:Cell<(isize,isize)>=const{Cell::new((0,0))};}
    unsafe fn set(hwnd: HWND, text: &str) {
        let _ = SetWindowTextW(hwnd, &HSTRING::from(text));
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
            Some(LPARAM(1)),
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
            Some(LPARAM(1)),
        );
        for font in [old.0, old.1] {
            if font != 0 {
                let _ = DeleteObject(HGDIOBJ(font as _));
            }
        }
    }
    unsafe fn place(hwnd: HWND, dpi: u32, x: i32, y: i32, width: i32, height: i32) {
        let s = |v| layout::scale(v, dpi);
        let _ = MoveWindow(hwnd, s(x), s(y), s(width.max(1)), s(height.max(1)), false);
    }
    unsafe fn child(
        parent: HWND,
        class: PCWSTR,
        text: &str,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        id: isize,
        style: u32,
    ) -> HWND {
        raw_child(parent, class, text, x, y, width, height, id, style)
    }
    unsafe fn raw_child(
        parent: HWND,
        class: PCWSTR,
        text: &str,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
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
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | style),
            x,
            y,
            width,
            height,
            Some(parent),
            Some(HMENU(id as _)),
            None,
            None,
        )
        .unwrap();
        let font = FONTS.with(|fonts| fonts.get().0);
        SendMessageW(h, WM_SETFONT, Some(WPARAM(font as usize)), Some(LPARAM(1)));
        h
    }
    fn config_path() -> PathBuf {
        std::env::current_exe()
            .unwrap_or_default()
            .with_file_name("KikitaWoWAddonManager.json")
    }
    fn initial() -> PathBuf {
        #[cfg(debug_assertions)]
        if std::env::var_os("KIKITA_UI_SMOKE").is_some() {
            return PathBuf::new();
        }
        if let Ok(text) = std::fs::read_to_string(config_path()) {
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
        let result = (|| -> windows::core::Result<PathBuf> {
            let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            d.SetOptions(d.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
            d.SetTitle(w!("Выберите папку WoW 3.3.5a, где находится Wow.exe"))?;
            d.Show(Some(parent))?;
            let raw = d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = PathBuf::from(raw.to_string().unwrap_or_default());
            CoTaskMemFree(Some(raw.0 as _));
            Ok(path)
        })();
        result.ok()
    }
    unsafe fn render(s: &State) {
        let l = layout::Layout::new(s.width, s.height, s.rows.len());
        let dpi = s.dpi;
        let voice = s.views.is_module();
        let voice_ready = s.views.voice_ready();
        let login_ready = s.views.advanced_ready();
        place(s.logo, dpi, 24, 14, 42, 42);
        place(s.heading, dpi, 78, 12, s.width - 102, 30);
        place(s.subtitle, dpi, 78, 46, s.width - 102, 24);
        s.views.layout(l, dpi);
        place(s.path, dpi, 36, 132, s.width - 236, 30);
        place(s.browse, dpi, s.width - 190, 130, 154, 34);
        place(s.tab, dpi, 36, 172, s.width - 72, 24);
        place(
            s.scrollbar,
            dpi,
            s.width - 52,
            layout::LIST_Y,
            16,
            l.list_height,
        );
        place(s.footer, dpi, 24, l.footer_y, s.width - 48, 26);
        place(s.refresh, dpi, 24, l.footer_y + 32, 220, 36);
        place(s.action, dpi, s.width - 286, l.footer_y + 32, 262, 36);
        place(
            s.status,
            dpi,
            24,
            if voice {
                s.height - 72
            } else {
                l.footer_y + 76
            },
            s.width - 48,
            if voice { 60 } else { 52 },
        );
        let scale = |v| layout::scale(v, dpi);
        theme::panel_bounds(RECT {
            left: scale(24),
            top: scale(120),
            right: scale(s.width - 24),
            bottom: scale(if voice { 380 } else { l.footer_y - 4 }),
        });
        for h in &s.addon_controls {
            let _ = ShowWindow(*h, if voice { SW_HIDE } else { SW_SHOW });
        }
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
        let _ = ShowWindow(
            s.scrollbar,
            if !voice && l.max_offset > 0 {
                SW_SHOW
            } else {
                SW_HIDE
            },
        );
        for (i, row) in s.rows.iter().enumerate() {
            let y = l.row_y(i, s.offset);
            let visible = !voice && y.is_some();
            if let Some(y) = y {
                place(s.boxes[i], dpi, 36, y, l.list_width(), 30);
                place(s.labels[i], dpi, 74, y + 31, l.list_width() - 38, 23);
            }
            let _ = ShowWindow(s.boxes[i], if visible { SW_SHOW } else { SW_HIDE });
            let _ = ShowWindow(s.labels[i], if visible { SW_SHOW } else { SW_HIDE });
            theme::checked(s.boxes[i], s.chosen[i]);
            let needs_module = module_package_needed(row, voice_ready, login_ready);
            let available = row.available() || needs_module;
            let _ = EnableWindow(s.boxes[i], visible && available && !s.busy);
            set(
                s.labels[i],
                &if needs_module && !row.available() {
                    "Игровой аддон установлен · требуется настольный модуль или модель".into()
                } else {
                    row.status()
                },
            );
        }
        for control in [s.refresh, s.browse, s.tab] {
            let _ = EnableWindow(control, !s.busy);
        }
        let selectable = s.rows.iter().enumerate().any(|(i, r)| {
            (r.available() || module_package_needed(r, voice_ready, login_ready)) && s.chosen[i]
        });
        let _ = EnableWindow(s.action, !s.busy && selectable);
        set(s.action, "Установить выбранные");
        if let Ok(parent) = GetParent(s.tab) {
            let _ = RedrawWindow(
                Some(parent),
                None,
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
            );
        }
        s.views.visibility();
    }
    unsafe fn check(s: &mut State) {
        if let Err(error) = core::validate_game(&s.game) {
            set(s.status, &error);
            return;
        }
        let (tx, rx) = mpsc::channel();
        s.rx = Some(rx);
        s.busy = true;
        s.installing = false;
        render(s);
        set(s.status, "Проверяю установленные аддоны и релизы GitHub…");
        let game = s.game.clone();
        thread::spawn(move || {
            let rows = core::check(&game);
            let _ = tx.send(Event::Rows(rows));
        });
    }
    unsafe fn selected(s: &mut State) {
        if s.busy {
            return;
        }
        let ready = s.views.voice_ready();
        let login_ready = s.views.advanced_ready();
        let rows: Vec<_> = s
            .rows
            .iter()
            .enumerate()
            .filter(|(i, r)| {
                (r.available() || module_package_needed(r, ready, login_ready)) && s.chosen[*i]
            })
            .map(|(_, r)| r.clone())
            .collect();
        if rows.is_empty() {
            return;
        }
        if core::game_running() {
            set(
                s.status,
                "Закройте World of Warcraft перед установкой. Проверять версии можно при запущенной игре.",
            );
            return;
        }
        let (tx, rx) = mpsc::channel();
        s.rx = Some(rx);
        s.busy = true;
        s.installing = true;
        render(s);
        let game = s.game.clone();
        thread::spawn(move || {
            let mut results = Vec::new();
            for row in rows {
                let progress = |message| {
                    let _ = tx.send(Event::Status(message));
                };
                let result = (if row.available() {
                    core::install(&game, &row, &progress)
                } else {
                    Ok(())
                })
                .and_then(|_| {
                    if row.addon.folder == "KikitaWoWVoiceInput" {
                        core::modules::root().and_then(|root| {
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
                        })
                    } else if row.addon.folder == "KikitaWoWAdvancedLogin" {
                        core::modules::root().and_then(|root| core::modules::advanced_install(&root).map(|_| ()))
                            .map_err(|e| format!("Игровой аддон установлен, настольный модуль не установлен. Повторите установку: {e}"))
                    } else {
                        Ok(())
                    }
                });
                results.push(match result {
                    Ok(()) => format!("{}: готово", row.addon.name),
                    Err(e) => format!("{}: {e}", row.addon.name),
                });
            }
            let _ = tx.send(Event::Done(results.join("\r\n")));
        });
    }
    fn button_command(w: WPARAM, l: LPARAM) -> Option<usize> {
        if l.0 == 0 || w.0 >> 16 != BN_CLICKED as usize {
            return None;
        }
        match w.0 & 0xffff {
            id @ (11..=13 | 20..=22 | 30..=32 | 40..=43 | 50..=54 | 100..=199) => Some(id),
            _ => None,
        }
    }
    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if msg == WM_COMMAND && l.0 != 0 && (w.0 >> 16) == STN_CLICKED as usize {
            let id = w.0 & 0xffff;
            if (200..300).contains(&id) {
                STATE.with(|cell| {
                    if let Some(s) = cell.borrow().as_ref() {
                        if let Some(row) = s.rows.get(id - 200) {
                            set(s.status, &format!("{}\r\n{}", row.addon.name, row.status()));
                        }
                    }
                });
                return LRESULT(0);
            }
        }
        // WM_SETTEXT on EDIT synchronously re-enters this callback. Ignore
        // non-button notifications BEFORE borrowing state, even unknown IDs.
        let command = if msg == WM_COMMAND {
            match button_command(w, l) {
                Some(id) => Some(id),
                None => return LRESULT(0),
            }
        } else {
            None
        };
        if command == Some(11) {
            let busy = STATE.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .is_some_and(|s| s.busy || s.views.busy() || s.views.voice_active())
            });
            if !busy {
                if let Some(game) = pick(hwnd) {
                    STATE.with(|cell| {
                        if let Some(s) = cell.borrow_mut().as_mut() {
                            s.game = game;
                            set(s.path, &s.game.display().to_string());
                            s.views.set_game(&s.game);
                            let json = serde_json::json!({"game":s.game});
                            let _ = std::fs::write(config_path(), json.to_string());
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
                let mut rect = RECT { left: 0, top: 0, right: layout::scale(layout::MIN_WIDTH, dpi),
                    bottom: layout::scale(layout::MIN_HEIGHT, dpi) };
                let _ = AdjustWindowRectExForDpi(&mut rect, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0), dpi);
                let info = &mut *(l.0 as *mut MINMAXINFO);
                info.ptMinTrackSize.x = rect.right - rect.left;
                info.ptMinTrackSize.y = rect.bottom - rect.top;
                return LRESULT(0);
            },
            WM_SIZE => {
                STATE.with(|cell| {
                    if let Some(s) = cell.borrow_mut().as_mut() {
                        let mut r = RECT::default();
                        let _ = GetClientRect(hwnd, &mut r);
                        s.width = layout::logical(r.right, s.dpi).max(layout::MIN_WIDTH);
                        s.height = layout::logical(r.bottom, s.dpi).max(layout::MIN_HEIGHT);
                        s.offset = s.offset.min(layout::Layout::new(s.width, s.height, s.rows.len()).max_offset);
                        render(s);
                    }
                });
            },
            WM_DPICHANGED => {
                let dpi = (w.0 & 0xffff) as u32;
                let heading = STATE.with(|cell| {
                    let mut state = cell.borrow_mut();
                    state.as_mut().map(|s| { s.dpi = dpi; s.heading })
                });
                if let Some(heading) = heading {
                    change_fonts(hwnd, heading, dpi);
                    let r = *(l.0 as *const RECT);
                    let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right-r.left, r.bottom-r.top,
                        SWP_NOZORDER | SWP_NOACTIVATE);
                }
                return LRESULT(0);
            },
            WM_VSCROLL | WM_MOUSEWHEEL => {
                STATE.with(|cell| {
                    if let Some(s) = cell.borrow_mut().as_mut() {
                        if s.views.is_module() || (msg == WM_VSCROLL && l.0 != s.scrollbar.0 as isize) { return; }
                        let layout = layout::Layout::new(s.width, s.height, s.rows.len());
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
                                    let mut info = SCROLLINFO { cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
                                        fMask: SIF_TRACKPOS, ..Default::default() };
                                    let _ = GetScrollInfo(s.scrollbar, SB_CTL, &mut info);
                                    info.nTrackPos.max(0) as usize
                                },
                                _ => s.offset,
                            }
                        };
                        s.offset = offset.min(layout.max_offset);
                        render(s);
                    }
                });
                return LRESULT(0);
            },
            WM_COMMAND=>STATE.with(|cell|{if let Some(s)=cell.borrow_mut().as_mut() {
                if s.views.handle(command.unwrap(), &s.game) { render(s); return; }
                match command.unwrap() {
                    12 if !s.busy=>check(s),13=>selected(s),
                    id @ 100..=199 if !s.busy=>{
                        let index=id-100;if index<s.chosen.len() { s.chosen[index]=!s.chosen[index];render(s); }
                    },_=>{}
                }
            }}),
            WM_DRAWITEM => {
                theme::draw_button(&*(l.0 as *const DRAWITEMSTRUCT));
                return LRESULT(1);
            },
            WM_ERASEBKGND => {
                theme::background(hwnd, HDC(w.0 as _));
                return LRESULT(1);
            },
            WM_NOTIFY=>{
                let header=&*(l.0 as *const NMHDR);
                if header.code==TCN_SELCHANGE {STATE.with(|cell|{if let Some(s)=cell.borrow_mut().as_mut() {
                    s.updating=SendMessageW(s.tab,TCM_GETCURSEL,None,None).0==1;render(s);
                    let count=s.rows.iter().filter(|r|r.installed.is_some()==s.updating).count();
                    if count==0 {set(s.status,if s.updating{"Аддоны Kikita в этой папке пока не установлены."}else{"Все аддоны каталога уже установлены."});}
                    else if !s.rows.iter().any(|r|r.installed.is_some()==s.updating && r.available()) && !s.busy {set(s.status,if s.updating{"Доступных обновлений нет. Если релиз недоступен, причина указана рядом с аддоном."}else{"Доступные релизы пока не найдены. Причина указана рядом с аддоном."});}
                }});}
            },
            WM_TIMER=>STATE.with(|cell|{if let Some(s)=cell.borrow_mut().as_mut() {
                if s.views.poll() { render(s); }
                if s.views.closed() { let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)); }
                let events:Vec<_>=s.rx.as_ref().map(|rx|rx.try_iter().collect()).unwrap_or_default();
                for event in events {match event {
                    Event::Rows(rows)=>{
                        s.rows=rows;s.busy=false;s.rx=None;
                        for (i,r) in s.rows.iter().enumerate() {if !r.available() && !module_package_needed(r, s.views.voice_ready(), s.views.advanced_ready()){s.chosen[i]=false;}}
                        set(s.status,"Проверка завершена. Отметьте аддоны и нажмите кнопку установки или обновления.");render(s);
                    },
                    Event::Status(message)=>set(s.status,&message),
                    Event::Done(message)=>{s.busy=false;s.rx=None;s.views.refresh_installed();for row in &mut s.rows {row.installed=core::installed(&s.game,&row.addon);}set(s.status,&message);render(s);}
                }}
            }}),
            n if n == WM_APP + 1 => {
                STATE.with(|cell| if let Some(s)=cell.borrow_mut().as_mut() {
                    if !s.busy && !s.views.handle(52,&s.game) {
                        set(s.status,"Advanced Login не установлен. Выберите папку игры и установите аддон.");
                    }
                    render(s);
                });
                return LRESULT(0);
            },
            WM_CLOSE=>{
                let (busy, closed)=STATE.with(|cell|cell.borrow().as_ref().map_or((false,true),|s|(s.installing && s.busy || s.views.module_busy(),s.views.closed())));
                if busy {STATE.with(|cell|if let Some(s)=cell.borrow().as_ref(){set(s.status,"Дождитесь завершения текущей операции.");});}
                else if closed {let _=DestroyWindow(hwnd);}
                else {STATE.with(|cell|if let Some(s)=cell.borrow_mut().as_mut(){s.views.begin_close();render(s);});}
            },
            WM_DESTROY=>{let _=KillTimer(Some(hwnd),1);STATE.with(|cell|*cell.borrow_mut()=None);PostQuitMessage(0);},
            WM_CTLCOLORSTATIC|WM_CTLCOLORBTN=>{
                let control = HWND(l.0 as _);
                if matches!(GetDlgCtrlID(control), 9 | 10) {
                    SetBkMode(HDC(w.0 as _), OPAQUE);
                    SetBkColor(HDC(w.0 as _), theme::INPUT);
                    SetTextColor(HDC(w.0 as _), theme::TEXT);
                    return LRESULT(theme::input_brush().0 as isize);
                }
                SetBkMode(HDC(w.0 as _),TRANSPARENT);
                SetTextColor(HDC(w.0 as _), theme::MUTED);
                return LRESULT(GetStockObject(HOLLOW_BRUSH).0 as isize);
            },
            WM_NCDESTROY=>{
                FONTS.with(|fonts|{let (body,title)=fonts.replace((0,0));for font in [body,title]{if font!=0{let _=DeleteObject(HGDIOBJ(font as _));}}});
                theme::release_brush();
                return DefWindowProcW(hwnd,msg,w,l);
            },
            _=>return DefWindowProcW(hwnd,msg,w,l),
        }
        LRESULT(0)
    }
    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn edit_notification_does_not_reborrow_application_state() {
            STATE.with(|cell| {
                let _updating_path = cell.borrow_mut();
                // WM_SETTEXT on the path edit sends this synchronously while
                // the caller still owns the application state.
                unsafe {
                    proc(
                        HWND::default(),
                        WM_COMMAND,
                        WPARAM(10 | ((EN_CHANGE as usize) << 16)),
                        LPARAM(1),
                    );
                }
            });
        }

        #[test]
        fn only_button_clicks_enter_command_handlers() {
            assert_eq!(button_command(WPARAM(12), LPARAM(1)), Some(12));
            assert_eq!(button_command(WPARAM(100), LPARAM(1)), Some(100));
            assert_eq!(button_command(WPARAM(12), LPARAM(0)), None);
            assert_eq!(button_command(WPARAM(10), LPARAM(1)), None);
            assert_eq!(
                button_command(WPARAM(12 | ((BN_KILLFOCUS as usize) << 16)), LPARAM(1)),
                None
            );
        }

        #[test]
        #[ignore = "Requires explicit interactive Windows UI testing"]
        fn real_edit_update_survives_synchronous_notifications() {
            unsafe {
                let module = HINSTANCE(GetModuleHandleW(None).unwrap().0);
                let name = w!("KikitaManagerEditRegression");
                let class = WNDCLASSW {
                    lpfnWndProc: Some(proc),
                    hInstance: module,
                    lpszClassName: name,
                    ..Default::default()
                };
                RegisterClassW(&class);
                let parent = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    name,
                    w!("test"),
                    WS_OVERLAPPED,
                    0,
                    0,
                    320,
                    100,
                    None,
                    None,
                    Some(module),
                    None,
                )
                .unwrap();
                let edit = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("EDIT"),
                    w!(""),
                    WS_CHILD | WINDOW_STYLE(ES_READONLY as u32),
                    0,
                    0,
                    300,
                    24,
                    Some(parent),
                    Some(HMENU(10 as _)),
                    Some(module),
                    None,
                )
                .unwrap();
                STATE.with(|cell| {
                    let _updating_path = cell.borrow_mut();
                    SetWindowTextW(edit, w!("C:\\Test WoW")).unwrap();
                    assert_eq!(GetWindowTextLengthW(edit), 11);
                });
                DestroyWindow(parent).unwrap();
                UnregisterClassW(name, Some(module)).unwrap();
            }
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
            FONTS.with(|fonts| fonts.set((body, title)));
            let module = HINSTANCE(GetModuleHandleW(None).unwrap().0);
            let class = w!("KikitaWoWAddonsPortable");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: module,
                lpszClassName: class,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hIcon: LoadIconW(Some(module), PCWSTR(1 as _)).unwrap_or_default(),
                hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as _),
                ..Default::default()
            };
            RegisterClassW(&wc);
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                &HSTRING::from(format!("Kikita WoW {} Beta", env!("CARGO_PKG_VERSION"))),
                WS_OVERLAPPEDWINDOW,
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
            let logo = child(
                window,
                w!("STATIC"),
                "",
                24,
                14,
                42,
                42,
                0,
                SS_ICON.0 | SS_REALSIZECONTROL.0,
            );
            let icon = LoadIconW(Some(module), PCWSTR(1 as _)).unwrap_or_default();
            SendMessageW(logo, STM_SETICON, Some(WPARAM(icon.0 as usize)), None);
            let heading = child(window, w!("STATIC"), "Kikita WoW", 24, 20, 550, 26, 0, 0);
            SendMessageW(
                heading,
                WM_SETFONT,
                Some(WPARAM(title as usize)),
                Some(LPARAM(1)),
            );
            let subtitle = child(
                window,
                w!("STATIC"),
                "Аддоны и настольные модули · WoW 3.3.5a",
                24,
                49,
                700,
                22,
                0,
                0,
            );
            let game = initial();
            let path = child(
                window,
                w!("EDIT"),
                &game.display().to_string(),
                24,
                84,
                570,
                26,
                10,
                WS_BORDER.0 | ES_READONLY as u32 | ES_AUTOHSCROLL as u32,
            );
            let browse = child(
                window,
                w!("BUTTON"),
                "Папка игры…",
                606,
                82,
                150,
                30,
                11,
                WS_TABSTOP.0,
            );
            let tab = child(
                window,
                w!("STATIC"),
                "Выберите аддоны",
                36,
                139,
                680,
                26,
                19,
                0,
            );
            let mut boxes = Vec::new();
            let mut labels = Vec::new();
            let rows = core::local_rows(&game);
            for (i, row) in rows.iter().enumerate() {
                boxes.push(child(
                    window,
                    w!("BUTTON"),
                    &row.addon.name,
                    36,
                    211 + i as i32 * 57,
                    708,
                    30,
                    100 + i as isize,
                    WS_TABSTOP.0 | BS_CHECKBOX as u32,
                ));
                labels.push(child(
                    window,
                    w!("STATIC"),
                    "Ожидает проверки",
                    74,
                    242 + i as i32 * 57,
                    650,
                    23,
                    200 + i as isize,
                    SS_NOTIFY.0 | SS_ENDELLIPSIS.0,
                ));
            }
            let footer = child(
                window,
                w!("STATIC"),
                "Voice включает аддон и модель. Нажмите статус для подробностей.",
                24,
                475,
                732,
                42,
                0,
                0,
            );
            let refresh = child(
                window,
                w!("BUTTON"),
                "Проверить обновления",
                24,
                532,
                220,
                32,
                12,
                WS_TABSTOP.0,
            );
            let action = child(
                window,
                w!("BUTTON"),
                "Установить выбранные",
                494,
                532,
                262,
                32,
                13,
                WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32,
            );
            let status = child(
                window,
                w!("EDIT"),
                "Выберите папку игры, чтобы проверить установленные аддоны.",
                24,
                577,
                732,
                90,
                9,
                WS_BORDER.0
                    | WS_VSCROLL.0
                    | ES_READONLY as u32
                    | ES_MULTILINE as u32
                    | ES_AUTOVSCROLL as u32,
            );
            let scrollbar = raw_child(
                window,
                w!("SCROLLBAR"),
                "",
                0,
                0,
                16,
                60,
                18,
                SBS_VERT as u32 | WS_TABSTOP.0,
            );
            let mut views = desktop::Views::new(window, status);
            views.set_game(&game);
            let addon_controls = vec![path, browse, tab, footer, refresh, action];
            let mut client = RECT::default();
            let _ = GetClientRect(window, &mut client);
            let width = layout::logical(client.right, dpi).max(layout::MIN_WIDTH);
            let height = layout::logical(client.bottom, dpi).max(layout::MIN_HEIGHT);
            STATE.with(|cell| {
                *cell.borrow_mut() = Some(State {
                    views,
                    addon_controls,
                    logo,
                    heading,
                    subtitle,
                    path,
                    tab,
                    status,
                    action,
                    refresh,
                    browse,
                    footer,
                    scrollbar,
                    dpi,
                    width,
                    height,
                    offset: 0,
                    boxes,
                    labels,
                    chosen: vec![false; rows.len()],
                    rows,
                    rx: None,
                    busy: false,
                    installing: false,
                    updating: false,
                    game,
                })
            });
            STATE.with(|cell| {
                let mut state = cell.borrow_mut();
                let s = state.as_mut().unwrap();
                render(s);
                if !s.game.as_os_str().is_empty()
                    && !std::env::args_os().any(|a| a == "--launch-game")
                {
                    check(s);
                }
            });
            SetTimer(Some(window), 1, 150, None);
            let _ = ShowWindow(window, SW_SHOW);
            if std::env::args_os().any(|a| a == "--launch-game") {
                let _ = PostMessageW(Some(window), WM_APP + 1, WPARAM(0), LPARAM(0));
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let dialog = desktop::wizard_window().unwrap_or(window);
                if !IsDialogMessageW(dialog, &msg).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            CoUninitialize();
        }
    }
}
fn main() {
    #[cfg(debug_assertions)]
    if std::env::args().any(|a| a == "--ui-smoke")
        || std::env::current_exe().is_ok_and(|p| {
            p.file_stem()
                .is_some_and(|s| s == "KikitaWoWAddonManager-ui-smoke")
        })
    {
        // Изолированные данные для проверки окна без игры и микрофона.
        let root = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join("ui-smoke-data");
        unsafe {
            std::env::set_var("KIKITA_UI_SMOKE", "1");
            std::env::set_var("KIKITA_WOW_VOICE_HOME", root);
        }
    }
    std::panic::set_hook(Box::new(|error| {
        use std::io::Write;
        let path = std::env::current_exe()
            .unwrap_or_default()
            .with_file_name("KikitaWoWAddonManager.log");
        let full = std::fs::metadata(&path).is_ok_and(|m| m.len() > 512 * 1024);
        if let Ok(mut log) = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(!full)
            .truncate(full)
            .open(path)
        {
            let _ = writeln!(
                log,
                "version={} {error}\n{}",
                env!("CARGO_PKG_VERSION"),
                std::backtrace::Backtrace::force_capture()
            );
        }
    }));
    #[cfg(windows)]
    ui::run();
}
