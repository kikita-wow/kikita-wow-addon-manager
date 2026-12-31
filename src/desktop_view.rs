//! Модель представления настольного окна. Все размеры заданы при 96 DPI.
use crate::{Row, version};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Catalog,
    Voice,
    Login,
}

/// Роль определяет оформление независимо от идентификатора окна.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlRole {
    Button,
    Primary,
    Navigation { active: bool },
    Product { checked: bool, detail: String },
}

pub fn product_role(row: &Row, action: ProductAction, linked: bool, chosen: bool) -> ControlRole {
    ControlRole::Product {
        checked: chosen,
        detail: row_detail(row, action, linked),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProductAction {
    Install,
    Update,
    Repair,
    Current,
    Unavailable,
}
impl ProductAction {
    pub fn actionable(self) -> bool {
        matches!(self, Self::Install | Self::Update | Self::Repair)
    }
}

/// Для связанного с программой продукта используется версия из поставки хоста.
/// Более новую игровую версию нельзя сочетать со старой реализацией.
pub fn product_action(
    row: &Row,
    host_version: Option<&str>,
    components_ready: bool,
) -> ProductAction {
    let Some(target) = host_version.or_else(|| row.release.as_ref().map(|r| r.version.as_str()))
    else {
        return ProductAction::Unavailable;
    };
    match row.installed.as_deref() {
        None => ProductAction::Install,
        Some(old) => match (version(old), version(target)) {
            (Some(a), Some(b)) if a < b => ProductAction::Update,
            (Some(a), Some(b)) if a == b && host_version.is_some() && !components_ready => {
                ProductAction::Repair
            }
            (Some(a), Some(b)) if a == b => ProductAction::Current,
            _ => ProductAction::Unavailable,
        },
    }
}

pub fn row_detail(row: &Row, action: ProductAction, linked: bool) -> String {
    let detail = match action {
        ProductAction::Install => row.release.as_ref().map_or_else(
            || "Версия недоступна".into(),
            |r| format!("Доступна версия {}", r.version),
        ),
        ProductAction::Update => format!(
            "{} → {}",
            row.installed.as_deref().unwrap_or(""),
            row.release.as_ref().map_or("", |r| r.version.as_str())
        ),
        ProductAction::Repair => format!(
            "Версия {} · требуется восстановление",
            row.installed.as_deref().unwrap_or("")
        ),
        ProductAction::Current => format!(
            "Установлена версия {}",
            row.installed.as_deref().unwrap_or("")
        ),
        ProductAction::Unavailable if linked && row.installed.is_some() => {
            "Версия не поддерживается этой программой".into()
        }
        ProductAction::Unavailable => row
            .error
            .clone()
            .unwrap_or_else(|| "Версия недоступна".into()),
    };
    if let Some(note) = &row.network_note {
        format!("{detail} · {note}")
    } else {
        detail
    }
}

pub fn sections(voice: bool, login: bool) -> Vec<Section> {
    let mut result = vec![Section::Catalog];
    if voice {
        result.push(Section::Voice);
    }
    if login {
        result.push(Section::Login);
    }
    result
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(self) -> i32 {
        self.y + self.h
    }
    pub fn inset(self, n: i32) -> Self {
        Self::new(
            self.x + n,
            self.y + n,
            (self.w - 2 * n).max(0),
            (self.h - 2 * n).max(0),
        )
    }
    pub fn intersects(self, other: Self) -> bool {
        self.w > 0
            && self.h > 0
            && other.w > 0
            && other.h > 0
            && self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }
    pub fn contains(self, other: Self) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }
    pub fn scaled(self, dpi: u32) -> Self {
        Self::new(
            scale(self.x, dpi),
            scale(self.y, dpi),
            scale(self.w, dpi),
            scale(self.h, dpi),
        )
    }
}
pub const MIN_WIDTH: i32 = 600;
pub const MIN_HEIGHT: i32 = 460;
pub const ROW_HEIGHT: i32 = 58;
const ROW_GAP: i32 = 6;
pub const MARGIN: i32 = 24;

#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub width: i32,
    pub height: i32,
    pub card: Rect,
    pub status: Rect,
    pub actions: Rect,
    pub list: Rect,
    pub page_rows: usize,
    pub max_offset: usize,
    pub nav: bool,
}
impl Layout {
    pub fn new(width: i32, height: i32, count: usize, nav: bool, lines: usize) -> Self {
        let width = width.max(MIN_WIDTH);
        let height = height.max(MIN_HEIGHT);
        let status_h = 48 + 20 * lines.clamp(1, 3) as i32;
        let status = Rect::new(
            MARGIN,
            height - MARGIN / 2 - status_h,
            width - 2 * MARGIN,
            status_h,
        );
        let actions = Rect::new(MARGIN, status.y - 44, width - 2 * MARGIN, 36);
        let card_y = if nav { 124 } else { 80 };
        let card = Rect::new(MARGIN, card_y, width - 2 * MARGIN, actions.y - 8 - card_y);
        let list_y = card.y + 88;
        let list_h = (card.bottom() - 12 - list_y).max(0);
        let page_rows = ((list_h + ROW_GAP) / (ROW_HEIGHT + ROW_GAP)).max(1) as usize;
        let max_offset = count.saturating_sub(page_rows);
        let list = Rect::new(
            card.x + 12,
            list_y,
            card.w - 24 - if max_offset > 0 { 22 } else { 0 },
            list_h,
        );
        Self {
            width,
            height,
            card,
            status,
            actions,
            list,
            page_rows,
            max_offset,
            nav,
        }
    }
    pub fn nav_rect(self, slot: usize) -> Rect {
        Rect::new(MARGIN + slot as i32 * 152, 80, 144, 36)
    }
    pub fn row(self, index: usize, offset: usize) -> Option<Rect> {
        let slot = index.checked_sub(offset.min(self.max_offset))?;
        (slot < self.page_rows).then(|| {
            Rect::new(
                self.list.x,
                self.list.y + slot as i32 * (ROW_HEIGHT + ROW_GAP),
                self.list.w,
                ROW_HEIGHT,
            )
        })
    }
    pub fn path_label(self) -> Rect {
        Rect::new(self.card.x + 12, self.card.y + 10, self.card.w - 24, 22)
    }
    pub fn path(self) -> Rect {
        Rect::new(
            self.card.x + 12,
            self.card.y + 30,
            self.card.w - 24 - 162,
            30,
        )
    }
    pub fn browse(self) -> Rect {
        Rect::new(self.card.right() - 12 - 150, self.card.y + 30, 150, 30)
    }
    pub fn list_title(self) -> Rect {
        Rect::new(self.card.x + 12, self.card.y + 64, self.card.w - 24, 22)
    }
    pub fn status_title(self) -> Rect {
        Rect::new(
            self.status.x + 12,
            self.status.y + 7,
            self.status.w - 150,
            22,
        )
    }
    pub fn journal(self) -> Rect {
        Rect::new(self.status.right() - 112, self.status.y + 5, 100, 28)
    }
    pub fn status_text(self) -> Rect {
        Rect::new(
            self.status.x + 12,
            self.status.y + 36,
            self.status.w - 24,
            self.status.h - 42,
        )
    }
    pub fn action_primary(self) -> Rect {
        Rect::new(
            self.actions.right() - 214,
            self.actions.y,
            214,
            self.actions.h,
        )
    }
    pub fn action_refresh(self) -> Rect {
        Rect::new(self.actions.x, self.actions.y, 204, self.actions.h)
    }
    pub fn section_card(self) -> Rect {
        Rect::new(
            self.card.x,
            self.card.y,
            self.card.w,
            self.status.y - 8 - self.card.y,
        )
    }
    /// Кнопки раздела переносятся на следующую строку при узком окне.
    pub fn section_buttons(self, widths: &[i32]) -> Vec<Rect> {
        let mut x = self.card.x + 12;
        let mut y = self.card.y + 130;
        let end = self.card.right() - 12;
        widths
            .iter()
            .map(|&width| {
                let width = width.min(self.card.w - 24).max(1);
                if x > self.card.x + 12 && x + width > end {
                    x = self.card.x + 12;
                    y += 42;
                }
                let r = Rect::new(x, y, width, 34);
                x += width + 8;
                r
            })
            .collect()
    }
    pub fn section_title(self) -> Rect {
        Rect::new(self.card.x + 12, self.card.y + 10, self.card.w - 24, 26)
    }
    pub fn section_state(self) -> Rect {
        Rect::new(self.card.x + 12, self.card.y + 42, self.card.w - 24, 42)
    }
    pub fn section_hint(self) -> Rect {
        Rect::new(self.card.x + 12, self.card.y + 87, self.card.w - 24, 40)
    }
}
pub fn scale(value: i32, dpi: u32) -> i32 {
    ((value as i64 * dpi as i64 + 48) / 96) as i32
}
pub fn logical(value: i32, dpi: u32) -> i32 {
    ((value as i64 * 96 + dpi as i64 / 2) / dpi.max(1) as i64) as i32
}

/// Консервативный перенос для ограниченной карточки. Полный текст остаётся в журнале.
pub fn status_lines(text: &str, width: i32) -> Vec<String> {
    let capacity = ((width - 24) / 8).max(12) as usize;
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > capacity {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            for ch in word.chars() {
                if line.chars().count() >= capacity {
                    lines.push(std::mem::take(&mut line));
                }
                line.push(ch);
            }
        }
        if !line.trim().is_empty() {
            lines.push(line.trim_end().to_owned());
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    if lines.len() > 3 {
        lines.truncate(3);
        let last = lines.last_mut().unwrap();
        while last.chars().count() >= capacity {
            last.pop();
        }
        last.push('…');
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Addon, Release};
    fn row(installed: Option<&str>, release: &str) -> Row {
        Row {
            addon: Addon {
                name: "Test".into(),
                repo: "".into(),
                folder: "".into(),
                toc: "".into(),
                kind: "addon".into(),
                asset: "".into(),
            },
            installed: installed.map(str::to_owned),
            release: Some(Release {
                version: release.into(),
                url: String::new(),
                digest: String::new(),
                bundled: None,
            }),
            error: None,
            network_note: None,
        }
    }
    #[test]
    fn product_states_do_not_confuse_selection_and_installation() {
        assert_eq!(
            product_action(&row(None, "1.0.0"), Some("1.0.0"), false),
            ProductAction::Install
        );
        assert_eq!(
            product_action(&row(Some("0.9.0"), "1.0.0"), Some("1.0.0"), false),
            ProductAction::Update
        );
        assert_eq!(
            product_action(&row(Some("1.0.0"), "1.0.0"), Some("1.0.0"), false),
            ProductAction::Repair
        );
        assert_eq!(
            product_action(&row(Some("1.0.0"), "1.0.0"), Some("1.0.0"), true),
            ProductAction::Current
        );
        assert_eq!(
            product_action(&row(Some("2.0.0"), "1.0.0"), Some("1.0.0"), false),
            ProductAction::Unavailable
        );
        assert!(
            !row_detail(&row(None, "1.0.0"), ProductAction::Install, true)
                .contains("Не установлен")
        );
    }
    #[test]
    fn layout_rects_are_disjoint_at_supported_sizes_and_dpi() {
        for dpi in [96, 120, 144, 192] {
            for w in [MIN_WIDTH, 800, 1200] {
                for h in [MIN_HEIGHT, 600, 1000] {
                    for n in [0, 1, 5, 6, 20] {
                        for nav in [false, true] {
                            for lines in [1, 2, 3] {
                                let l = Layout::new(w, h, n, nav, lines);
                                let window = Rect::new(0, 0, w, h);
                                for r in [
                                    l.card,
                                    l.status,
                                    l.actions,
                                    l.path(),
                                    l.browse(),
                                    l.list_title(),
                                    l.status_title(),
                                    l.status_text(),
                                    l.journal(),
                                ] {
                                    assert!(window.contains(r), "{l:?}: {r:?}");
                                    let p = r.scaled(dpi);
                                    assert!(window.scaled(dpi).contains(p));
                                }
                                assert!(
                                    !l.card.intersects(l.actions)
                                        && !l.actions.intersects(l.status)
                                );
                                assert!(!l.card.scaled(dpi).intersects(l.actions.scaled(dpi)));
                                assert!(!l.actions.scaled(dpi).intersects(l.status.scaled(dpi)));
                                assert!(
                                    !l.path().intersects(l.browse())
                                        && !l.path().intersects(l.list_title())
                                );
                                assert!(
                                    !l.status_title().intersects(l.journal())
                                        && !l.status_text().intersects(l.journal())
                                );
                                assert!(!l.path().scaled(dpi).intersects(l.browse().scaled(dpi)));
                                assert!(
                                    !l.status_text()
                                        .scaled(dpi)
                                        .intersects(l.journal().scaled(dpi))
                                );
                                assert!(
                                    l.card.contains(l.path()) && l.card.contains(l.list_title())
                                );
                                let mut last = None;
                                for i in l.max_offset..n {
                                    let r = l.row(i, l.max_offset).unwrap();
                                    assert!(l.list.contains(r), "{l:?}: {r:?}");
                                    assert!(
                                        l.list.scaled(dpi).contains(r.scaled(dpi)),
                                        "{l:?} {dpi}: {r:?}"
                                    );
                                    if let Some(prev) = last {
                                        assert!(!r.intersects(prev));
                                        assert!(!r.scaled(dpi).intersects(prev.scaled(dpi)));
                                    }
                                    last = Some(r);
                                }
                                assert!(l.row(l.max_offset + l.page_rows, l.max_offset).is_none());
                                let buttons = l.section_buttons(&[170, 145, 145, 170, 180]);
                                for (i, r) in buttons.iter().enumerate() {
                                    assert!(l.section_card().contains(*r), "{l:?}: {r:?}");
                                    assert!(l.section_card().scaled(dpi).contains(r.scaled(dpi)));
                                    for other in &buttons[..i] {
                                        assert!(!r.intersects(*other));
                                        assert!(!r.scaled(dpi).intersects(other.scaled(dpi)));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn navigation_and_status_are_bounded() {
        assert_eq!(sections(false, false), vec![Section::Catalog]);
        assert_eq!(
            sections(false, true),
            vec![Section::Catalog, Section::Login]
        );
        assert_eq!(
            sections(true, true),
            vec![Section::Catalog, Section::Voice, Section::Login]
        );
        assert_eq!(status_lines("Готово", 550), vec!["Готово"]);
        let lines = status_lines(&"Очень длинное сообщение ".repeat(80), 300);
        assert_eq!(lines.len(), 3);
        assert!(lines[2].ends_with('…'));
        for dpi in [96, 120, 144, 192] {
            for n in [24, 58, 202, 740] {
                assert_eq!(logical(scale(n, dpi), dpi), n);
            }
        }
    }
    #[test]
    fn every_product_uses_the_same_semantic_role() {
        for count in [0, 1, 5, 6, 20] {
            let rows: Vec<_> = (0..count)
                .map(|i| row((i % 2 == 0).then_some("1.0.0"), "1.0.0"))
                .collect();
            let roles: Vec<_> = rows
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    product_role(r, product_action(r, Some("1.0.0"), true), true, i % 3 == 0)
                })
                .collect();
            for (i, role) in roles.iter().enumerate() {
                let ControlRole::Product { checked, detail } = role else {
                    panic!("Строка без флажка")
                };
                assert_eq!(*checked, i % 3 == 0);
                assert!(!detail.is_empty());
            }
        }
    }
}
