//! Цвета и размеры из Kikita UI Kit. Отрисовка стандартных окон средствами GDI.
use std::cell::RefCell;
use std::collections::HashSet;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_SELECTED};
use windows::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

const fn rgb(r: u32, g: u32, b: u32) -> COLORREF {
    COLORREF(r | (g << 8) | (b << 16))
}
pub const PAGE: COLORREF = rgb(17, 19, 24);
pub const PANEL: COLORREF = rgb(24, 27, 34);
pub const ELEVATED: COLORREF = rgb(37, 41, 52);
pub const INPUT: COLORREF = rgb(21, 24, 32);
pub const BORDER: COLORREF = rgb(67, 73, 90);
pub const TEXT: COLORREF = rgb(238, 241, 247);
pub const MUTED: COLORREF = rgb(154, 163, 181);
const ACCENT: COLORREF = rgb(59, 130, 246);
const ACCENT_BORDER: COLORREF = rgb(96, 165, 250);
const SELECTED: COLORREF = rgb(30, 48, 79);
thread_local! {
    static CHECKS: RefCell<HashSet<isize>> = RefCell::new(HashSet::new());
    static PANEL_BOUNDS: RefCell<Option<RECT>> = const { RefCell::new(None) };
    static INPUT_BRUSH: RefCell<Option<HBRUSH>> = const { RefCell::new(None) };
}
pub unsafe fn input_brush() -> HBRUSH {
    INPUT_BRUSH.with(|b| {
        *b.borrow_mut()
            .get_or_insert_with(|| CreateSolidBrush(INPUT))
    })
}
pub unsafe fn release_brush() {
    INPUT_BRUSH.with(|b| {
        if let Some(brush) = b.borrow_mut().take() {
            let _ = DeleteObject(brush.into());
        }
    });
}
pub fn panel_bounds(rect: RECT) {
    PANEL_BOUNDS.with(|p| *p.borrow_mut() = Some(rect));
}
pub fn checked(hwnd: HWND, value: bool) {
    CHECKS.with(|c| {
        let mut c = c.borrow_mut();
        if value {
            c.insert(hwnd.0 as isize);
        } else {
            c.remove(&(hwnd.0 as isize));
        }
    });
}
unsafe fn fill(dc: HDC, rect: &RECT, color: COLORREF) {
    let brush = CreateSolidBrush(color);
    FillRect(dc, rect, brush);
    let _ = DeleteObject(brush.into());
}
unsafe fn rounded(dc: HDC, r: RECT, bg: COLORREF, border: COLORREF, radius: i32) {
    let brush = CreateSolidBrush(bg);
    let pen = CreatePen(PS_SOLID, 1, border);
    let old_b = SelectObject(dc, brush.into());
    let old_p = SelectObject(dc, pen.into());
    let _ = RoundRect(dc, r.left, r.top, r.right, r.bottom, radius * 2, radius * 2);
    SelectObject(dc, old_b);
    SelectObject(dc, old_p);
    let _ = DeleteObject(brush.into());
    let _ = DeleteObject(pen.into());
}
pub unsafe fn background(hwnd: HWND, dc: HDC) {
    let mut r = RECT::default();
    let _ = GetClientRect(hwnd, &mut r);
    fill(dc, &r, PAGE);
    PANEL_BOUNDS.with(|p| {
        if let Some(bounds) = *p.borrow() {
            rounded(dc, bounds, PANEL, BORDER, 14);
        }
    });
}
pub unsafe fn draw_button(item: &DRAWITEMSTRUCT) {
    let dpi = GetDpiForWindow(item.hwndItem).max(96);
    let scaled = |v| super::layout::scale(v, dpi);
    let font = SendMessageW(item.hwndItem, WM_GETFONT, None, None);
    let previous_font = if font.0 != 0 {
        SelectObject(item.hDC, HGDIOBJ(font.0 as _))
    } else {
        HGDIOBJ::default()
    };
    let id = item.CtlID;
    let selected = CHECKS.with(|c| c.borrow().contains(&(item.hwndItem.0 as isize)));
    let disabled = item.itemState.0 & ODS_DISABLED.0 != 0;
    let pressed = item.itemState.0 & ODS_SELECTED.0 != 0;
    let primary = id == 13 || id == 40;
    let row = (100..=104).contains(&id);
    let bg = if selected {
        SELECTED
    } else if pressed {
        SELECTED
    } else if primary && !disabled {
        ACCENT
    } else {
        ELEVATED
    };
    let border = if selected || primary && !disabled {
        ACCENT_BORDER
    } else {
        BORDER
    };
    let r = item.rcItem;
    rounded(item.hDC, r, bg, border, scaled(8));
    let mut label = vec![0u16; (GetWindowTextLengthW(item.hwndItem) + 1).max(1) as usize];
    let n = GetWindowTextW(item.hwndItem, &mut label) as usize;
    label.truncate(n);
    SetBkMode(item.hDC, TRANSPARENT);
    SetTextColor(item.hDC, if disabled { MUTED } else { TEXT });
    let mut text = r;
    if row {
        let x = r.left + scaled(12);
        let y = (r.top + r.bottom - scaled(16)) / 2;
        rounded(
            item.hDC,
            RECT {
                left: x,
                top: y,
                right: x + scaled(16),
                bottom: y + scaled(16),
            },
            if selected { ACCENT } else { INPUT },
            BORDER,
            scaled(4),
        );
        if selected {
            let mut mark: Vec<u16> = "✓".encode_utf16().collect();
            let mut boxr = RECT {
                left: x,
                top: y - scaled(2),
                right: x + scaled(18),
                bottom: y + scaled(18),
            };
            DrawTextW(
                item.hDC,
                &mut mark,
                &mut boxr,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER,
            );
        }
        text.left += scaled(38);
    }
    DrawTextW(
        item.hDC,
        &mut label,
        &mut text,
        DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | if row { DT_LEFT } else { DT_CENTER },
    );
    if item.itemState.0 & ODS_FOCUS.0 != 0 {
        let inset = scaled(4);
        let focus = RECT {
            left: r.left + inset,
            top: r.top + inset,
            right: r.right - inset,
            bottom: r.bottom - inset,
        };
        let _ = DrawFocusRect(item.hDC, &focus);
    }
    if !previous_font.0.is_null() {
        SelectObject(item.hDC, previous_font);
    }
}
