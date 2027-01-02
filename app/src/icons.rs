//! Значок запущенного окна: светлый знак для тёмной панели задач, тёмный — для светлой.
//! Растровые размеры готовит `build.rs` из логотипа.

include!(concat!(env!("OUT_DIR"), "/icons.rs"));

#[cfg(windows)]
mod imp {
    use std::cell::Cell;

    use slint::winit_030::{WinitWindowAccessor, winit};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateIcon, DestroyIcon, HICON, ICON_BIG, ICON_SMALL, SM_CXSMICON, SendMessageW, WM_SETICON,
    };
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    thread_local! {
        /// Созданные нами значки (малый, большой): старые освобождаются при замене.
        static OWNED: Cell<[HICON; 2]> = const { Cell::new([std::ptr::null_mut(); 2]) };
        /// Окно, на котором значок уже стоит.
        static APPLIED: Cell<isize> = const { Cell::new(0) };
    }

    fn hwnd(w: &winit::window::Window) -> Option<isize> {
        match w.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(win) => Some(win.hwnd.get()),
            _ => None,
        }
    }

    /// Окно создано (или пересоздано), а значок на нём ещё не стоит.
    pub fn pending(window: &slint::Window) -> bool {
        window
            .with_winit_window(|w| hwnd(w).is_some_and(|h| h != APPLIED.get()))
            .unwrap_or(false)
    }

    fn create(images: &[(u32, &[u8])], wanted: i32) -> HICON {
        let Some(&(size, rgba)) = images
            .iter()
            .find(|i| i.0 as i32 >= wanted)
            .or_else(|| images.last())
        else {
            return std::ptr::null_mut();
        };
        let mut bgra = rgba.to_vec();
        bgra.as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|p| p.swap(0, 2));
        /* маска не нужна: прозрачность в альфа-канале */
        let mask = vec![0u8; (size.div_ceil(16) * 2 * size) as usize];
        // SAFETY: размеры буферов соответствуют size×size, 32 бита и 1-битной маске.
        unsafe {
            CreateIcon(
                std::ptr::null_mut(),
                size as i32,
                size as i32,
                1,
                32,
                mask.as_ptr(),
                bgra.as_ptr(),
            )
        }
    }

    pub fn apply(window: &slint::Window, images: &[(u32, &[u8])]) -> bool {
        let done = window.with_winit_window(|w| {
            let Some(raw) = hwnd(w) else { return false };
            let hwnd = raw as *mut core::ffi::c_void;
            // SAFETY: hwnd принадлежит живому окну этого потока.
            let new = unsafe {
                let dpi = GetDpiForWindow(hwnd);
                [
                    create(images, GetSystemMetricsForDpi(SM_CXSMICON, dpi)),
                    /* панель задач показывает 24 логических пикселя: отдаём ровно их */
                    create(images, (24 * dpi as i32 + 48) / 96),
                ]
            };
            if new.iter().any(|i| i.is_null()) {
                return false;
            }
            APPLIED.set(raw);
            let old = OWNED.replace(new);
            for (kind, icon) in [(ICON_SMALL, new[0]), (ICON_BIG, new[1])] {
                // SAFETY: значок остаётся жив, пока не заменён следующим.
                unsafe { SendMessageW(hwnd, WM_SETICON, kind as usize, icon as isize) };
            }
            for icon in old {
                if !icon.is_null() {
                    // SAFETY: значок создан нами и окном больше не используется.
                    unsafe { DestroyIcon(icon) };
                }
            }
            true
        });
        done.unwrap_or(false)
    }
}

#[cfg(not(windows))]
mod imp {
    use slint::winit_030::{WinitWindowAccessor, winit};

    pub fn pending(_window: &slint::Window) -> bool {
        false
    }

    pub fn apply(window: &slint::Window, images: &[(u32, &[u8])]) -> bool {
        let Some(&(size, rgba)) = images.iter().find(|i| i.0 == 64) else {
            return false;
        };
        window
            .with_winit_window(|w| {
                w.set_window_icon(winit::window::Icon::from_rgba(rgba.to_vec(), size, size).ok());
            })
            .is_some()
    }
}

pub use imp::pending;

/// `panel_light` — светлая ли панель задач. `false` — окна ещё нет или значок не создан.
#[must_use]
pub fn apply(window: &slint::Window, panel_light: bool) -> bool {
    imp::apply(window, if panel_light { &DARK_MARK } else { &LIGHT_MARK })
}
