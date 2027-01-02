//! Всё, что зависит от ОС: местное время, системная тема, скругление и тень окна.

use slint::winit_030::{WinitWindowAccessor, winit};

use crate::model::autostart::{Autostart, Startup};

pub mod tray;

/// Секунды от начала суток по местному времени.
#[cfg(windows)]
pub fn local_seconds() -> u32 {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let mut t: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: функция только заполняет переданную структуру.
    unsafe { GetLocalTime(&mut t) };
    u32::from(t.wHour) * 3600 + u32::from(t.wMinute) * 60 + u32::from(t.wSecond)
}

#[cfg(unix)]
pub fn local_seconds() -> u32 {
    // SAFETY: localtime_r пишет только в переданную структуру.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut t: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut t);
        (t.tm_hour * 3600 + t.tm_min * 60 + t.tm_sec) as u32
    }
}

/// Тема приложений до появления окна, чтобы первый кадр был в нужных цветах.
pub fn system_light() -> bool {
    #[cfg(windows)]
    return personalize_flag("AppsUseLightTheme");
    #[cfg(not(windows))]
    false
}

/// Тема панели задач: может отличаться от темы приложений. `None` — система не сообщает.
pub fn panel_light() -> Option<bool> {
    #[cfg(windows)]
    return Some(personalize_flag("SystemUsesLightTheme"));
    #[cfg(not(windows))]
    None
}

/// Тень и скругления Windows 11; возвращает тему окна, если ОС её сообщает.
pub fn decorate(window: &slint::Window) -> Option<bool> {
    window
        .with_winit_window(|w| {
            #[cfg(windows)]
            {
                use winit::platform::windows::{CornerPreference, WindowExtWindows};
                w.set_undecorated_shadow(true);
                w.set_corner_preference(CornerPreference::Round);
            }
            w.theme().map(|t| t == winit::window::Theme::Light)
        })
        .flatten()
}

/// Метка языка интерфейса системы (не формата дат): `ru-RU`, `uk-UA`.
#[cfg(windows)]
pub fn ui_language() -> String {
    use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
    let (mut count, mut len) = (0u32, 256u32);
    let mut buffer = [0u16; 256];
    // SAFETY: буфер и его длина переданы вместе.
    let ok = unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, buffer.as_mut_ptr(), &mut len)
    };
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(0);
    if ok == 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buffer[..end])
    }
}

#[cfg(not(windows))]
pub fn ui_language() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}

#[cfg(windows)]
const PERSONALIZE: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[cfg(windows)]
fn personalize_flag(name: &str) -> bool {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let (key, name) = (wide(PERSONALIZE), wide(name));
    let mut value = 0u32;
    let mut size = 4u32;
    // SAFETY: буфер и его размер соответствуют REG_DWORD.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            std::ptr::from_mut(&mut value).cast(),
            &mut size,
        )
    };
    status == 0 && value != 0
}

/// Вызывает `changed` при смене темы приложений или панели задач. Поток спит в ожидании.
#[cfg(windows)]
pub fn watch_theme(changed: impl Fn() + Send + 'static) {
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_NOTIFY, REG_NOTIFY_CHANGE_LAST_SET, RegNotifyChangeKeyValue,
        RegOpenKeyExW,
    };
    let spawned = std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(move || {
            let path = wide(PERSONALIZE);
            let mut key = std::ptr::null_mut();
            // SAFETY: путь заканчивается нулём, ключ живёт до конца процесса.
            if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_NOTIFY, &mut key) }
                != 0
            {
                return;
            }
            // SAFETY: синхронное ожидание изменения открытого ключа.
            while unsafe {
                RegNotifyChangeKeyValue(key, 0, REG_NOTIFY_CHANGE_LAST_SET, std::ptr::null_mut(), 0)
            } == 0
            {
                changed();
            }
        });
    drop(spawned);
}

#[cfg(not(windows))]
pub fn watch_theme(_changed: impl Fn() + Send + 'static) {}

/* ---------- Одна копия программы на папку настроек ---------- */

/// Держит замок, пока программа жива.
pub struct Instance {
    _lock: std::fs::File,
    closing: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(windows)]
    event: usize,
    /// Первая копия подтверждает, что окно действительно показано.
    ack: usize,
}

/// Почему копия не стала главной по ошибке.
#[derive(Debug)]
pub enum Taken {
    /// Папка настроек недоступна.
    NoAccess(String),
    /// Первая копия не отвечает или открыта у другого пользователя.
    Hung,
}

/// Сколько вторая копия ждёт закрывающуюся первую: та доводит замену файлов.
#[cfg(all(windows, not(test)))]
const CLOSING: std::time::Duration = std::time::Duration::from_secs(30);
#[cfg(all(windows, test))]
const CLOSING: std::time::Duration = std::time::Duration::from_secs(3);

/// Окно показано: можно отпустить вторую копию.
pub fn acknowledge(ack: usize) {
    #[cfg(windows)]
    if ack != 0 {
        // SAFETY: событие живёт до конца процесса.
        unsafe { windows_sys::Win32::System::Threading::SetEvent(ack as _) };
    }
    #[cfg(not(windows))]
    let _ = ack;
}

#[cfg(windows)]
fn show_event_name(dir: &std::path::Path) -> Vec<u16> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    std::fs::canonicalize(dir)
        .unwrap_or_else(|_| dir.to_path_buf())
        .to_string_lossy()
        .to_lowercase()
        .hash(&mut hash);
    wide(&format!("Local\\KikitaWoWManager-{:016x}", hash.finish()))
}

impl Instance {
    /// `None` — программа уже открыта: она показала своё окно.
    pub fn acquire(dir: &std::path::Path) -> Result<Option<Instance>, Taken> {
        let fail = |e: std::io::Error| Taken::NoAccess(e.to_string());
        std::fs::create_dir_all(dir).map_err(fail)?;
        let lock = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("instance.lock"))
            .map_err(fail)?;
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Threading::{
                CreateEventW, SetEvent, WaitForSingleObject,
            };
            use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
            let name = show_event_name(dir);
            // SAFETY: имя заканчивается нулём; событие с авто-сбросом живёт до конца процесса.
            let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) };
            let mut ack_name = name[..name.len() - 1].to_vec();
            ack_name.extend(wide("-ack"));
            // SAFETY: то же, что выше.
            let ack = unsafe { CreateEventW(std::ptr::null(), 0, 0, ack_name.as_ptr()) };
            let start = std::time::Instant::now();
            while lock.try_lock().is_err() {
                // SAFETY: право вывести окно на передний план передаётся открытой копии.
                unsafe {
                    AllowSetForegroundWindow(ASFW_ANY);
                    SetEvent(event);
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
                /* подтверждение — окно показано; нет — первая копия закрывается или зависла */
                // SAFETY: проверка своего события без ожидания.
                if unsafe { WaitForSingleObject(ack, 0) } == 0 {
                    return Ok(None);
                }
                if start.elapsed() > CLOSING {
                    return Err(Taken::Hung);
                }
            }
            /* просьбы, оставшиеся от прежних попыток, к этой копии не относятся */
            // SAFETY: свои события без ожидания.
            unsafe {
                WaitForSingleObject(event, 0);
                WaitForSingleObject(ack, 0);
            }
            Ok(Some(Instance {
                _lock: lock,
                closing: Default::default(),
                event: event as usize,
                ack: ack as usize,
            }))
        }
        #[cfg(not(windows))]
        Ok(lock.try_lock().ok().map(|()| Instance {
            _lock: lock,
            closing: Default::default(),
            ack: 0,
        }))
    }

    /// Вызывает `show`, когда запускают вторую копию.
    #[cfg(windows)]
    pub fn on_show(&self, show: impl Fn(usize) + Send + 'static) {
        use std::sync::atomic::Ordering;
        use windows_sys::Win32::System::Threading::{INFINITE, SetEvent, WaitForSingleObject};
        let (event, closing, ack) = (self.event, self.closing.clone(), self.ack);
        let spawned = std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(move || {
                // SAFETY: ожидание своего события, дескриптор не закрывается.
                while unsafe { WaitForSingleObject(event as _, INFINITE) } == 0 {
                    if closing.load(Ordering::SeqCst) {
                        /* просьба остаётся без ответа: вторая копия дождётся замка */
                        // SAFETY: то же событие.
                        unsafe { SetEvent(event as _) };
                        return;
                    }
                    show(ack);
                }
            });
        drop(spawned);
    }

    #[cfg(not(windows))]
    pub fn on_show(&self, _show: impl Fn(usize) + Send + 'static) {
        let _ = self.ack;
    }

    /// Окна больше нет: новую копию не отправлять к нему. Замок держится до конца работы.
    pub fn closing(&self) {
        self.closing
            .store(true, std::sync::atomic::Ordering::SeqCst);
        #[cfg(windows)]
        // SAFETY: будит поток `on_show`; дескриптор не закрывается.
        unsafe {
            windows_sys::Win32::System::Threading::SetEvent(self.event as _)
        };
    }
}

/* ---------- Запуск вместе с Windows ---------- */

/// Запись в `Run` текущего пользователя.
#[cfg(windows)]
pub struct Registry {
    pub exe: std::path::PathBuf,
}

#[cfg(windows)]
const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
#[cfg(windows)]
const ENTRY: &str = "KikitaWoWAddonManager";

#[cfg(windows)]
impl Startup for Registry {
    fn read(&self) -> Autostart {
        use windows_sys::Win32::System::Registry::{
            HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW,
        };
        let (key, name) = (wide(RUN), wide(ENTRY));
        let mut value = [0u16; 1024];
        let mut size = std::mem::size_of_val(&value) as u32;
        // SAFETY: буфер и его размер в байтах переданы вместе.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                value.as_mut_ptr().cast(),
                &mut size,
            )
        };
        let end = value.iter().position(|&c| c == 0).unwrap_or(0);
        let text = (status == 0).then(|| String::from_utf16_lossy(&value[..end]));
        Autostart::parse(text.as_deref())
    }

    fn write(&self, value: Autostart) -> std::io::Result<()> {
        use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
        use windows_sys::Win32::System::Registry::{
            HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW,
        };
        let (key, name) = (wide(RUN), wide(ENTRY));
        // SAFETY: строки заканчиваются нулём, размер значения в байтах.
        let status = unsafe {
            if value.on {
                let data = wide(&value.command(&self.exe));
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    name.as_ptr(),
                    REG_SZ,
                    data.as_ptr().cast(),
                    (data.len() * 2) as u32,
                )
            } else {
                RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr())
            }
        };
        match status {
            0 => Ok(()),
            ERROR_FILE_NOT_FOUND if !value.on => Ok(()),
            code => Err(std::io::Error::from_raw_os_error(code as i32)),
        }
    }
}

/// Запуск игры: с её рабочей папкой и правами программы (обычного пользователя).
pub fn start_game(exe: &std::path::Path, dir: &std::path::Path) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    Command::new(exe)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

/// Название системы для сообщения об ошибке: только версия и разрядность.
#[cfg(windows)]
pub fn system_name() -> String {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let key = wide("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
    let name = wide("CurrentBuildNumber");
    let mut value = [0u16; 16];
    let mut size = 32u32;
    // SAFETY: буфер и его размер в байтах переданы вместе.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut size,
        )
    };
    let end = value.iter().position(|&c| c == 0).unwrap_or(0);
    let build: u32 = match status {
        0 => String::from_utf16_lossy(&value[..end]).parse().unwrap_or(0),
        _ => 0,
    };
    let arch = std::env::consts::ARCH;
    match build {
        0 => format!("Windows, {arch}"),
        /* с этой сборки начинается Windows 11 */
        22000.. => format!("Windows 11 ({build}), {arch}"),
        _ => format!("Windows 10 ({build}), {arch}"),
    }
}

#[cfg(not(windows))]
pub fn system_name() -> String {
    format!("{}, {}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Открывает адрес в браузере без оболочки. Адрес проверяет вызывающий.
#[cfg(windows)]
pub fn open_url(url: &str) -> bool {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let (verb, url) = (wide("open"), wide(url));
    // SAFETY: строки заканчиваются нулём, остальные параметры пустые.
    let code = with_com(|| unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            url.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    });
    code as usize > 32
}

#[cfg(not(windows))]
pub fn open_url(url: &str) -> bool {
    std::process::Command::new("xdg-open")
        .arg(url)
        .spawn()
        .is_ok()
}

/// Системное окно выбора папки; `None` — отменено.
#[cfg(windows)]
pub fn browse_folder() -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::{
        BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, SHBrowseForFolderW,
        SHGetPathFromIDListW,
    };
    // SAFETY: COM инициализируется и освобождается в этом же потоке.
    let com = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
    let mut name = [0u16; 260];
    let info = BROWSEINFOW {
        pszDisplayName: name.as_mut_ptr(),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        // SAFETY: нулевая структура — значения по умолчанию.
        ..unsafe { std::mem::zeroed() }
    };
    let mut path = [0u16; 260];
    // SAFETY: буферы имеют требуемую длину MAX_PATH, список освобождается.
    let chosen = unsafe {
        let list = SHBrowseForFolderW(&info);
        let ok = !list.is_null() && SHGetPathFromIDListW(list, path.as_mut_ptr()) != 0;
        CoTaskMemFree(list.cast());
        if com >= 0 {
            CoUninitialize();
        }
        ok
    };
    let end = path.iter().position(|&c| c == 0)?;
    chosen.then(|| std::ffi::OsString::from_wide(&path[..end]).into())
}

#[cfg(not(windows))]
pub fn browse_folder() -> Option<std::path::PathBuf> {
    None
}

/// Сообщение без окна программы.
#[cfg(windows)]
pub fn message_box(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let (title, text) = (wide(title), wide(text));
    // SAFETY: строки заканчиваются нулём.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        )
    };
}

#[cfg(not(windows))]
pub fn message_box(_title: &str, _text: &str) {}

/* ---------- Ярлыки ---------- */

/// Вызывает `work` с открытым COM в этом потоке.
#[cfg(windows)]
fn with_com<T>(work: impl FnOnce() -> T) -> T {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    // SAFETY: парный CoUninitialize вызывается в этом же потоке.
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let result = work();
    if com {
        // SAFETY: CoInitializeEx выше был успешным.
        unsafe { CoUninitialize() };
    }
    result
}

/// Куда ведут ярлыки; `None` — не прочитан.
#[cfg(windows)]
pub fn link_targets(links: &[std::path::PathBuf]) -> Vec<Option<std::path::PathBuf>> {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{HSTRING, Interface};
    let one = |link: &std::path::PathBuf| {
        // SAFETY: COM открыт; буфер передаётся срезом известной длины.
        unsafe {
            let shell: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            let file: IPersistFile = shell.cast().ok()?;
            file.Load(&HSTRING::from(link.as_os_str()), STGM_READ)
                .ok()?;
            let mut buf = [0u16; 1024];
            shell.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
            let end = buf.iter().position(|&c| c == 0)?;
            (end > 0).then(|| std::ffi::OsString::from_wide(&buf[..end]).into())
        }
    };
    with_com(|| links.iter().map(one).collect())
}

#[cfg(not(windows))]
pub fn link_targets(links: &[std::path::PathBuf]) -> Vec<Option<std::path::PathBuf>> {
    links.iter().map(|_| None).collect()
}

/// Ярлык для проверок удаления.
#[cfg(all(test, windows))]
pub fn write_link(link: &std::path::Path, target: &std::path::Path) -> Result<(), String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{HSTRING, Interface};
    let write = || -> windows::core::Result<()> {
        // SAFETY: COM открыт; строки живут до конца вызовов.
        unsafe {
            let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            shell.SetPath(&HSTRING::from(target.as_os_str()))?;
            shell
                .cast::<IPersistFile>()?
                .Save(&HSTRING::from(link.as_os_str()), true)
        }
    };
    with_com(write).map_err(|e| e.to_string())
}

/// Рабочий стол и меню «Пуск»: свои и общие.
#[cfg(windows)]
pub fn shortcut_dirs() -> Vec<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_PublicDesktop,
        KF_FLAG_DEFAULT, SHGetKnownFolderPath,
    };
    [
        &FOLDERID_Desktop,
        &FOLDERID_PublicDesktop,
        &FOLDERID_Programs,
        &FOLDERID_CommonPrograms,
    ]
    .into_iter()
    .filter_map(|id| {
        // SAFETY: строку выделяет система, освобождаем её CoTaskMemFree.
        unsafe {
            let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
            let path = std::ffi::OsString::from_wide(raw.as_wide()).into();
            CoTaskMemFree(Some(raw.0 as _));
            Some(path)
        }
    })
    .collect()
}

#[cfg(not(windows))]
pub fn shortcut_dirs() -> Vec<std::path::PathBuf> {
    Vec::new()
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    #[test]
    fn second_copy_shows_the_window_or_waits_for_the_closing_one() {
        let dir = std::env::temp_dir().join(format!("kikita-instance-{}", std::process::id()));
        let first = Instance::acquire(&dir).unwrap().unwrap();
        let (tx, shown) = channel();
        first.on_show(move |ack| {
            acknowledge(ack);
            let _ = tx.send(());
        });
        assert!(Instance::acquire(&dir).unwrap().is_none());
        shown.recv_timeout(Duration::from_secs(5)).unwrap();
        first.closing();
        let end = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(700));
            drop(first);
        });
        assert!(Instance::acquire(&dir).unwrap().is_some());
        end.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_silent_first_copy_is_reported() {
        let dir = std::env::temp_dir().join(format!("kikita-hung-{}", std::process::id()));
        let first = Instance::acquire(&dir).unwrap().unwrap();
        /* просьбу принимают, но окно не показывают */
        first.on_show(|_| {});
        assert!(matches!(Instance::acquire(&dir), Err(Taken::Hung)));
        drop(first);
        /* вместо папки файл: доступа нет */
        let file = dir.join("file");
        std::fs::write(&file, "").unwrap();
        assert!(matches!(
            Instance::acquire(&file.join("data")),
            Err(Taken::NoAccess(_))
        ));
        let _ = std::fs::remove_dir_all(dir);
    }
}
