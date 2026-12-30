// Dither Press screens and geometry adapted from Aridlin Recovery's
// dither-press/{dumbass,fields,instruments}.py. All painting is in logical px.
use gtk::{
    cairo::{Antialias, Context, Format, ImageSurface},
    gdk_pixbuf::Pixbuf,
    glib,
    prelude::*,
};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::LazyLock;
const BG: u32 = 0x031c10;
const DARK: u32 = 0x092c1a;
const LINE: u32 = 0x216c41;
const MINT: u32 = 0xabcbab;
const LEAF: u32 = 0x86ee76;
const CREAM: u32 = 0xf4f1d9;
const BAYER: [usize; 64] = [
    0, 32, 8, 40, 2, 34, 10, 42, 48, 16, 56, 24, 50, 18, 58, 26, 12, 44, 4, 36, 14, 46, 6, 38, 60,
    28, 52, 20, 62, 30, 54, 22, 3, 35, 11, 43, 1, 33, 9, 41, 51, 19, 59, 27, 49, 17, 57, 25, 15,
    47, 7, 39, 13, 45, 5, 37, 63, 31, 55, 23, 61, 29, 53, 21,
];
const BAND: [usize; 8] = [0, 4, 2, 6, 1, 5, 3, 7];
const BARS: [usize; 8] = [4, 6, 8, 1, 2, 5, 7, 3];
const CHECKS: usize = 0;
const HORIZONTAL: usize = 1;
const VERTICAL: usize = 2;
const RISING: usize = 3;
const FALLING: usize = 4;
const DOTS: usize = 5;

static RANK: LazyLock<[[usize; 64]; 6]> = LazyLock::new(|| {
    std::array::from_fn(|family| {
        let mut indices: [usize; 64] = std::array::from_fn(|i| i);
        indices.sort_by_key(|&i| {
            let (x, y) = (i % 8, i / 8);
            let phase = (y + 2 * (x / 2)) % 8;
            let score = match family {
                CHECKS => (x / 2 + y / 2) % 2,
                HORIZONTAL => BARS[y],
                VERTICAL => (BAND[x] + 3 * usize::from(phase >= 5)) * 8 + phase,
                RISING => BAND[(x + y) % 8],
                FALLING => BAND[(x + 8 - y) % 8],
                _ => (2 * (x % 4)).abs_diff(3).pow(2) + (2 * (y % 4)).abs_diff(3).pow(2),
            };
            (score, if family == VERTICAL { i } else { BAYER[i] })
        });
        let mut out = [0; 64];
        for (n, i) in indices.into_iter().enumerate() {
            out[i] = n;
        }
        out
    })
});
fn png(bytes: &'static [u8]) -> Pixbuf {
    Pixbuf::from_read(std::io::Cursor::new(bytes)).unwrap()
}
thread_local! {
 static MASKS:Vec<ImageSurface>=(0..54).map(|k|{
 let mut surface=ImageSurface::create(Format::A8,8,8).unwrap();
 {let mut d=surface.data().unwrap();for i in 0..64{d[i]=if RANK[k/9][i]<(k%9)*8{255}else{0};}}
 surface
 }).collect();
 static FOLD:Pixbuf=png(include_bytes!("../art/press_fold.png"));
 static MAST:Pixbuf=png(include_bytes!("../art/press_mast.png"));
 static RULE:Pixbuf=png(include_bytes!("../art/press_rule.png"));
 static TRACK:Pixbuf=png(include_bytes!("../art/press_track.png"));
}
fn ink(c: &Context, rgb: u32, alpha: f64) {
    let channel = |n: u32| f64::from((rgb >> n) & 255) / 255.;
    c.set_source_rgba(channel(16), channel(8), channel(0), alpha);
}
fn rect(c: &Context, x: f64, y: f64, w: f64, h: f64) {
    c.rectangle(x, y, w, h);
    let _ = c.fill();
}
fn shape(c: &Context, points: &[(f64, f64)]) {
    c.move_to(points[0].0, points[0].1);
    for &(x, y) in &points[1..] {
        c.line_to(x, y);
    }
}
fn tile(c: &Context, x: i32, y: i32, f: usize, d: usize) {
    if d == 0 {
        return;
    }
    MASKS.with(|m| {
        let _ = c.mask_surface(&m[f * 9 + d.min(8)], x as f64, y as f64);
    });
}
fn stamp(c: &Context, p: &Pixbuf, x: f64, y: f64, opacity: f64) {
    c.set_source_pixbuf(p, x, y);
    let _ = c.paint_with_alpha(opacity);
}
fn dots(c: &Context, x: i32, y: i32, w: i32, h: i32, alpha: f64) {
    ink(c, LEAF, alpha);
    for j in (0..h).step_by(8) {
        for i in (0..w).step_by(8) {
            let d = (5. * (i as f64 + 0.42 * j as f64) / w as f64).round() as usize;
            tile(c, x + i, y + j, DOTS, d.min(7));
        }
    }
}
#[derive(Clone, Copy, PartialEq)]
pub enum Style {
    Header,
    Paper,
    Hero,
    Field,
    Panel,
    Key,
    FollowUp,
    Tool,
    Primary,
    Project,
    Danger,
}
fn paint(c: &Context, width: i32, height: i32, style: Style, flags: gtk::StateFlags, phase: i32) {
    use Style::*;
    let (w, h) = (width as f64, height as f64);
    c.set_antialias(Antialias::None);
    c.set_line_width(1.);
    let hot = flags.intersects(gtk::StateFlags::PRELIGHT);
    let focused = flags.intersects(gtk::StateFlags::FOCUS_WITHIN | gtk::StateFlags::FOCUSED);
    let down = flags.contains(gtk::StateFlags::ACTIVE);
    let enabled = !flags.contains(gtk::StateFlags::INSENSITIVE);
    match style {
        Header | Paper => {
            ink(c, BG, 1.);
            let _ = c.paint();
            if style == Header {
                dots(c, width - 380, 0, 380, 64, 0.22);
                ink(c, LEAF, 1.);
                for x in [24., 33., 42.] {
                    shape(c, &[(x, 26.), (x + 8., 9.), (x + 14., 9.), (x + 6., 26.)]);
                    let _ = c.fill();
                }
                ink(c, LINE, 1.);
                shape(
                    c,
                    &[
                        (22., h - 1.),
                        (w * 0.26, h - 1.),
                        (w * 0.26 + 15., h - 9.),
                        (w - 22., h - 9.),
                    ],
                );
                let _ = c.stroke();
            } else {
                let _ = c.save();
                c.translate(366., h);
                c.rotate(std::f64::consts::PI);
                dots(c, 0, 0, 366, 95, 0.2);
                let _ = c.restore();
                let _ = c.save();
                shape(c, &[(10., 0.), (188., 0.), (10., 108.)]);
                c.clip();
                FOLD.with(|p| stamp(c, p, 0., 0., 0.22));
                let _ = c.restore();
                ink(c, LINE, 1.);
                rect(c, 24., h - 27., w - 48., 1.);
                RULE.with(|p| {
                    stamp(c, p, w - 202., h - 31., 1.);
                    stamp(c, p, w - 113., h - 31., 1.);
                });
            }
            TRACK.with(|p| {
                for x in [0., w - 10.] {
                    let _ = c.save();
                    c.rectangle(x, 0., 10., h);
                    c.clip();
                    c.set_source_pixbuf(p, x, 0.);
                    c.source().set_extend(gtk::cairo::Extend::Repeat);
                    let _ = c.paint_with_alpha(0.55);
                    let _ = c.restore();
                }
            });
        }
        Hero => {
            let _ = c.save();
            let x = (w - 360.).max(306.);
            c.rectangle(x, 0., w - x, h);
            c.clip();
            FOLD.with(|p| stamp(c, p, w - 360., -42., 1.));
            let start = x as i32;
            for j in (0..height).step_by(8) {
                for i in (0..104).step_by(8) {
                    ink(c, BG, 1.);
                    tile(c, start + i, j, VERTICAL, 8 - (i / 13) as usize);
                }
            }
            let _ = c.restore();
        }
        Project => {
            let fill = if down { CREAM } else { LEAF };
            ink(c, fill, 1.);
            shape(c, &[(0., h), (18., 0.), (w, 0.), (w, h)]);
            let _ = c.fill();
            let _ = c.save();
            shape(c, &[(w * 0.58, h), (w * 0.58 + 65., 0.), (w, 0.), (w, h)]);
            c.clip();
            MAST.with(|p| stamp(c, p, w - 288., 0., if hot || focused { 1. } else { 0.87 }));
            let _ = c.restore();
        }
        Tool => {
            let on = flags.contains(gtk::StateFlags::CHECKED);
            let lit = on || down || focused;
            let edge = if on || (enabled && (hot || lit)) {
                LEAF
            } else {
                0x489756
            };
            let fill = if down {
                CREAM
            } else if lit {
                LEAF
            } else if hot && enabled {
                0x195533
            } else if enabled {
                0x103922
            } else {
                DARK
            };
            shape(
                c,
                &[
                    (0.5, 0.5),
                    (w - 8.5, 0.5),
                    (w - 0.5, 8.5),
                    (w - 0.5, h - 0.5),
                    (6.5, h - 0.5),
                    (0.5, h - 6.5),
                ],
            );
            c.close_path();
            ink(c, fill, 1.);
            let _ = c.fill_preserve();
            ink(c, edge, if enabled || on { 1. } else { 0.43 });
            let _ = c.stroke_preserve();
            c.clip();
            ink(
                c,
                if lit { BG } else { edge },
                if enabled || on { 0.67 } else { 0.29 },
            );
            for j in (0..height).step_by(8) {
                tile(c, width - 7, j, RISING, 3);
            }
            rect(c, 1., 1., 3., (h * 0.32).round());
            rect(c, w - 14., h - 2., 14., 2.);
            if on {
                rect(c, 6., h - 3., w - 13., 2.);
            }
        }
        Key | FollowUp | Primary | Danger => {
            let z = (h / 4.).min(18.);
            let high = enabled && (focused || style == Primary || down);
            let accent = if style == Danger { 0xff9281 } else { LEAF };
            let fill = if down {
                CREAM
            } else if high {
                accent
            } else if hot && enabled {
                0x155835
            } else if style == FollowUp {
                if enabled { 0x103922 } else { BG }
            } else {
                DARK
            };
            shape(
                c,
                &[
                    (0.5, 0.5),
                    (w - z - 0.5, 0.5),
                    (w - 0.5, z),
                    (w - 0.5, h - 0.5),
                    (0.5, h - 0.5),
                ],
            );
            c.close_path();
            ink(c, fill, 1.);
            let _ = c.fill_preserve();
            ink(
                c,
                if enabled && (hot || high || style == FollowUp) {
                    accent
                } else {
                    LINE
                },
                1.,
            );
            let _ = c.stroke_preserve();
            c.clip();
            let band = (width / 4).min(60);
            // Keep the paired composer keys legible against the field even
            // before a draft is ready. Dim the screen along with the text.
            if enabled || style == FollowUp {
                ink(
                    c,
                    if high { BG } else { accent },
                    if !enabled {
                        0.22
                    } else if high {
                        0.25
                    } else {
                        0.39
                    },
                );
                for j in (0..height).step_by(8) {
                    for i in (0..band).step_by(8) {
                        tile(
                            c,
                            width - band + i,
                            j,
                            if i + 10 >= band {
                                VERTICAL
                            } else if high {
                                DOTS
                            } else {
                                RISING
                            },
                            (1 + i * 5 / band.max(1)) as usize,
                        );
                    }
                }
            }
        }
        Field | Panel => {
            let z = if style == Panel { 14. } else { 10. };
            shape(
                c,
                &[
                    (0.5, 0.5),
                    (w - z, 0.5),
                    (w - 0.5, z),
                    (w - 0.5, h - 0.5),
                    (z, h - 0.5),
                    (0.5, h - z),
                ],
            );
            c.close_path();
            ink(c, if style == Field { DARK } else { 0x062416 }, 1.);
            let _ = c.fill_preserve();
            ink(
                c,
                if focused {
                    LEAF
                } else if hot {
                    MINT
                } else {
                    LINE
                },
                1.,
            );
            let _ = c.stroke_preserve();
            c.clip();
            ink(c, LEAF, if focused { 1. } else { 0.66 });
            rect(c, 1., 1., 3., (h / 2.).min(18.));
            rect(c, w - 27., h - 3., 24., 2.);
            if style == Panel {
                ink(c, LINE, 0.44);
                for j in (0..height.min(2048)).step_by(8) {
                    for i in (0..24).step_by(8) {
                        let u = i as f64 / 24.;
                        let v = j as f64 / h;
                        let flow = 0.22 * (5. * v - 3. * u).sin() + 0.1 * (10. * v + 5. * u).sin();
                        let b = (u - 1.12 + flow).hypot(v - 0.68) * 8.;
                        let level = (7. * (0.53 + 0.47 * (3.1 * b).cos()) * u.powf(0.8)).round();
                        tile(
                            c,
                            width - 24 + i,
                            j,
                            [RISING, DOTS, FALLING, CHECKS][(b / 2.) as usize % 4],
                            level as usize,
                        );
                    }
                }
            } else {
                for i in 0..16.min(width / 12) {
                    let d = if (i - phase).abs() < 2 {
                        8
                    } else {
                        (6 - i / 2).max(1)
                    } as usize;
                    tile(c, width - 12 - i * 8, -3, RISING, d);
                    tile(c, 10 + i * 8, height - 5, DOTS, d);
                }
            }
        }
    }
}
// The native child owns sizing, focus, selection, IME and pointer input.
// Only the backing plate is repainted when its state changes.
pub fn plate(
    content: &impl IsA<gtk::Widget>,
    watch: &impl IsA<gtk::Widget>,
    style: Style,
) -> gtk::Overlay {
    let stack = gtk::Overlay::new();
    let area = gtk::DrawingArea::new();
    area.set_can_target(false);
    let phase = Rc::new(Cell::new(-8i32));
    let value = phase.clone();
    let weak = watch.as_ref().downgrade();
    area.set_draw_func(move |_, c, w, h| {
        let state = weak
            .upgrade()
            .map(|s| s.state_flags())
            .unwrap_or_else(gtk::StateFlags::empty);
        paint(c, w, h, style, state, value.get());
    });
    stack.set_child(Some(&area));
    stack.add_overlay(content);
    stack.set_measure_overlay(content, true);
    if !matches!(style, Style::Header | Style::Paper | Style::Hero) {
        let a = area.downgrade();
        watch.connect_state_flags_changed(move |obj, old| {
            let Some(a) = a.upgrade() else {
                return;
            };
            a.queue_draw();
            let focus = gtk::StateFlags::FOCUS_WITHIN | gtk::StateFlags::PRELIGHT;
            if style == Style::Field
                && !old.intersects(focus)
                && obj.state_flags().intersects(focus)
                && phase.get() < 0
            {
                let p = phase.clone();
                p.set(0);
                let weak = a.downgrade();
                glib::timeout_add_local(std::time::Duration::from_millis(24), move || {
                    let Some(a) = weak.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    a.queue_draw();
                    p.set(p.get() + 1);
                    if p.get() >= 10 {
                        p.set(-8);
                        glib::ControlFlow::Break
                    } else {
                        glib::ControlFlow::Continue
                    }
                });
            }
        });
    }
    stack
}

pub fn composer_plate(content: &gtk::Box, prompt: &gtk::TextView) -> gtk::Overlay {
    let shell = plate(content, prompt, Style::Field);
    // The transparent text view can leave one-pixel caret fragments above and
    // below the glyphs on partial repaints. Redraw the Cairo backing plate
    // when the caret moves, leaving blinking and editing to GTK.
    if let Some(background) = shell.child() {
        let background = background.downgrade();
        prompt.buffer().connect_cursor_position_notify(move |_| {
            if let Some(background) = background.upgrade() {
                background.queue_draw();
            }
        });
    }
    shell
}

pub fn key(button: &gtk::Button, inner: &impl IsA<gtk::Widget>, style: Style) {
    button.add_css_class("press-key");
    if style == Style::Primary {
        button.add_css_class("primary");
    }
    if style == Style::Danger {
        button.add_css_class("danger");
    }
    button.set_child(Some(&plate(inner, button, style)));
}
pub fn tool(button: &gtk::Button, inner: &impl IsA<gtk::Widget>) {
    button.add_css_class("composer-tool");
    let child = plate(inner, button, Style::Tool);
    child.set_size_request(38, 34);
    button.set_child(Some(&child));
}

pub fn meter() -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(80);
    area.set_content_height(10);
    area.set_valign(gtk::Align::Center);
    let phase = Rc::new(Cell::new(0));
    let at = phase.clone();
    area.set_draw_func(move |_, c, w, h| {
        ink(c, DARK, 1.);
        rect(c, 0., 0., w as f64, h as f64);
        ink(c, LEAF, 1.);
        for i in 0..10i32 {
            let dist = (i - at.get()).abs().min(7);
            tile(c, 8 * i, 1, RISING, (8 - dist) as usize);
        }
    });
    let tick = Rc::new(Cell::new(None::<gtk::TickCallbackId>));
    area.connect_visible_notify(move |a| {
        if let Some(id) = tick.take() {
            id.remove();
        }
        if !a.is_visible() {
            return;
        }
        let phase = phase.clone();
        tick.set(Some(a.add_tick_callback(move |a, clock| {
            let n = ((clock.frame_time() / 75_000) % 18) as i32;
            let n = n.min(18 - n);
            if n != phase.replace(n) {
                a.queue_draw();
            }
            glib::ControlFlow::Continue
        })));
    });
    area
}

#[cfg(test)]
mod tests {
    use super::*;
    // Bitmaps from Recovery's dither-press/dumbass.py, in screen order.
    #[test]
    fn matches_recovery_bitmaps() {
        let reference: [u64; 54] = [
            0x0,
            0x44001100440011,
            0x8844221188442211,
            0x88cc223388cc2233,
            0xcccc3333cccc3333,
            0xccdd3377ccdd3377,
            0xeeddbb77eeddbb77,
            0xeeffbbffeeffbbff,
            0xffffffffffffffff,
            0x0,
            0xff000000,
            0xffff000000,
            0xff0000ffff000000,
            0xff0000ffff0000ff,
            0xff00ffffff0000ff,
            0xff00ffffff00ffff,
            0xffffffffff00ffff,
            0xffffffffffffffff,
            0x0,
            0x10101101010101,
            0x1414101101450515,
            0x1555515141450517,
            0x1555517353571717,
            0x357d757757571737,
            0x7d7d757757df5f7f,
            0x7ffff7f7d7df7f7f,
            0xffffffffffffffff,
            0x0,
            0x204081020408001,
            0x2244881122448811,
            0x2a54a851a2458a15,
            0xaa55aa55aa55aa55,
            0xae5dba75ead5ab57,
            0xeeddbb77eeddbb77,
            0xfefdfbf7efdfbf7f,
            0xffffffffffffffff,
            0x0,
            0x8040201008040201,
            0x8844221188442211,
            0x8a45a251a8542a15,
            0xaa55aa55aa55aa55,
            0xabd5ea75ba5dae57,
            0xbbddee77bbddee77,
            0xbfdfeff7fbfdfe7f,
            0xffffffffffffffff,
            0x0,
            0x44220000442200,
            0x66660000666600,
            0x77664400776644,
            0x2277ee442277ee44,
            0x22ffee6622ffee66,
            0x66ffff6666ffff66,
            0xeeffff77eeffff77,
            0xffffffffffffffff,
        ];
        for (i, expected) in reference.iter().enumerate() {
            let bits = RANK[i / 9].iter().enumerate().fold(0u64, |acc, (j, rank)| {
                acc | (u64::from(*rank < (i % 9) * 8) << j)
            });
            assert_eq!(bits, *expected);
        }
    }

    #[test]
    fn all_screens_have_nine_exact_coverages() {
        for ranks in RANK.iter() {
            for d in 0..9 {
                assert_eq!(ranks.iter().filter(|&&n| n < d * 8).count(), d * 8);
            }
        }
    }
}
