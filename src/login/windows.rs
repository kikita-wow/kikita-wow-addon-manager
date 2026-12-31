use super::*;
use std::{
    fs,
    mem::size_of,
    os::windows::{fs::MetadataExt, io::AsRawHandle},
    process::Command,
    ptr, thread,
};
use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_NO_MORE_FILES, ERROR_NOT_FOUND, FILETIME, HANDLE, HWND, POINT, RECT,
        },
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, ClientToScreen, CreateCompatibleDC, CreateDIBSection,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, HGDIOBJ, SelectObject,
        },
        Security::Credentials::{
            CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
            CredReadW, CredWriteW,
        },
        Storage::Xps::{PRINT_WINDOW_FLAGS, PW_CLIENTONLY, PrintWindow},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            Threading::{
                GetExitCodeProcess, GetProcessTimes, OpenProcess,
                PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
            },
        },
        UI::{
            Accessibility::{
                CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationValuePattern,
                UIA_EditControlTypeId, UIA_ValuePatternId,
            },
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
                KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
                MOUSEINPUT, SendInput, VK_CONTROL, VK_LBUTTON, VK_LWIN, VK_MBUTTON, VK_MENU,
                VK_RBUTTON, VK_RETURN, VK_RWIN, VK_SHIFT, VK_TAB, VK_XBUTTON1, VK_XBUTTON2,
            },
            WindowsAndMessaging::{
                GA_ROOT, GUITHREADINFO, GetAncestor, GetClientRect, GetCursorPos,
                GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, IsIconic,
                IsWindowVisible, PW_RENDERFULLCONTENT, SetCursorPos, WindowFromPoint,
            },
        },
    },
    core::{BSTR, PCWSTR, PWSTR},
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn not_found(e: &windows::core::Error) -> bool {
    e.code() == ERROR_NOT_FOUND.to_hresult()
}

pub(super) fn save(key: &CredentialKey, password: &[u16]) -> Res<()> {
    let mut target = wide(&key.target());
    let mut username = wide(key.account());
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target.as_mut_ptr()),
        CredentialBlobSize: (password.len() * 2) as u32,
        CredentialBlob: password.as_ptr() as *mut u8,
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: PWSTR(username.as_mut_ptr()),
        ..Default::default()
    };
    unsafe { CredWriteW(&credential, 0) }.map_err(|_| "Windows не сохранила пароль".into())
}
pub(super) fn delete(key: &CredentialKey) -> Res<()> {
    let target = wide(&key.target());
    match unsafe { CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None) } {
        Ok(()) => Ok(()),
        Err(e) if not_found(&e) => Ok(()),
        Err(_) => Err("Windows не удалила сохранённый пароль".into()),
    }
}
pub(super) fn read(key: &CredentialKey) -> Res<Secret> {
    let target = wide(&key.target());
    let mut credential: *mut CREDENTIALW = ptr::null_mut();
    unsafe {
        CredReadW(
            PCWSTR(target.as_ptr()),
            CRED_TYPE_GENERIC,
            Some(0),
            &mut credential,
        )
    }
    .map_err(|e| {
        if not_found(&e) {
            "Пароль для этого профиля не сохранён"
        } else {
            "Windows не прочитала сохранённый пароль"
        }
        .to_string()
    })?;
    if credential.is_null() {
        return Err("Некорректная запись Windows".into());
    }
    // CredReadW allocates one block. Clear its blob before freeing it.
    let result = unsafe {
        let c = &mut *credential;
        let n = c.CredentialBlobSize as usize;
        let result = if c.Type == CRED_TYPE_GENERIC
            && !c.CredentialBlob.is_null()
            && n >= 2
            && n <= 512
            && n % 2 == 0
        {
            let bytes = std::slice::from_raw_parts_mut(c.CredentialBlob, n);
            let mut units = Vec::with_capacity(n / 2);
            for pair in bytes.chunks_exact(2) {
                units.push(u16::from_le_bytes([pair[0], pair[1]]));
            }
            wipe(bytes);
            if units.contains(&0)
                || char::decode_utf16(units.iter().copied())
                    .any(|c| c.is_err() || c.is_ok_and(|c| c.is_control()))
            {
                wipe(&mut units);
                Err("Некорректный сохранённый пароль".into())
            } else {
                Ok(Secret(units))
            }
        } else {
            Err("Некорректная запись Windows".into())
        };
        CredFree(credential.cast());
        result
    };
    result
}

// Every discovered endpoint must agree. Configuration changed after process
// creation is rejected because it may differ from the process's loaded config.
fn endpoint_files(game: &Path) -> Res<Vec<PathBuf>> {
    let mut files = vec![game.join("realmlist.wtf"), game.join("WTF/Config.wtf")];
    let data = game.join("Data");
    for entry in fs::read_dir(data).map_err(|_| "Не удалось проверить папку Data")?
    {
        let entry = entry.map_err(|_| "Не удалось проверить папку Data")?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.len() == 4 && name.bytes().all(|c| c.is_ascii_alphabetic()) {
            files.push(entry.path().join("realmlist.wtf"));
        }
    }
    let mut existing = Vec::new();
    for path in files {
        if path
            .try_exists()
            .map_err(|_| "Не удалось проверить файл realmlist")?
        {
            existing.push(path);
        }
    }
    Ok(existing)
}
fn parse_endpoint(text: &str) -> Res<Vec<String>> {
    let mut values = Vec::new();
    for line in text.lines() {
        let mut words = line.trim_start_matches('﻿').split_whitespace();
        if !words.next().is_some_and(|v| v.eq_ignore_ascii_case("set")) {
            continue;
        }
        if !words
            .next()
            .is_some_and(|v| v.eq_ignore_ascii_case("realmlist"))
        {
            continue;
        }
        let value = words.next().ok_or("Некорректный realmlist")?;
        if words.next().is_some() {
            return Err("Неоднозначный realmlist".into());
        }
        let value = if value.starts_with('"') && value.ends_with('"') && value.len() >= 2 {
            &value[1..value.len() - 1]
        } else {
            value
        };
        values.push(normalize_server(value)?);
    }
    Ok(values)
}
fn verify_endpoint(key: &CredentialKey, created: Option<u64>) -> Res<()> {
    let mut found = false;
    for path in endpoint_files(key.game())? {
        if crate::has_link(&path) {
            return Err("Конфигурация realmlist содержит ссылку".into());
        }
        let meta = fs::metadata(&path).map_err(|_| "Не удалось проверить realmlist")?;
        if !meta.is_file()
            || meta.len() > 64 * 1024
            || created.is_some_and(|t| meta.last_write_time() > t)
        {
            return Err("Конфигурация сервера изменилась после запуска".into());
        }
        let text = fs::read_to_string(&path).map_err(|_| "Не удалось прочитать realmlist")?;
        for value in parse_endpoint(&text)? {
            if value != key.server() {
                return Err("Адрес realmlist не совпадает с профилем".into());
            }
            found = true;
        }
    }
    if !found {
        return Err("Адрес сервера входа не подтверждён в realmlist.wtf".into());
    }
    Ok(())
}
fn process_creation(process: HANDLE) -> Res<u64> {
    let (mut c, mut e, mut k, mut u) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    unsafe { GetProcessTimes(process, &mut c, &mut e, &mut k, &mut u) }
        .map_err(|_| "Не удалось проверить время запуска игры")?;
    Ok(((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64)
}
fn process_path(pid: u32) -> Res<(PathBuf, u64)> {
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        .map_err(|_| "Не удалось проверить процесс игры")?;
    let result = (|| {
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        unsafe {
            QueryFullProcessImageNameW(h, Default::default(), PWSTR(buf.as_mut_ptr()), &mut len)
        }
        .map_err(|_| "Не удалось проверить путь игры")?;
        if len == 0 || len as usize > buf.len() {
            return Err("Некорректный путь игры".into());
        }
        let path = PathBuf::from(
            String::from_utf16(&buf[..len as usize]).map_err(|_| "Некорректный путь игры")?,
        )
        .canonicalize()
        .map_err(|_| "Не удалось проверить путь игры")?;
        Ok((path, process_creation(h)?))
    })();
    unsafe {
        let _ = CloseHandle(h);
    }
    result
}
fn foreground(game: &Path, expected_pid: Option<u32>) -> Res<WindowIdentity> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return Err("Окно игры не активно".into());
        }
        let mut pid = 0;
        let tid = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if tid == 0 || pid == 0 || expected_pid.is_some_and(|p| p != pid) {
            return Err("Активно другое окно".into());
        }
        let (exe, _) = process_path(pid)?;
        let expected = game
            .join("Wow.exe")
            .canonicalize()
            .map_err(|_| "Не найден Wow.exe")?;
        if exe != expected {
            return Err("Активен другой клиент".into());
        }
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        GetGUIThreadInfo(tid, &mut info).map_err(|_| "Не удалось проверить фокус игры")?;
        if info.hwndActive != hwnd
            || info.hwndFocus != hwnd
            || info.hwndCapture.0 != ptr::null_mut()
            || !info.hwndMenuOwner.0.is_null()
            || !info.hwndMoveSize.0.is_null()
            || info.flags.0 & (4 | 8 | 16) != 0
            || GetForegroundWindow() != hwnd
        {
            return Err("Фокус игры изменился или открыто меню".into());
        }
        Ok(WindowIdentity {
            window: hwnd.0 as usize as u64,
            process: pid,
        })
    }
}
fn hwnd(id: WindowIdentity) -> HWND {
    HWND(id.window as usize as *mut _)
}
fn capture_gdi(id: WindowIdentity) -> Res<CalibrationFrame> {
    unsafe {
        let window = hwnd(id);
        let mut rect = RECT::default();
        GetClientRect(window, &mut rect).map_err(|_| "Не удалось определить размер окна")?;
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        if w < 100 || h < 100 || (w as u64) * (h as u64) > MAX_PIXELS as u64 {
            return Err("Недопустимый размер окна игры".into());
        }
        let dpi = GetDpiForWindow(window);
        if !(48..=768).contains(&dpi) {
            return Err("Не удалось определить масштаб окна".into());
        }
        let bmi = BITMAPINFO {
            bmiHeader: windows::Win32::Graphics::Gdi::BITMAPINFOHEADER {
                biSize: size_of::<windows::Win32::Graphics::Gdi::BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = CreateCompatibleDC(None);
        if dc.0.is_null() {
            return Err("Не удалось создать буфер окна".into());
        }
        let mut bits: *mut core::ffi::c_void = ptr::null_mut();
        let bitmap = match CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(b) => b,
            Err(_) => {
                let _ = DeleteDC(dc);
                return Err("Не удалось создать изображение окна".into());
            }
        };
        if bits.is_null() {
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(dc);
            return Err("Пустой буфер окна".into());
        }
        let previous = SelectObject(dc, HGDIOBJ(bitmap.0));
        let n = w as usize * h as usize * 4;
        ptr::write_bytes(bits, 0, n);
        let printed = PrintWindow(
            window,
            dc,
            PRINT_WINDOW_FLAGS(PW_CLIENTONLY.0 | PW_RENDERFULLCONTENT),
        )
        .as_bool();
        let mut bgra = Vec::new();
        if printed {
            bgra.extend_from_slice(std::slice::from_raw_parts(bits.cast::<u8>(), n));
        }
        ptr::write_bytes(bits, 0, n);
        let _ = SelectObject(dc, previous);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(dc);
        if !printed {
            return Err("Клиент не предоставил изображение окна".into());
        }
        Ok(CalibrationFrame {
            width: w as u32,
            height: h as u32,
            dpi,
            bgra,
            window: id.window,
            process: id.process,
        })
    }
}

/// Prefer compositor frames for Direct3D clients. GDI is retained for clients
/// without Windows Graphics Capture support and must pass the same visual checks.
enum Capture {
    Window(super::capture_wgc::Source),
    Gdi(WindowIdentity),
}
impl Capture {
    fn new(id: WindowIdentity) -> Res<Self> {
        match super::capture_wgc::Source::new(id) {
            Ok(source) => Ok(Self::Window(source)),
            Err(super::capture_wgc::InitError::Unavailable) => Ok(Self::Gdi(id)),
            Err(super::capture_wgc::InitError::Failed(error)) => Err(error),
        }
    }
    fn frame(&self) -> Res<CalibrationFrame> {
        match self {
            Self::Window(source) => source.capture(),
            Self::Gdi(id) => capture_gdi_bounded(*id),
        }
    }
}
// PrintWindow is synchronous. Permit at most one outstanding call and never
// let a hung client hold the login worker indefinitely.
fn capture_gdi_bounded(id: WindowIdentity) -> Res<CalibrationFrame> {
    static ACTIVE: AtomicBool = AtomicBool::new(false);
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            ACTIVE.store(false, Ordering::Release);
        }
    }
    if ACTIVE.swap(true, Ordering::AcqRel) {
        return Err("Предыдущий захват окна ещё не завершён".into());
    }
    let guard = Guard;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("kikita-window-capture".into())
        .spawn(move || {
            let _guard = guard;
            let mut pid = 0;
            let window = hwnd(id);
            let valid = unsafe {
                GetForegroundWindow() == window
                    && GetWindowThreadProcessId(window, Some(&mut pid)) != 0
                    && pid == id.process
            };
            let result = if valid {
                capture_gdi(id)
            } else {
                Err("Фокус игры изменился".into())
            };
            let _ = tx.send(result);
        })
        .map_err(|_| "Не удалось запустить захват окна")?;
    rx.recv_timeout(Duration::from_millis(2000))
        .map_err(|_| "Клиент не ответил на запрос захвата")?
}
pub(super) fn capture_calibration(game: &Path) -> Res<CalibrationFrame> {
    let id = foreground(game, None)?;
    let frame = Capture::new(id)?.frame()?;
    if foreground(game, Some(id.process))? != id {
        return Err("Окно изменилось при калибровке".into());
    }
    Ok(frame)
}
pub(super) fn launch(key: &CredentialKey) -> Res<LaunchSession> {
    check_game_processes(None)?;
    verify_endpoint(key, None)?;
    let child = Command::new(key.game().join("Wow.exe"))
        .current_dir(key.game())
        .spawn()
        .map_err(|_| "Не удалось запустить игру")?;
    Ok(LaunchSession {
        child,
        key_digest: key.target(),
        attempted: AtomicBool::new(false),
    })
}

/// Multiple clients make the meaning of a selected account ambiguous.
fn check_game_processes(expected: Option<u32>) -> Res<()> {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
            .map_err(|_| "Не удалось проверить запущенные клиенты")?;
        let result = (|| {
            let mut entry = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            Process32FirstW(snapshot, &mut entry)
                .map_err(|_| "Не удалось прочитать список процессов")?;
            let mut count = 0;
            loop {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|c| *c == 0)
                    .unwrap_or(entry.szExeFile.len());
                if String::from_utf16_lossy(&entry.szExeFile[..end]).eq_ignore_ascii_case("Wow.exe")
                {
                    count += 1;
                    if expected != Some(entry.th32ProcessID) || count > 1 {
                        return Err("Закройте другие клиенты WoW перед входом".into());
                    }
                }
                match Process32NextW(snapshot, &mut entry) {
                    Ok(()) => {}
                    Err(e) if e.code() == ERROR_NO_MORE_FILES.to_hresult() => break,
                    Err(_) => return Err("Не удалось проверить список процессов".into()),
                }
            }
            if expected.is_some() && count != 1 {
                return Err("Сессия игры не подтверждена".into());
            }
            Ok(())
        })();
        let _ = CloseHandle(snapshot);
        result
    }
}

struct Com;
impl Com {
    fn new() -> Option<Self> {
        if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok() {
            Some(Self)
        } else {
            None
        }
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}
unsafe fn password_pattern(id: WindowIdentity, field: Rect) -> Option<IUIAutomationValuePattern> {
    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let element = unsafe { automation.GetFocusedElement() }.ok()?;
    if unsafe { element.CurrentProcessId() }.ok()? != id.process as i32
        || !unsafe { element.CurrentIsPassword() }.ok()?.as_bool()
        || !unsafe { element.CurrentHasKeyboardFocus() }.ok()?.as_bool()
        || unsafe { element.CurrentIsOffscreen() }.ok()?.as_bool()
    {
        return None;
    }
    let bounds = unsafe { element.CurrentBoundingRectangle() }.ok()?;
    let mut top = POINT {
        x: field.x as i32,
        y: field.y as i32,
    };
    let mut bottom = POINT {
        x: (field.x + field.width) as i32,
        y: (field.y + field.height) as i32,
    };
    if !unsafe { ClientToScreen(hwnd(id), &mut top) }.as_bool()
        || !unsafe { ClientToScreen(hwnd(id), &mut bottom) }.as_bool()
        || bounds.left < top.x
        || bounds.top < top.y
        || bounds.right > bottom.x
        || bounds.bottom > bottom.y
        || bounds.right - bounds.left < 4
        || bounds.bottom - bounds.top < 4
    {
        return None;
    }
    let pattern: IUIAutomationValuePattern =
        unsafe { element.GetCurrentPatternAs(UIA_ValuePatternId) }.ok()?;
    if unsafe { pattern.CurrentIsReadOnly() }.ok()?.as_bool() {
        return None;
    }
    Some(pattern)
}
fn no_modifiers() -> bool {
    [
        VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, VK_TAB, VK_RETURN,
    ]
    .iter()
    .all(|k| unsafe { GetAsyncKeyState(k.0 as i32) } >= 0)
}
fn key_input(
    scan: u16,
    flags: windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS,
    vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY,
) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}
fn send_unicode(units: &[u16]) -> Res<()> {
    let mut events = Vec::with_capacity(units.len() * 2);
    for &unit in units {
        events.push(key_input(unit, KEYEVENTF_UNICODE, Default::default()));
        events.push(key_input(
            unit,
            KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
            Default::default(),
        ));
    }
    let count = unsafe { SendInput(&events, size_of::<INPUT>() as i32) };
    let expected = events.len();
    wipe(&mut events);
    if count as usize != expected {
        return Err("Ввод прерван Windows. Повтор отключён".into());
    }
    Ok(())
}
fn mouse_buttons_up() -> bool {
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
        .iter()
        .all(|k| unsafe { GetAsyncKeyState(k.0 as i32) } >= 0)
}
fn mouse_event(flags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

pub(super) struct WindowsAdapter<'a> {
    key: &'a CredentialKey,
    profile: &'a LoginProfile,
    session: &'a LaunchSession,
    capture: Option<(WindowIdentity, Capture)>,
}
impl<'a> WindowsAdapter<'a> {
    pub(super) fn new(
        key: &'a CredentialKey,
        profile: &'a LoginProfile,
        session: &'a LaunchSession,
    ) -> Self {
        Self {
            key,
            profile,
            session,
            capture: None,
        }
    }
    fn capture(&mut self, id: WindowIdentity) -> Res<CalibrationFrame> {
        if self.capture.as_ref().is_some_and(|(old, _)| *old != id) {
            return Err("Окно игры изменилось".into());
        }
        if self.capture.is_none() {
            self.capture = Some((id, Capture::new(id)?));
        }
        let (_, source) = self.capture.as_ref().ok_or("Захват окна недоступен")?;
        source.frame()
    }
    fn pid(&self) -> u32 {
        self.session.child.id()
    }
    fn check_alive(&self) -> Res<u64> {
        let h = HANDLE(self.session.child.as_raw_handle());
        let mut code = 0;
        unsafe { GetExitCodeProcess(h, &mut code) }
            .map_err(|_| "Не удалось проверить сессию игры")?;
        if code != 259 {
            return Err("Игра закрылась".into());
        }
        process_creation(h)
    }
    fn check(&self, id: WindowIdentity) -> Res<()> {
        let created = self.check_alive()?;
        check_game_processes(Some(self.pid()))?;
        if foreground(self.key.game(), Some(self.pid()))? != id {
            return Err("Фокус игры изменился".into());
        }
        verify_endpoint(self.key, Some(created))?;
        if !no_modifiers() {
            return Err("Нажата клавиша управления. Ввод остановлен".into());
        }
        self.check_points(id)
    }
    fn last_check(&self, id: WindowIdentity, allowed: &impl Fn() -> bool) -> Res<()> {
        if !allowed() {
            return Err("Вход отменён".into());
        }
        unsafe {
            let window = hwnd(id);
            let mut pid = 0;
            let mut rect = RECT::default();
            if GetForegroundWindow() != window
                || GetWindowThreadProcessId(window, Some(&mut pid)) == 0
                || pid != id.process
                || GetClientRect(window, &mut rect).is_err()
                || rect.right - rect.left != self.profile.width as i32
                || rect.bottom - rect.top != self.profile.height as i32
                || GetDpiForWindow(window) != self.profile.dpi
                || !no_modifiers()
                || GetForegroundWindow() != window
            {
                return Err("Окно или фокус изменились. Ввод остановлен".into());
            }
        }
        Ok(())
    }
    // Endpoint/process checks may perform I/O. Capture again afterwards so a
    // different in-game screen cannot inherit an earlier authorization.
    fn final_visual(
        &mut self,
        id: WindowIdentity,
        blank: bool,
        addressed: bool,
        allowed: &impl Fn() -> bool,
    ) -> Res<()> {
        self.last_check(id, allowed)?;
        let mut previous = self.capture(id)?;
        self.last_check(id, allowed)?;
        if !(if blank {
            self.profile.matches(&previous)
        } else {
            self.profile.matches_after_fill(&previous)
        }) || self.profile.blank(&previous) != blank
        {
            return Err("Экран входа или поле пароля изменились".into());
        }
        if addressed {
            let _com = Com::new().ok_or("Адресное поле изменилось")?;
            if unsafe { password_pattern(id, self.profile.password) }.is_none() {
                return Err("Адресное поле изменилось".into());
            }
            return self.last_check(id, allowed);
        }
        if self
            .profile
            .focus_hash
            .as_ref()
            .is_some_and(|h| rect_hash(&previous, self.profile.focus, None) == *h)
            || (blank
                && self.profile.caret_mask.is_some()
                && rect_hash(&previous, self.profile.password, None)
                    == self.profile.focused_blank_hash)
        {
            return self.last_check(id, allowed);
        }
        if blank && self.profile.caret_mask.is_some() {
            for _ in 0..4 {
                thread::sleep(Duration::from_millis(350));
                self.last_check(id, allowed)?;
                let next = self.capture(id)?;
                if !self.profile.matches(&next) || !self.profile.blank(&next) {
                    return Err("Поле пароля изменилось".into());
                }
                if rect_hash(&next, self.profile.password, None) == self.profile.focused_blank_hash
                {
                    return self.last_check(id, allowed);
                }
            }
        }
        if !blank && self.profile.caret_mask.is_some() {
            for _ in 0..4 {
                thread::sleep(Duration::from_millis(350));
                self.last_check(id, allowed)?;
                let next = self.capture(id)?;
                if !self.profile.matches_after_fill(&next) || self.profile.blank(&next) {
                    return Err("Поле пароля изменилось".into());
                }
                if focus_evidence(self.profile, &previous, &next) {
                    return self.last_check(id, allowed);
                }
                previous = next;
            }
        }
        Err("Фокус поля пароля не подтверждён".into())
    }
    fn check_points(&self, id: WindowIdentity) -> Res<()> {
        unsafe {
            for r in self
                .profile
                .regions
                .iter()
                .copied()
                .chain(Some(self.profile.password))
                .filter(|r| !r.empty())
            {
                // Reject another HWND covering any important part of the game.
                for (x, y) in [
                    (r.x, r.y),
                    (r.x + r.width / 2, r.y + r.height / 2),
                    (r.x + r.width - 1, r.y + r.height - 1),
                ] {
                    let mut pt = POINT {
                        x: x as i32,
                        y: y as i32,
                    };
                    if !ClientToScreen(hwnd(id), &mut pt).as_bool() {
                        return Err("Не удалось проверить положение окна".into());
                    }
                    let at = WindowFromPoint(pt);
                    if at.0.is_null() || GetAncestor(at, GA_ROOT) != hwnd(id) {
                        return Err("Поверх окна входа находится другое окно".into());
                    }
                }
            }
        }
        Ok(())
    }
    fn field_rect(&self, field: FocusTarget) -> Rect {
        match field {
            FocusTarget::Account => self.profile.regions[2],
            _ => self.profile.password,
        }
    }
    fn focus_screen(
        &mut self,
        id: WindowIdentity,
        field: FocusTarget,
        allowed: &impl Fn() -> bool,
    ) -> Res<()> {
        self.check(id)?;
        self.last_check(id, allowed)?;
        let frame = self.capture(id)?;
        self.last_check(id, allowed)?;
        let valid = match field {
            FocusTarget::Account => self.profile.account_is_empty(&frame),
            FocusTarget::Password => {
                self.profile.matches(&frame) || self.profile.matches_filled_account_focused(&frame)
            }
            FocusTarget::PasswordAfterAccount => {
                self.profile.matches_account_independent(&frame)
                    && !self.profile.account_is_empty(&frame)
            }
        };
        if !valid || !self.profile.blank(&frame) {
            return Err("Экран входа изменился. Ввод остановлен".into());
        }
        Ok(())
    }
    fn point_for(&self, id: WindowIdentity, field: FocusTarget) -> Res<POINT> {
        let r = self.field_rect(field);
        let mut p = POINT {
            x: (r.x + r.width / 2) as i32,
            y: (r.y + r.height / 2) as i32,
        };
        if !unsafe { ClientToScreen(hwnd(id), &mut p) }.as_bool() {
            return Err("Не удалось проверить поле".into());
        }
        Ok(p)
    }
    fn addressed_field(
        &self,
        id: WindowIdentity,
        field: FocusTarget,
        point: POINT,
    ) -> Option<IUIAutomationElement> {
        unsafe {
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let element = automation.ElementFromPoint(point).ok()?;
            if element.CurrentProcessId().ok()? != id.process as i32
                || element.CurrentControlType().ok()? != UIA_EditControlTypeId
                || element.CurrentIsPassword().ok()?.as_bool() != (field != FocusTarget::Account)
                || element.CurrentIsOffscreen().ok()?.as_bool()
                || !element.CurrentIsEnabled().ok()?.as_bool()
            {
                return None;
            }
            let bounds = element.CurrentBoundingRectangle().ok()?;
            let r = self.field_rect(field);
            let mut top = POINT {
                x: r.x as i32,
                y: r.y as i32,
            };
            let mut bottom = POINT {
                x: (r.x + r.width) as i32,
                y: (r.y + r.height) as i32,
            };
            if !ClientToScreen(hwnd(id), &mut top).as_bool()
                || !ClientToScreen(hwnd(id), &mut bottom).as_bool()
                || bounds.left < top.x
                || bounds.top < top.y
                || bounds.right > bottom.x
                || bounds.bottom > bottom.y
                || bounds.right - bounds.left < 4
                || bounds.bottom - bounds.top < 4
            {
                return None;
            }
            Some(element)
        }
    }
    fn point_is_game(&self, id: WindowIdentity, point: POINT) -> bool {
        unsafe {
            let at = WindowFromPoint(point);
            !at.0.is_null() && GetAncestor(at, GA_ROOT) == hwnd(id)
        }
    }
    pub(super) fn wait_ready(
        &mut self,
        allowed: &impl Fn() -> bool,
        auto_login: bool,
    ) -> Res<bool> {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut seen_game = false;
        let mut waiting_for_account = false;
        while !cancelled(allowed, deadline) {
            self.check_alive()?;
            check_game_processes(Some(self.pid()))?;
            match foreground(self.key.game(), Some(self.pid())) {
                Ok(id) => {
                    seen_game = true;
                    let frame = self.capture(id)?;
                    if cancelled(allowed, deadline) {
                        return Ok(false);
                    }
                    if self.profile.matches(&frame)
                        || self.profile.matches_filled_account_focused(&frame)
                    {
                        return Ok(true);
                    }
                    if self.profile.account_is_empty(&frame) {
                        if auto_login {
                            return Ok(true);
                        }
                        waiting_for_account = true;
                    } else if waiting_for_account
                        && self.profile.matches_account_independent(&frame)
                        && self.profile.blank(&frame)
                    {
                        // Remember-only never types an account. Wait for the
                        // user to finish entering the exact calibrated name.
                    } else
                    // Once the login screen is recognizable, mismatched account
                    // or endpoint must abort rather than waiting for a different account.
                    if valid_frame(&frame)
                        && frame.width == self.profile.width
                        && frame.height == self.profile.height
                        && frame.dpi == self.profile.dpi
                        && self.profile.regions[..2]
                            .iter()
                            .zip(&self.profile.hashes[..2])
                            .all(|(r, h)| rect_hash(&frame, *r, None) == *h)
                    {
                        return Err("Экран входа изменился. Проверьте аккаунт и сервер".into());
                    }
                }
                Err(_) if seen_game => return Err("Игра потеряла фокус. Вход остановлен".into()),
                Err(_) => {}
            }
            thread::sleep(Duration::from_millis(500));
        }
        if !allowed() {
            Ok(false)
        } else {
            Err("Экран входа не подтверждён за отведённое время".into())
        }
    }
}
impl Adapter for WindowsAdapter<'_> {
    fn observe(&mut self) -> Res<Observation> {
        let created = self.check_alive()?;
        verify_endpoint(self.key, Some(created))?;
        let id = foreground(self.key.game(), Some(self.pid()))?;
        self.check_points(id)?;
        let frame = self.capture(id)?;
        self.check(id)?;
        Ok(Observation {
            frame,
            identity: id,
        })
    }
    fn wait(&mut self, duration: Duration) {
        thread::sleep(duration);
    }
    fn addressed_password(&mut self, id: WindowIdentity) -> bool {
        let Some(_com) = Com::new() else {
            return false;
        };
        (unsafe { password_pattern(id, self.profile.password).is_some() }) && self.check(id).is_ok()
    }
    fn focus_field(
        &mut self,
        id: WindowIdentity,
        field: FocusTarget,
        allowed: &impl Fn() -> bool,
    ) -> Res<()> {
        self.focus_screen(id, field, allowed)?;
        let point = self.point_for(id, field)?;
        if !self.point_is_game(id, point) || !mouse_buttons_up() {
            return Err("Поле перекрыто или нажата кнопка мыши".into());
        }
        if let Some(_com) = Com::new() {
            if let Some(element) = self.addressed_field(id, field, point) {
                self.focus_screen(id, field, allowed)?;
                self.last_check(id, allowed)?;
                return unsafe { element.SetFocus() }
                    .map_err(|_| "Не удалось установить фокус поля".into());
            }
        }
        let mut old = POINT::default();
        unsafe { GetCursorPos(&mut old) }.map_err(|_| "Не удалось проверить указатель")?;
        self.last_check(id, allowed)?;
        if !mouse_buttons_up() {
            return Err("Нажата кнопка мыши".into());
        }
        unsafe { SetCursorPos(point.x, point.y) }
            .map_err(|_| "Не удалось переместить указатель")?;
        let result = (|| {
            self.focus_screen(id, field, allowed)?;
            self.last_check(id, allowed)?;
            let mut current = POINT::default();
            unsafe { GetCursorPos(&mut current) }.map_err(|_| "Не удалось проверить указатель")?;
            let target = self.point_for(id, field)?;
            if current.x != point.x
                || current.y != point.y
                || target.x != point.x
                || target.y != point.y
                || !self.point_is_game(id, point)
                || !mouse_buttons_up()
                || unsafe { GetForegroundWindow() } != hwnd(id)
            {
                return Err("Указатель или окно изменились".into());
            }
            let events = [
                mouse_event(MOUSEEVENTF_LEFTDOWN),
                mouse_event(MOUSEEVENTF_LEFTUP),
            ];
            if unsafe { SendInput(&events, size_of::<INPUT>() as i32) } != 2 {
                return Err("Щелчок прерван. Повтор отключён".into());
            }
            Ok(())
        })();
        // Never move the pointer if the user moved it or another window became active.
        thread::sleep(Duration::from_millis(100));
        unsafe {
            let mut current = POINT::default();
            if GetCursorPos(&mut current).is_ok()
                && current.x == point.x
                && current.y == point.y
                && GetForegroundWindow() == hwnd(id)
                && mouse_buttons_up()
            {
                let _ = SetCursorPos(old.x, old.y);
            }
        }
        result
    }
    fn fill_account(
        &mut self,
        id: WindowIdentity,
        account: &[u16],
        allowed: &impl Fn() -> bool,
    ) -> Res<()> {
        self.check(id)?;
        for _ in 0..5 {
            self.last_check(id, allowed)?;
            let frame = self.capture(id)?;
            if self.profile.empty_account_state(&frame, true) {
                drop(frame);
                self.last_check(id, allowed)?;
                return send_unicode(account);
            }
            if !self.profile.empty_account_state(&frame, false) {
                return Err("Фокус пустого имени изменился".into());
            }
            drop(frame);
            thread::sleep(Duration::from_millis(350));
        }
        Err("Фокус пустого имени не подтверждён".into())
    }
    fn fill(
        &mut self,
        id: WindowIdentity,
        secret: &[u16],
        addressed: bool,
        allowed: &impl Fn() -> bool,
    ) -> Res<()> {
        self.check(id)?;
        if addressed {
            let _com = Com::new().ok_or("Не удалось проверить адресное поле")?;
            let pattern = unsafe { password_pattern(id, self.profile.password) }
                .ok_or("Адресное поле изменилось")?;
            let bstr = BSTR::from_wide(secret);
            let check = self
                .check(id)
                .and_then(|_| self.final_visual(id, true, true, allowed));
            let result = if check.is_ok() {
                unsafe { pattern.SetValue(&bstr) }
                    .map_err(|_| "Windows не заполнила адресное поле".into())
            } else {
                check
            };
            unsafe {
                for i in 0..bstr.len() {
                    ptr::write_volatile((bstr.as_ptr() as *mut u16).add(i), 0);
                }
            }
            compiler_fence(Ordering::SeqCst);
            return result;
        }
        let mut events = Vec::with_capacity(secret.len() * 2);
        for &unit in secret {
            events.push(key_input(unit, KEYEVENTF_UNICODE, Default::default()));
            events.push(key_input(
                unit,
                KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                Default::default(),
            ));
        }
        let check = self.final_visual(id, true, false, allowed);
        let count = if check.is_ok() {
            unsafe { SendInput(&events, size_of::<INPUT>() as i32) }
        } else {
            0
        };
        let expected = events.len();
        wipe(&mut events);
        check?;
        if count as usize != expected {
            return Err("Ввод прерван Windows. Повтор отключён".into());
        }
        Ok(())
    }
    fn submit(&mut self, id: WindowIdentity, allowed: &impl Fn() -> bool) -> Res<()> {
        self.check(id)?;
        let addressed = self.addressed_password(id);
        self.final_visual(id, false, addressed, allowed)?;
        let events = [
            key_input(0, Default::default(), VK_RETURN),
            key_input(0, KEYEVENTF_KEYUP, VK_RETURN),
        ];
        self.last_check(id, allowed)?;
        if unsafe { SendInput(&events, size_of::<INPUT>() as i32) } != 2 {
            return Err("Отправка входа прервана. Повтор отключён".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn realmlist_parser_is_strict() {
        assert_eq!(
            parse_endpoint("set realmlist \"login.example.org\"\nSET other \"x\"").unwrap(),
            vec!["login.example.org"]
        );
        assert!(parse_endpoint("set realmlist \"a b\"").is_err());
        assert!(parse_endpoint("set realmlist").is_err());
        assert!(parse_endpoint("set realmlist a b").is_err());
    }
}
