//! Dither Press cutouts. A 14-pixel face leaves one pixel of breathing room
//! on a 16-pixel grid. The ink always follows GTK's current foreground.
use gtk::{cairo, prelude::*};

pub fn button(name: &str) -> gtk::Button {
    let b = gtk::Button::new();
    b.add_css_class("image-button");
    b.set_child(Some(&icon(name)));
    b
}

pub fn icon(name: &str) -> gtk::DrawingArea {
    let rows = glyph(name);
    let area = gtk::DrawingArea::new();
    area.set_content_width(16);
    area.set_content_height(16);
    area.set_halign(gtk::Align::Center);
    area.set_valign(gtk::Align::Center);
    area.set_can_target(false);
    area.add_css_class("press-icon");
    if name.starts_with("product-") {
        area.add_css_class("product-icon");
    }
    area.connect_state_flags_changed(|w, _| w.queue_draw());
    area.set_draw_func(move |w, cr, width, height| {
        let color = w.color();
        cr.set_source_rgba(
            color.red().into(),
            color.green().into(),
            color.blue().into(),
            color.alpha().into(),
        );
        // A GTK recording surface may report a device scale of one. Use the
        // real output scale and the widget's phase within the native instead.
        let native = w.native();
        let scale = native
            .as_ref()
            .and_then(|n| n.surface())
            .map_or_else(|| f64::from(w.scale_factor()), |s| s.scale());
        let origin = native
            .and_then(|n| w.compute_point(&n, &gtk::graphene::Point::new(0., 0.)))
            .map_or([0., 0.], |p| [f64::from(p.x()), f64::from(p.y())]);
        let size = f64::from(width.min(height).min(16));
        let x = grid(width, size, scale, origin[0]);
        let y = grid(height, size, scale, origin[1]);
        draw(cr, &rows, &x, &y);
    });
    area
}

type Glyph = [u16; 16];
type Grid = [f64; 17];

fn grid(extent: i32, size: f64, scale: f64, origin: f64) -> Grid {
    let start = origin + (f64::from(extent) - size) * 0.5;
    std::array::from_fn(|i| ((start + i as f64 * size / 16.) * scale).round() / scale - origin)
}

fn draw(cr: &cairo::Context, rows: &Glyph, x: &Grid, y: &Grid) {
    cr.set_antialias(cairo::Antialias::None);
    for (i, &row) in rows.iter().enumerate() {
        let mut bits = u32::from(row);
        while bits != 0 {
            let start = bits.trailing_zeros() as usize;
            let end = start + (bits >> start).trailing_ones() as usize;
            cr.rectangle(x[start], y[i], x[end] - x[start], y[i + 1] - y[i]);
            bits &= u32::MAX << end;
        }
    }
    let _ = cr.fill();
}

// The compiler checks every row's width. Pack once at widget creation, never
// while drawing. The lowest bit corresponds to the leftmost column.
fn stamp<const N: usize>(rows: [&[u8; 14]; N]) -> Glyph {
    let mut mask = [0; 16];
    for (i, row) in rows.iter().enumerate() {
        for (j, &pixel) in row.iter().enumerate() {
            if pixel == b'#' {
                mask[(16 - N) / 2 + i] |= 2 << j;
            }
        }
    }
    mask
}

fn glyph(name: &str) -> Glyph {
    match name {
        "bookmark" | "bookmark-filled" => {
            let mut rows = stamp([
                b"..##########..",
                b"..##########..",
                b"..##......##..",
                b"..##......##..",
                b"..##......##..",
                b"..##......##..",
                b"..##......##..",
                b"..##......##..",
                b"..##..##..##..",
                b"..##.####.##..",
                b"..####..####..",
                b"..###....###..",
                b"..##......##..",
            ]);
            if name == "bookmark-filled" {
                for row in &mut rows[3..11] {
                    *row |= 0b111111 << 5
                }
            }
            rows
        }
        "chat-muted" => stamp([
            b"##....##......",
            b"###..####.....",
            b".###..#####...",
            b"..###....###..",
            b"...###....##..",
            b"..#.###...##..",
            b"..##.###..##..",
            b"..##..###..#..",
            b"..##...###....",
            b".##.....###...",
            b".#######.###..",
            b".########.###.",
            b".....####..###",
            b"......##....##",
        ]),
        "goal" => stamp([
            b"..########....",
            b".##########...",
            b".##....######.",
            b".##.....#####.",
            b".##........##.",
            b".#######...##.",
            b".############.",
            b".##...#######.",
            b".##.....####..",
            b".##...........",
            b".##...........",
            b".##...........",
            b".##...........",
            b".##...........",
        ]),
        "workspace-tree" => stamp([
            b"#######.......",
            b"#######.......",
            b"..##..........",
            b"..##...#######",
            b"..###########.",
            b"..##...#######",
            b"..##..........",
            b"..##..........",
            b"..##...#######",
            b"..###########.",
            b".......#######",
        ]),
        "product-codex" => stamp([
            b"##............",
            b"###...........",
            b".###..........",
            b"..###.........",
            b"...###........",
            b"....###.......",
            b"....###.......",
            b"...###........",
            b"..###.........",
            b".###..........",
            b"###....#######",
            b"##.....#######",
        ]),
        "product-chat" => stamp([
            b"..############",
            b".#############",
            b"###.........##",
            b"##..........##",
            b"##..........##",
            b"##.##.##.##.##",
            b"##.##.##.##.##",
            b"##..........##",
            b"##.........###",
            b"#############.",
            b"############..",
            b".####.........",
            b".###..........",
            b".##...........",
        ]),
        "sidebar-show-symbolic" => stamp([
            b"##############",
            b"##############",
            b"##..##......##",
            b"##..##......##",
            b"##..##......##",
            b"##..##......##",
            b"##..##......##",
            b"##..##......##",
            b"##..##......##",
            b"##..##......##",
            b"##############",
            b"##############",
        ]),
        "go-up-symbolic" => stamp([
            b"......##......",
            b".....####.....",
            b"....######....",
            b"...###..###...",
            b"..###....###..",
            b".###......###.",
            b".##........##.",
            b"..............",
        ]),
        "go-down-symbolic" => {
            let mut rows = glyph("go-up-symbolic");
            rows.reverse();
            rows
        }
        "go-next-symbolic" => stamp([
            b"..............",
            b"....##........",
            b"....###.......",
            b".....###......",
            b"......###.....",
            b".......###....",
            b"........###...",
            b"........###...",
            b".......###....",
            b"......###.....",
            b".....###......",
            b"....###.......",
            b"....##........",
            b"..............",
        ]),
        "go-previous-symbolic" => glyph("go-next-symbolic").map(u16::reverse_bits),
        "expand-draft" => stamp([
            b"........######",
            b"........######",
            b"...........###",
            b"..........####",
            b".........##.##",
            b"........##..##",
            b"..............",
            b"..............",
            b"##..##........",
            b"##.##.........",
            b"####..........",
            b"###...........",
            b"######........",
            b"######........",
        ]),
        "list-add-symbolic" => stamp([
            b"..............",
            b"......##......",
            b"......##......",
            b"......##......",
            b"......##......",
            b"......##......",
            b".############.",
            b".############.",
            b"......##......",
            b"......##......",
            b"......##......",
            b"......##......",
            b"......##......",
            b"..............",
        ]),
        "window-close-symbolic" => stamp([
            b"..##......##..",
            b"..###....###..",
            b"...###..###...",
            b"....######....",
            b".....####.....",
            b".....####.....",
            b"....######....",
            b"...###..###...",
            b"..###....###..",
            b"..##......##..",
        ]),
        "user-trash-symbolic" => stamp([
            b"....######....",
            b"....##..##....",
            b"##############",
            b"##############",
            b".##........##.",
            b".##.##..##.##.",
            b".##.##..##.##.",
            b".##.##..##.##.",
            b".##.##..##.##.",
            b".##.##..##.##.",
            b".##.##..##.##.",
            b".##........##.",
            b".############.",
            b"..##########..",
        ]),
        "view-refresh-symbolic" => stamp([
            b"....######..##",
            b"..#########.##",
            b".###.....#####",
            b".##.......####",
            b"##......######",
            b"##......######",
            b"##............",
            b"##............",
            b"##..........##",
            b"##..........##",
            b".##........##.",
            b".###......###.",
            b"..##########..",
            b"....######....",
        ]),
        "edit-undo-symbolic" => stamp([
            b"....##........",
            b"...###........",
            b"..###.........",
            b".###..........",
            b"############..",
            b"#############.",
            b".###.......###",
            b"..###.......##",
            b"...###......##",
            b"....##......##",
            b"...........###",
            b".......######.",
            b".......#####..",
        ]),
        "edit-redo-symbolic" => glyph("edit-undo-symbolic").map(u16::reverse_bits),
        "edit-copy-symbolic" => stamp([
            b"##########....",
            b"##########....",
            b"##......##....",
            b"##............",
            b"##..##########",
            b"##..##########",
            b"##..##......##",
            b"##..##......##",
            b"##..##......##",
            b"##..##......##",
            b"....##......##",
            b"....##......##",
            b"....##########",
            b"....##########",
        ]),
        "document-open-symbolic" | "folder-symbolic" => stamp([
            b"######........",
            b"#######.......",
            b"##...#########",
            b"##....########",
            b"##..........##",
            b"##..........##",
            b"##..........##",
            b"##..........##",
            b"##..........##",
            b"##..........##",
            b"##############",
            b"##############",
        ]),
        "document-new-symbolic" => stamp([
            b".########.....",
            b".#########....",
            b".##....####...",
            b".##....#####..",
            b".##....######.",
            b".##........##.",
            b".##...##...##.",
            b".##...##...##.",
            b".##.######.##.",
            b".##.######.##.",
            b".##...##...##.",
            b".##...##...##.",
            b".############.",
            b".############.",
        ]),
        "document-edit-symbolic" => stamp([
            b"..........##..",
            b".........####.",
            b"........######",
            b".......#.####.",
            b"......###.##..",
            b".....#####....",
            b"....#####.....",
            b"...#####......",
            b"..#####.......",
            b".#####........",
            b".####.........",
            b"####....######",
            b"###.....######",
            b"#.............",
        ]),
        "text-x-generic-symbolic" => stamp([
            b".########.....",
            b".#########....",
            b".##....####...",
            b".##....#####..",
            b".##....######.",
            b".##........##.",
            b".##.######.##.",
            b".##.######.##.",
            b".##........##.",
            b".##.####...##.",
            b".##.####...##.",
            b".##........##.",
            b".############.",
            b".############.",
        ]),
        "mail-attachment-symbolic" => stamp([
            b".......####...",
            b"......######..",
            b".....##...###.",
            b"....##.##..##.",
            b"...##.####.##.",
            b"..##.##.##.##.",
            b".##.##.##.##..",
            b"##.##.##.##...",
            b"##.####.##....",
            b"##..##.##.....",
            b"###...##......",
            b".######.......",
            b"..####........",
        ]),
        "avatar-default-symbolic" => stamp([
            b".....####.....",
            b"....######....",
            b"...###..###...",
            b"...##....##...",
            b"...##....##...",
            b"...###..###...",
            b"....######....",
            b".....####.....",
            b"..............",
            b"...########...",
            b"..##########..",
            b".###......###.",
            b"###........###",
            b"##..........##",
        ]),
        "preferences-system-symbolic" => stamp([
            b".....####.....",
            b".....####.....",
            b".##.######.##.",
            b"##############",
            b".####....####.",
            b"..##..##..##..",
            b".###.####.###.",
            b".###.####.###.",
            b"..##..##..##..",
            b".####....####.",
            b"##############",
            b".##.######.##.",
            b".....####.....",
            b".....####.....",
        ]),
        "image-x-generic-symbolic" => stamp([
            b"##############",
            b"##############",
            b"##..........##",
            b"##.##.......##",
            b"##.##....#..##",
            b"##......###.##",
            b"##..#..#######",
            b"##.###########",
            b"##############",
            b"##############",
            b"##############",
            b"##############",
        ]),
        "audio-x-generic-symbolic" => stamp([
            b"..........###.",
            b"......#######.",
            b"....#########.",
            b"....#####..##.",
            b"....##.....##.",
            b"....##.....##.",
            b"....##.....##.",
            b"....##...####.",
            b"....##..#####.",
            b"..####..#####.",
            b".#####...###..",
            b".#####........",
            b".####.........",
            b"..##..........",
        ]),
        "video-x-generic-symbolic" => stamp([
            b"#########.....",
            b"##########..##",
            b"##......##.###",
            b"##......######",
            b"##......###.##",
            b"##......###.##",
            b"##......######",
            b"##......##.###",
            b"##########..##",
            b"#########.....",
        ]),
        "web-browser-symbolic" | "globe" => stamp([
            b"....######....",
            b"..##########..",
            b".###.#..#.###.",
            b".##.##..##.##.",
            b"##..##..##..##",
            b"##..##..##..##",
            b"##############",
            b"##############",
            b"##..##..##..##",
            b"##..##..##..##",
            b".##.##..##.##.",
            b".###.#..#.###.",
            b"..##########..",
            b"....######....",
        ]),
        "zoom-in-symbolic" | "zoom-out-symbolic" => {
            let mut lens = glyph("edit-find-symbolic");
            for row in &mut lens[5..7] {
                *row |= 0b111111 << 3;
            }
            if name == "zoom-in-symbolic" {
                for row in &mut lens[3..9] {
                    *row |= 0b11 << 5;
                }
            }
            lens
        }
        "zoom-original-symbolic" | "edit-find-symbolic" => stamp([
            b"...####.......",
            b".########.....",
            b".##....##.....",
            b"##......##....",
            b"##......##....",
            b"##......##....",
            b"##......##....",
            b".##....##.....",
            b".#########....",
            b"...####.###...",
            b".........###..",
            b"..........###.",
            b"...........###",
            b"............##",
        ]),
        _ => glyph("text-x-generic-symbolic"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_snapping_preserves_solid_ink_at_fractional_scales() {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let origin = 2.25;
            let grid = grid(16, 16., scale, origin);
            let edge = |i: usize| (grid[i] + origin) * scale;
            for i in 0..=16 {
                assert!((edge(i) - edge(i).round()).abs() < 1e-8);
                if i > 0 {
                    assert!(edge(i) - edge(i - 1) > 0.99);
                }
            }

            let rows = glyph("product-chat");
            let mut surface = cairo::ImageSurface::create(cairo::Format::A8, 48, 48).unwrap();
            let cr = cairo::Context::new(&surface).unwrap();
            cr.scale(scale, scale);
            cr.translate(origin, origin);
            draw(&cr, &rows, &grid, &grid);
            drop(cr);
            let pixels = surface.data().unwrap();
            for (y, row) in rows.iter().enumerate() {
                for x in 0..16 {
                    let expected = if row & (1 << x) != 0 { 255 } else { 0 };
                    for py in edge(y).round() as usize..edge(y + 1).round() as usize {
                        for px in edge(x).round() as usize..edge(x + 1).round() as usize {
                            assert_eq!(pixels[py * 48 + px], expected);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn product_glyphs_and_zoom_states_are_distinct() {
        assert_ne!(glyph("product-chat"), glyph("product-codex"));
        let zoom_in = glyph("zoom-in-symbolic");
        let zoom_out = glyph("zoom-out-symbolic");
        assert_ne!(zoom_in, zoom_out);
        assert_ne!(zoom_out, glyph("edit-find-symbolic"));
    }
}
