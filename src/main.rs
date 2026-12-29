#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(unsafe_op_in_unsafe_fn)]
#[cfg(windows)]
mod ui {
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
            System::{Com::*, LibraryLoader::GetModuleHandleW},
            UI::{Controls::*, Shell::*, WindowsAndMessaging::*},
        },
        core::{HSTRING, PCWSTR, w},
    };
    enum Event {
        Rows(Vec<Row>),
        Status(String),
        Done(String),
    }
    struct State {
        path: HWND,
        tab: HWND,
        status: HWND,
        action: HWND,
        refresh: HWND,
        browse: HWND,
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
        let mut position = 0;
        for (i, row) in s.rows.iter().enumerate() {
            let visible = row.installed.is_some() == s.updating;
            if visible {
                let _ = MoveWindow(s.boxes[i], 44, 181 + position * 64, 680, 25, false);
                let _ = MoveWindow(s.labels[i], 66, 208 + position * 64, 664, 31, false);
                position += 1;
            }
            let _ = ShowWindow(s.boxes[i], if visible { SW_SHOW } else { SW_HIDE });
            let _ = ShowWindow(s.labels[i], if visible { SW_SHOW } else { SW_HIDE });
            SendMessageW(
                s.boxes[i],
                BM_SETCHECK,
                Some(WPARAM(if s.chosen[i] {
                    BST_CHECKED.0
                } else {
                    BST_UNCHECKED.0
                } as usize)),
                None,
            );
            let _ = EnableWindow(s.boxes[i], visible && row.available() && !s.busy);
            set(s.labels[i], &row.status());
        }
        for control in [s.refresh, s.browse, s.tab] {
            let _ = EnableWindow(control, !s.busy);
        }
        let selectable = s
            .rows
            .iter()
            .enumerate()
            .any(|(i, r)| r.installed.is_some() == s.updating && r.available() && s.chosen[i]);
        let _ = EnableWindow(s.action, !s.busy && selectable);
        set(
            s.action,
            if s.updating {
                "Обновить выбранные"
            } else {
                "Установить выбранные"
            },
        );
        if let Ok(parent) = GetParent(s.tab) {
            let _ = RedrawWindow(
                Some(parent),
                None,
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
            );
        }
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
        let rows: Vec<_> = s
            .rows
            .iter()
            .enumerate()
            .filter(|(i, r)| r.installed.is_some() == s.updating && r.available() && s.chosen[*i])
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
                let result = core::install(&game, &row, |message| {
                    let _ = tx.send(Event::Status(message));
                });
                results.push(match result {
                    Ok(()) => format!("{}: готово", row.addon.name),
                    Err(e) => format!("{}: {e}", row.addon.name),
                });
            }
            let _ = tx.send(Event::Done(results.join("\r\n")));
        });
    }
    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if msg == WM_COMMAND && w.0 & 0xffff == 11 {
            let busy = STATE.with(|cell| cell.borrow().as_ref().is_some_and(|s| s.busy));
            if !busy {
                if let Some(game) = pick(hwnd) {
                    STATE.with(|cell| {
                        if let Some(s) = cell.borrow_mut().as_mut() {
                            s.game = game;
                            set(s.path, &s.game.display().to_string());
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
            WM_COMMAND=>STATE.with(|cell|{if let Some(s)=cell.borrow_mut().as_mut() {
                match w.0&0xffff {
                    12 if !s.busy=>check(s),13=>selected(s),
                    id @ 100..=103 if !s.busy && w.0>>16==0=>{
                        let index=id-100;s.chosen[index]=!s.chosen[index];render(s);
                    },_=>{}
                }
            }}),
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
                let events:Vec<_>=s.rx.as_ref().map(|rx|rx.try_iter().collect()).unwrap_or_default();
                for event in events {match event {
                    Event::Rows(rows)=>{
                        s.rows=rows;s.busy=false;s.rx=None;
                        for (i,r) in s.rows.iter().enumerate() {if !r.available(){s.chosen[i]=false;}}
                        set(s.status,"Проверка завершена. Отметьте аддоны и нажмите кнопку установки или обновления.");render(s);
                    },
                    Event::Status(message)=>set(s.status,&message),
                    Event::Done(message)=>{s.busy=false;s.rx=None;for row in &mut s.rows {row.installed=core::installed(&s.game,&row.addon);}set(s.status,&message);render(s);}
                }}
            }}),
            WM_CLOSE=>{
                let busy=STATE.with(|cell|cell.borrow().as_ref().is_some_and(|s|s.installing && s.busy));
                if busy {STATE.with(|cell|if let Some(s)=cell.borrow().as_ref(){set(s.status,"Дождитесь завершения текущей операции.");});}
                else {let _=DestroyWindow(hwnd);}
            },
            WM_DESTROY=>{let _=KillTimer(Some(hwnd),1);STATE.with(|cell|*cell.borrow_mut()=None);PostQuitMessage(0);},
            WM_CTLCOLORSTATIC|WM_CTLCOLORBTN=>{
                SetBkMode(HDC(w.0 as _),TRANSPARENT);
                return LRESULT(GetStockObject(WHITE_BRUSH).0 as isize);
            },
            WM_NCDESTROY=>{
                FONTS.with(|fonts|{let (body,title)=fonts.replace((0,0));for font in [body,title]{if font!=0{let _=DeleteObject(HGDIOBJ(font as _));}}});
                return DefWindowProcW(hwnd,msg,w,l);
            },
            _=>return DefWindowProcW(hwnd,msg,w,l),
        }
        LRESULT(0)
    }
    pub fn run() {
        unsafe {
            if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
                return;
            }
            InitCommonControls();
            let mut font = LOGFONTW {
                lfHeight: -15,
                ..Default::default()
            };
            for (slot, code) in font.lfFaceName.iter_mut().zip("Segoe UI".encode_utf16()) {
                *slot = code;
            }
            let body = CreateFontIndirectW(&font);
            font.lfHeight = -21;
            font.lfWeight = 700;
            let title = CreateFontIndirectW(&font);
            FONTS.with(|fonts| fonts.set((body.0 as isize, title.0 as isize)));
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
                w!("Kikita WoW Addon Manager"),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                800,
                720,
                None,
                None,
                Some(module),
                None,
            )
            .unwrap();
            let heading = child(
                window,
                w!("STATIC"),
                "Kikita WoW Addon Manager",
                24,
                20,
                550,
                26,
                0,
                0,
            );
            SendMessageW(
                heading,
                WM_SETFONT,
                Some(WPARAM(title.0 as usize)),
                Some(LPARAM(1)),
            );
            child(
                window,
                w!("STATIC"),
                "Портативный установщик и обновление аддонов · WoW 3.3.5a",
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
                w!("SysTabControl32"),
                "",
                24,
                134,
                732,
                326,
                20,
                WS_TABSTOP.0,
            );
            for (index, title) in ["Установить", "Обновить"].iter().enumerate() {
                let mut wide: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
                let item = TCITEMW {
                    mask: TCIF_TEXT,
                    pszText: windows::core::PWSTR(wide.as_mut_ptr()),
                    ..Default::default()
                };
                SendMessageW(
                    tab,
                    TCM_INSERTITEMW,
                    Some(WPARAM(index)),
                    Some(LPARAM(&item as *const _ as isize)),
                );
            }
            let mut boxes = Vec::new();
            let mut labels = Vec::new();
            let rows = core::local_rows(&game);
            for (i, row) in rows.iter().enumerate() {
                boxes.push(child(
                    window,
                    w!("BUTTON"),
                    &row.addon.name,
                    44,
                    181 + i as i32 * 64,
                    680,
                    25,
                    100 + i as isize,
                    WS_TABSTOP.0 | BS_CHECKBOX as u32,
                ));
                labels.push(child(
                    window,
                    w!("STATIC"),
                    "Ожидает проверки",
                    66,
                    208 + i as i32 * 64,
                    664,
                    31,
                    0,
                    0,
                ));
            }
            child(
                window,
                w!("STATIC"),
                "Выберите нужные аддоны. Voice Input установит также программу распознавания.\r\nНастройки персонажей сохраняются. Новые версии проверяются на GitHub.",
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
                w!("STATIC"),
                "Выберите папку игры, чтобы проверить установленные аддоны.",
                24,
                577,
                732,
                90,
                0,
                0,
            );
            STATE.with(|cell| {
                *cell.borrow_mut() = Some(State {
                    path,
                    tab,
                    status,
                    action,
                    refresh,
                    browse,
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
                if !s.game.as_os_str().is_empty() {
                    check(s);
                }
            });
            SetTimer(Some(window), 1, 150, None);
            let _ = ShowWindow(window, SW_SHOW);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if !IsDialogMessageW(window, &msg).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            CoUninitialize();
        }
    }
}
fn main() {
    #[cfg(windows)]
    ui::run();
}
