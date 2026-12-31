//! Отрисовка стандартных контролов с ролями Kikita UI Kit.
use std::{cell::RefCell, collections::HashMap};
use windows::Win32::{
    Foundation::{COLORREF, HWND, LRESULT, RECT},
    Graphics::{Dwm::*, Gdi::*},
    UI::{
        Controls::{DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_HOTLIGHT, ODS_SELECTED},
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::*,
    },
};
use windows::core::BOOL;

const fn rgb(r: u32, g: u32, b: u32) -> COLORREF {
    COLORREF(r | g << 8 | b << 16)
}
// Цвета соответствуют dark в .github/shared/UI.lua.
pub const PAGE: COLORREF = rgb(29, 32, 40);
pub const PANEL: COLORREF = rgb(24, 27, 34);
pub const ELEVATED: COLORREF = rgb(37, 41, 52);
pub const INPUT: COLORREF = rgb(21, 24, 32);
pub const BORDER: COLORREF = rgb(67, 73, 90);
pub const TEXT: COLORREF = rgb(238, 241, 247);
pub const MUTED: COLORREF = rgb(154, 163, 181);
const ACCENT: COLORREF = rgb(59, 130, 246);
const ACCENT_BORDER: COLORREF = rgb(96, 165, 250);
const SELECTED: COLORREF = rgb(30, 48, 79);
const HOVER: COLORREF = rgb(44, 49, 63);
const FOCUS: COLORREF = rgb(157, 194, 252);

#[derive(Clone, Copy, Debug)]
pub enum Surface {
    Page,
    Title,
    Panel,
    Input,
}
impl Surface {
    fn color(self) -> COLORREF {
        match self {
            Self::Page | Self::Title => PAGE,
            Self::Panel => PANEL,
            Self::Input => INPUT,
        }
    }
}
pub use kikita_wow_addon_manager::desktop_view::ControlRole as Role;
thread_local! {
    static ROLES: RefCell<HashMap<isize, Role>> = RefCell::new(HashMap::new());
    static SURFACES: RefCell<HashMap<isize, Surface>> = RefCell::new(HashMap::new());
    static PANELS: RefCell<Vec<RECT>> = const { RefCell::new(Vec::new()) };
    static BRUSHES: RefCell<HashMap<u32, HBRUSH>> = RefCell::new(HashMap::new());
}
pub fn role(hwnd: HWND, role: Role) {
    ROLES.with(|r| {
        r.borrow_mut().insert(hwnd.0 as isize, role);
    });
}
pub fn surface(hwnd: HWND, surface: Surface) {
    SURFACES.with(|r| {
        r.borrow_mut().insert(hwnd.0 as isize, surface);
    });
}
pub fn forget(hwnd: HWND) {
    ROLES.with(|r| {
        r.borrow_mut().remove(&(hwnd.0 as isize));
    });
    SURFACES.with(|r| {
        r.borrow_mut().remove(&(hwnd.0 as isize));
    });
}
pub fn panels(bounds: Vec<RECT>) {
    PANELS.with(|p| *p.borrow_mut() = bounds);
}
pub unsafe fn brush(color: COLORREF) -> HBRUSH {
    BRUSHES.with(|b| {
        *b.borrow_mut()
            .entry(color.0)
            .or_insert_with(|| CreateSolidBrush(color))
    })
}
pub unsafe fn release() {
    BRUSHES.with(|b| {
        for (_, h) in b.borrow_mut().drain() {
            let _ = DeleteObject(h.into());
        }
    });
    ROLES.with(|r| r.borrow_mut().clear());
    SURFACES.with(|r| r.borrow_mut().clear());
}
pub unsafe fn control_color(hwnd: HWND, dc: HDC) -> LRESULT {
    let s = SURFACES
        .with(|m| m.borrow().get(&(hwnd.0 as isize)).copied())
        .unwrap_or(Surface::Page);
    SetBkMode(dc, OPAQUE);
    SetBkColor(dc, s.color());
    SetTextColor(
        dc,
        if matches!(s, Surface::Input | Surface::Title) {
            TEXT
        } else {
            MUTED
        },
    );
    LRESULT(brush(s.color()).0 as isize)
}
/// DWM сохраняет системную рамку, кнопки и поведение окна.
pub unsafe fn dark_frame(hwnd: HWND) {
    let value = BOOL(1);
    let ptr = &value as *const _ as *const std::ffi::c_void;
    if DwmSetWindowAttribute(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        ptr,
        std::mem::size_of::<BOOL>() as u32,
    )
    .is_err()
    {
        // Старые сборки Windows 10 использовали атрибут 19. При отсутствии
        // поддержки остаётся стандартная системная рамка.
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWINDOWATTRIBUTE(19),
            ptr,
            std::mem::size_of::<BOOL>() as u32,
        );
    }
    // Цвета заголовка поддерживаются новыми версиями Windows. Старые
    // версии сохраняют рамку, выбранную DWM.
    for (attribute, color) in [(DWMWA_CAPTION_COLOR, PAGE), (DWMWA_TEXT_COLOR, TEXT)] {
        let _ = DwmSetWindowAttribute(
            hwnd,
            attribute,
            &color as *const _ as *const _,
            std::mem::size_of::<COLORREF>() as u32,
        );
    }
}
unsafe fn rounded(dc: HDC, r: RECT, bg: COLORREF, border: COLORREF, radius: i32, stroke: i32) {
    let b = brush(bg);
    let pen = CreatePen(PS_SOLID, stroke, border);
    let old_b = SelectObject(dc, b.into());
    let old_p = SelectObject(dc, pen.into());
    let _ = RoundRect(dc, r.left, r.top, r.right, r.bottom, radius * 2, radius * 2);
    SelectObject(dc, old_b);
    SelectObject(dc, old_p);
    let _ = DeleteObject(pen.into());
}
pub unsafe fn background(hwnd: HWND, dc: HDC) {
    let mut r = RECT::default();
    let _ = GetClientRect(hwnd, &mut r);
    FillRect(dc, &r, brush(PAGE));
    let dpi = GetDpiForWindow(hwnd).max(96);
    PANELS.with(|panels| {
        for &r in panels.borrow().iter() {
            rounded(dc, r, PANEL, BORDER, super::layout::scale(12, dpi), 1);
        }
    });
}
unsafe fn text(dc: HDC, label: &str, mut rect: RECT, flags: DRAW_TEXT_FORMAT) {
    let mut wide: Vec<u16> = label.encode_utf16().collect();
    DrawTextW(
        dc,
        &mut wide,
        &mut rect,
        flags | DT_NOPREFIX | DT_END_ELLIPSIS,
    );
}
pub unsafe fn draw_button(item: &DRAWITEMSTRUCT) {
    let dpi = GetDpiForWindow(item.hwndItem).max(96);
    let s = |v| super::layout::scale(v, dpi);
    let role = ROLES
        .with(|r| r.borrow().get(&(item.hwndItem.0 as isize)).cloned())
        .unwrap_or(Role::Button);
    let surface = SURFACES
        .with(|r| r.borrow().get(&(item.hwndItem.0 as isize)).copied())
        .unwrap_or(Surface::Page);
    let disabled = item.itemState.0 & ODS_DISABLED.0 != 0;
    let pressed = item.itemState.0 & ODS_SELECTED.0 != 0;
    let hot = item.itemState.0 & ODS_HOTLIGHT.0 != 0;
    let focused = item.itemState.0 & ODS_FOCUS.0 != 0;
    let active = matches!(
        role,
        Role::Navigation { active: true } | Role::Product { checked: true, .. }
    );
    let primary = matches!(role, Role::Primary) && !disabled;
    let bg = if pressed {
        SELECTED
    } else if primary {
        ACCENT
    } else if active {
        SELECTED
    } else if hot && !disabled {
        HOVER
    } else {
        ELEVATED
    };
    let border = if focused {
        FOCUS
    } else if active || primary || hot && !disabled {
        ACCENT_BORDER
    } else {
        BORDER
    };
    let r = item.rcItem;
    FillRect(item.hDC, &r, brush(surface.color()));
    rounded(
        item.hDC,
        r,
        bg,
        border,
        s(8),
        if focused { s(2) } else { 1 },
    );
    let font = SendMessageW(item.hwndItem, WM_GETFONT, None, None);
    let old_font = if font.0 != 0 {
        SelectObject(item.hDC, HGDIOBJ(font.0 as _))
    } else {
        HGDIOBJ::default()
    };
    let mut label = vec![0u16; (GetWindowTextLengthW(item.hwndItem) + 1).max(1) as usize];
    let n = GetWindowTextW(item.hwndItem, &mut label) as usize;
    let label = String::from_utf16_lossy(&label[..n]);
    SetBkMode(item.hDC, TRANSPARENT);
    SetTextColor(item.hDC, if disabled { MUTED } else { TEXT });
    match role {
        Role::Product { checked, detail } => {
            let x = r.left + s(12);
            let y = (r.top + r.bottom - s(18)) / 2;
            rounded(
                item.hDC,
                RECT {
                    left: x,
                    top: y,
                    right: x + s(18),
                    bottom: y + s(18),
                },
                if checked { ACCENT } else { INPUT },
                if checked { ACCENT_BORDER } else { BORDER },
                s(4),
                1,
            );
            if checked {
                let pen = CreatePen(PS_SOLID, s(2), TEXT);
                let old = SelectObject(item.hDC, pen.into());
                let _ = MoveToEx(item.hDC, x + s(4), y + s(9), None);
                let _ = LineTo(item.hDC, x + s(8), y + s(13));
                let _ = LineTo(item.hDC, x + s(15), y + s(5));
                SelectObject(item.hDC, old);
                let _ = DeleteObject(pen.into());
            }
            let mid = (r.top + r.bottom) / 2;
            let title = RECT {
                left: x + s(28),
                top: mid - s(20),
                right: r.right - s(10),
                bottom: mid + s(2),
            };
            let detail_rect = RECT {
                top: mid + s(2),
                bottom: mid + s(21),
                ..title
            };
            text(
                item.hDC,
                &label,
                title,
                DT_LEFT | DT_SINGLELINE | DT_VCENTER,
            );
            SetTextColor(item.hDC, MUTED);
            text(
                item.hDC,
                &detail,
                detail_rect,
                DT_LEFT | DT_SINGLELINE | DT_VCENTER,
            );
        }
        _ => text(
            item.hDC,
            &label,
            RECT {
                left: r.left + s(6),
                right: r.right - s(6),
                ..r
            },
            DT_CENTER | DT_SINGLELINE | DT_VCENTER,
        ),
    }
    if !old_font.0.is_null() {
        SelectObject(item.hDC, old_font);
    }
}

/// Каждая строка рисуется отдельно, чтобы GDI не переносил её повторно.
pub unsafe fn draw_status(item: &DRAWITEMSTRUCT) {
    let dpi = GetDpiForWindow(item.hwndItem).max(96);
    let h = super::layout::scale(20, dpi);
    FillRect(item.hDC, &item.rcItem, brush(PANEL));
    let font = SendMessageW(item.hwndItem, WM_GETFONT, None, None);
    let old = if font.0 != 0 {
        SelectObject(item.hDC, HGDIOBJ(font.0 as _))
    } else {
        HGDIOBJ::default()
    };
    let mut label = vec![0u16; (GetWindowTextLengthW(item.hwndItem) + 1).max(1) as usize];
    let n = GetWindowTextW(item.hwndItem, &mut label) as usize;
    SetBkMode(item.hDC, TRANSPARENT);
    SetTextColor(item.hDC, TEXT);
    for (i, line) in String::from_utf16_lossy(&label[..n])
        .lines()
        .take(3)
        .enumerate()
    {
        let r = RECT {
            top: item.rcItem.top + i as i32 * h,
            bottom: (item.rcItem.top + (i + 1) as i32 * h).min(item.rcItem.bottom),
            ..item.rcItem
        };
        text(item.hDC, line, r, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
    }
    if !old.0.is_null() {
        SelectObject(item.hDC, old);
    }
}
