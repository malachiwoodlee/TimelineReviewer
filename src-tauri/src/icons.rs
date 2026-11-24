//! Menu icons (SPEC §3.11 icons decision). Tauri's menu API can't draw SF Symbols (its native icon
//! list is a fixed set of NSImage names), so the shell draws small monochrome glyphs of its own, in
//! mid-gray so they read on light and dark menus. They are original drawings, not DevExpress or
//! Windows assets. Each glyph is composed on an 18 x 18 grid and doubled to 36 x 36 pixels
//! (muda shows menu images 18 points high, so that is crisp on Retina).

use tauri::image::Image;

const N: usize = 18;
const GRAY: [u8; 4] = [0x7c, 0x7c, 0x84, 0xff];

struct Canvas([bool; N * N]);

impl Canvas {
    fn new() -> Self {
        Canvas([false; N * N])
    }
    fn set(&mut self, x: i32, y: i32) {
        if (0..N as i32).contains(&x) && (0..N as i32).contains(&y) {
            self.0[y as usize * N + x as usize] = true;
        }
    }
    fn line(&mut self, (x0, y0): (i32, i32), (x1, y1): (i32, i32)) -> &mut Self {
        let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
        let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
        let (mut x, mut y, mut err) = (x0, y0, dx + dy);
        loop {
            self.set(x, y);
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
        self
    }
    fn rect(&mut self, x: i32, y: i32, w: i32, h: i32) -> &mut Self {
        self.line((x, y), (x + w, y))
            .line((x + w, y), (x + w, y + h))
            .line((x + w, y + h), (x, y + h))
            .line((x, y + h), (x, y))
    }
    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32) -> &mut Self {
        for j in y..y + h {
            for i in x..x + w {
                self.set(i, j);
            }
        }
        self
    }
    fn circle(&mut self, cx: i32, cy: i32, r: i32) -> &mut Self {
        for j in -r..=r {
            for i in -r..=r {
                let d = ((i * i + j * j) as f32).sqrt();
                if (d - r as f32).abs() < 0.7 {
                    self.set(cx + i, cy + j);
                }
            }
        }
        self
    }
    fn arrow_up(&mut self, x: i32, top: i32, bottom: i32) -> &mut Self {
        self.line((x, top), (x, bottom))
            .line((x, top), (x - 5, top + 5))
            .line((x, top), (x + 5, top + 5))
    }
    fn arrow_down(&mut self, x: i32, top: i32, bottom: i32) -> &mut Self {
        self.line((x, top), (x, bottom))
            .line((x, bottom), (x - 5, bottom - 5))
            .line((x, bottom), (x + 5, bottom - 5))
    }
}

/// The glyph names the menu uses.
#[cfg(test)]
pub const GLYPHS: &[&str] = &[
    "up", "down", "folder", "reopen", "save", "export", "find", "copy", "collapse", "expand",
    "select", "tag", "goto", "filter", "clear", "font", "rules", "reset", "skins", "details",
    "messages", "plugins", "help", "about", "tabs",
];

fn draw(name: &str) -> Option<Canvas> {
    let mut c = Canvas::new();
    match name {
        "up" => {
            c.arrow_up(9, 2, 15);
        }
        "down" => {
            c.arrow_down(9, 2, 15);
        }
        "folder" => {
            c.rect(2, 5, 14, 10).fill(2, 3, 6, 2);
        }
        "reopen" => {
            c.circle(9, 10, 6)
                .line((9, 2), (13, 4))
                .line((9, 2), (13, 0));
        }
        "save" => {
            c.rect(3, 3, 12, 12).rect(6, 3, 6, 4).rect(5, 10, 8, 5);
        }
        "export" => {
            c.arrow_up(9, 1, 11)
                .line((3, 9), (3, 15))
                .line((3, 15), (15, 15))
                .line((15, 15), (15, 9));
        }
        "find" => {
            c.circle(7, 7, 5).line((11, 11), (16, 16));
        }
        "copy" => {
            c.rect(2, 6, 9, 10).rect(7, 2, 9, 10);
        }
        "collapse" => {
            c.line((4, 3), (9, 8))
                .line((9, 8), (14, 3))
                .line((4, 15), (9, 10))
                .line((9, 10), (14, 15));
        }
        "expand" => {
            c.line((4, 8), (9, 3))
                .line((9, 3), (14, 8))
                .line((4, 10), (9, 15))
                .line((9, 15), (14, 10));
        }
        "select" => {
            c.rect(3, 3, 12, 12).fill(7, 7, 4, 4);
        }
        "tag" => {
            c.rect(3, 4, 12, 10).fill(5, 7, 3, 3);
        }
        "goto" => {
            c.line((3, 2), (3, 16))
                .line((6, 9), (15, 9))
                .line((15, 9), (11, 5))
                .line((15, 9), (11, 13));
        }
        "filter" => {
            c.line((2, 3), (16, 3))
                .line((2, 3), (7, 9))
                .line((16, 3), (11, 9))
                .line((7, 9), (7, 15))
                .line((11, 9), (11, 13))
                .line((7, 15), (11, 13));
        }
        "clear" => {
            c.line((4, 4), (14, 14)).line((14, 4), (4, 14));
        }
        "font" => {
            c.line((3, 15), (9, 3))
                .line((9, 3), (15, 15))
                .line((5, 10), (13, 10));
        }
        "rules" => {
            c.rect(2, 3, 14, 12)
                .line((2, 8), (16, 8))
                .line((8, 3), (8, 15));
        }
        "reset" => {
            c.line((2, 9), (16, 9))
                .line((2, 9), (6, 5))
                .line((2, 9), (6, 13))
                .line((16, 9), (12, 5))
                .line((16, 9), (12, 13));
        }
        "skins" => {
            c.circle(9, 9, 6).fill(7, 7, 4, 4);
        }
        "details" => {
            c.rect(2, 3, 14, 12).line((11, 3), (11, 15));
        }
        "messages" => {
            c.rect(2, 3, 14, 10)
                .line((5, 7), (13, 7))
                .line((5, 10), (11, 10))
                .line((5, 13), (5, 16));
        }
        "plugins" => {
            c.rect(4, 6, 10, 8).fill(6, 2, 2, 4).fill(10, 2, 2, 4);
        }
        "help" => {
            c.circle(9, 9, 7)
                .line((7, 6), (11, 6))
                .line((11, 6), (11, 9))
                .line((11, 9), (9, 11))
                .line((9, 11), (9, 12))
                .fill(9, 14, 1, 1);
        }
        "about" => {
            c.circle(9, 9, 7).line((9, 8), (9, 13)).fill(9, 5, 1, 1);
        }
        "tabs" => {
            c.rect(2, 6, 14, 9).fill(2, 3, 6, 3);
        }
        _ => return None,
    }
    Some(c)
}

/// 36 x 36 RGBA pixels of a glyph (the 18 x 18 drawing doubled).
pub fn rgba(name: &str) -> Option<Vec<u8>> {
    let c = draw(name)?;
    let w = N * 2;
    let mut out = vec![0u8; w * w * 4];
    for y in 0..w {
        for x in 0..w {
            if c.0[(y / 2) * N + x / 2] {
                out[(y * w + x) * 4..][..4].copy_from_slice(&GRAY);
            }
        }
    }
    Some(out)
}

pub fn image(name: &str) -> Option<Image<'static>> {
    rgba(name).map(|p| Image::new_owned(p, (N * 2) as u32, (N * 2) as u32))
}

/// The glyph each menu item carries, by item id: the items TLE shows icons on.
pub fn glyph_for(id: &str) -> Option<&'static str> {
    Some(match id {
        "file.open" | "file.session_open" => "folder",
        "file.reopen" => "reopen",
        "file.session_save" => "save",
        "file.export_excel" | "file.export_csv" => "export",
        "edit.copy" | "tools.copy_cells" => "copy",
        "tools.find" => "find",
        "tools.collapse_groups" => "collapse",
        "tools.expand_groups" => "expand",
        "tools.select_column_values"
        | "tools.select_first_row"
        | "tools.select_last_row"
        | "tools.select_first_column"
        | "tools.select_last_column" => "select",
        "tools.tag" | "tools.next_tagged" => "tag",
        "tools.go_to_line" => "goto",
        "tools.clear_filters" | "tools.clear_groups" => "clear",
        "tools.apply_value_filter" => "filter",
        "tools.datetime_format" | "tools.global_format_rules" => "rules",
        "tools.font" | "tools.font_size" => "font",
        "tools.reset_columns" => "reset",
        "tools.skin_system" | "tools.skin_light" | "tools.skin_dark" => "skins",
        "tools.show_details" => "details",
        "tabs.close_tab" | "tabs.close_all" => "clear",
        "view.messages" => "messages",
        "view.plugins" => "plugins",
        "help.quick_help" => "help",
        "help.legend" => "rules",
        "help.about" => "about",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_glyph_draws_something_at_36_pixels() {
        for g in GLYPHS {
            let p = rgba(g).unwrap_or_else(|| panic!("{g}"));
            assert_eq!(p.len(), 36 * 36 * 4, "{g}");
            assert!(p.chunks(4).any(|px| px[3] != 0), "{g} is blank");
        }
        assert!(rgba("nope").is_none());
    }

    #[test]
    fn every_mapped_item_has_a_glyph() {
        for id in [
            "file.open",
            "file.reopen",
            "file.session_open",
            "file.session_save",
            "file.export_excel",
            "file.export_csv",
            "edit.copy",
            "tools.copy_cells",
            "tools.find",
            "tools.collapse_groups",
            "tools.global_format_rules",
            "tools.select_first_row",
            "tools.tag",
            "tools.go_to_line",
            "tools.clear_filters",
            "tools.datetime_format",
            "tools.font",
            "tools.font_size",
            "tools.skin_dark",
            "tools.reset_columns",
            "tools.show_details",
            "tabs.close_tab",
            "view.messages",
            "view.plugins",
            "help.about",
        ] {
            assert!(glyph_for(id).is_some_and(|g| GLYPHS.contains(&g)), "{id}");
        }
        assert_eq!(glyph_for("tools.multiline_tabs"), None); // checkmark items take no icon
    }
}
