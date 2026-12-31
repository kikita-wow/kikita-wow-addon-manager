//! Геометрия окна в логических пикселях при 96 DPI.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub width: i32,
    pub page_rows: usize,
    pub max_offset: usize,
    pub list_height: i32,
    pub footer_y: i32,
}
pub const MIN_WIDTH: i32 = 600;
pub const MIN_HEIGHT: i32 = 460;
pub const LIST_Y: i32 = 202;
pub const ROW_HEIGHT: i32 = 57;
pub const MARGIN: i32 = 24;
impl Layout {
    pub fn new(width: i32, height: i32, count: usize) -> Self {
        let list_height = (height - LIST_Y - 140).max(ROW_HEIGHT);
        let page_rows = (list_height / ROW_HEIGHT).max(1) as usize;
        Self {
            width,
            page_rows,
            max_offset: count.saturating_sub(page_rows),
            list_height,
            footer_y: LIST_Y + list_height + 12,
        }
    }
    pub fn row_y(self, index: usize, offset: usize) -> Option<i32> {
        let row = index.checked_sub(offset.min(self.max_offset))?;
        (row < self.page_rows).then_some(LIST_Y + row as i32 * ROW_HEIGHT)
    }
    pub fn list_width(self) -> i32 {
        self.width - 2 * MARGIN - 48
    }
}
pub fn scale(value: i32, dpi: u32) -> i32 {
    ((value as i64 * dpi as i64 + 48) / 96) as i32
}
pub fn logical(value: i32, dpi: u32) -> i32 {
    ((value as i64 * 96 + dpi as i64 / 2) / dpi.max(1) as i64) as i32
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rows_and_footer_fit_every_supported_size() {
        for height in [460, 500, 740, 1000] {
            for count in [0, 1, 5, 20] {
                let l = Layout::new(600, height, count);
                assert!(l.footer_y + 110 < height);
                assert!(l.page_rows * ROW_HEIGHT as usize <= l.list_height as usize);
                if count > 0 {
                    let y = l.row_y(count - 1, l.max_offset).unwrap();
                    assert!(y + ROW_HEIGHT <= LIST_Y + l.list_height);
                }
                assert!(l.row_y(l.max_offset + l.page_rows, l.max_offset).is_none());
            }
        }
        assert!(Layout::new(600, 460, 5).max_offset > 0);
        assert_eq!(Layout::new(800, 740, 5).max_offset, 0);
    }
    #[test]
    fn dpi_round_trip_preserves_layout() {
        for dpi in [96, 120, 144, 192] {
            for v in [24, 57, 202, 740] {
                assert_eq!(logical(scale(v, dpi), dpi), v);
            }
        }
    }
}
