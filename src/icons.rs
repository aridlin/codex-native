//! Native outlines on a 16-unit square. Render at the output resolution.
//! Geometry follows the foreground, including pressed and disabled states.
use gtk::{
    cairo::{self, Context},
    prelude::*,
};
use std::f64::consts::{PI, TAU};

pub fn button(name: &str) -> gtk::Button {
    let b = gtk::Button::new();
    b.add_css_class("image-button");
    b.set_child(Some(&icon(name)));
    b
}
pub fn icon(name: &str) -> gtk::DrawingArea {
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
    let name = name.to_owned();
    area.connect_state_flags_changed(|w, _| w.queue_draw());
    area.set_draw_func(move |w, c, width, height| {
        let color = w.color();
        c.set_source_rgba(
            color.red().into(),
            color.green().into(),
            color.blue().into(),
            color.alpha().into(),
        );
        let size = width.min(height).min(16) as f64;
        c.translate((width as f64 - size) * 0.5, (height as f64 - size) * 0.5);
        c.scale(size / 16., size / 16.);
        draw(c, &name);
    });
    area
}
pub(crate) fn product_at(c: &Context, chat: bool, x: f64, y: f64) {
    let _ = c.save();
    c.translate(x, y);
    draw(
        c,
        if chat {
            "product-chat"
        } else {
            "product-codex"
        },
    );
    let _ = c.restore();
}
fn draw(c: &Context, name: &str) {
    let _ = c.save();
    c.set_antialias(cairo::Antialias::Best);
    c.set_line_width(1.55);
    c.set_line_cap(cairo::LineCap::Round);
    c.set_line_join(cairo::LineJoin::Round);
    let path = |pts: &[(f64, f64)]| {
        c.move_to(pts[0].0, pts[0].1);
        for &(x, y) in &pts[1..] {
            c.line_to(x, y);
        }
    };
    let line = |x, y, u, v| path(&[(x, y), (u, v)]);
    let circle = |x, y, r| {
        c.new_sub_path();
        c.arc(x, y, r, 0., TAU);
    };
    let plus = |x, y, r| {
        line(x - r, y, x + r, y);
        line(x, y - r, x, y + r);
    };
    let flip = || {
        c.translate(16., 0.);
        c.scale(-1., 1.);
    };
    match name {
        "product-codex" => {
            c.set_line_width(1.9);
            path(&[(2., 3.), (7., 8.), (2., 13.)]);
            line(8.5, 13., 14., 13.);
        }
        "product-chat" => {
            path(&[
                (1.5, 4.),
                (3.5, 2.),
                (13., 2.),
                (14.5, 3.5),
                (14.5, 10.),
                (13., 11.5),
                (7., 11.5),
                (3., 14.),
                (3., 11.5),
                (1.5, 10.),
            ]);
            c.close_path();
            let _ = c.stroke();
            for x in [5., 8., 11.] {
                circle(x, 6.8, 0.86);
            }
            let _ = c.fill();
        }
        "bookmark" | "bookmark-filled" => {
            path(&[(3.5, 14.), (3.5, 2.), (12.5, 2.), (12.5, 14.), (8., 11.)]);
            c.close_path();
            if name == "bookmark-filled" {
                let _ = c.fill();
            }
        }
        "chat-muted" => {
            line(1.5, 1.5, 14.5, 14.5);
            c.move_to(6., 2.5);
            c.curve_to(9., 1., 12.5, 3., 12.5, 6.);
            line(12.5, 6., 12.5, 9.);
            path(&[(3.5, 5.5), (3.5, 9.), (2., 11.5), (10., 11.5)]);
            line(7., 14., 9., 14.);
        }
        "goal" => {
            line(3., 14., 3., 1.5);
            path(&[
                (3., 2.),
                (9., 2.),
                (10., 3.5),
                (14., 3.5),
                (12.5, 6.),
                (14., 9.),
                (9., 9.),
                (8., 7.5),
                (3., 7.5),
            ]);
        }
        "workspace-tree" => {
            path(&[(2., 2.), (2., 12.5), (5.5, 12.5)]);
            line(2., 4., 5.5, 4.);
            c.rectangle(6., 2., 8., 4.);
            c.rectangle(6., 10., 8., 4.);
        }
        "sidebar-show-symbolic" => {
            c.rectangle(1.5, 2.5, 13., 11.);
            line(6., 3., 6., 13.);
        }
        "go-up-symbolic" | "go-down-symbolic" | "go-next-symbolic" | "go-previous-symbolic" => {
            let angle = match name {
                "go-up-symbolic" => -PI / 2.,
                "go-down-symbolic" => PI / 2.,
                "go-previous-symbolic" => PI,
                _ => 0.,
            };
            c.translate(8., 8.);
            c.rotate(angle);
            c.set_line_width(1.9);
            path(&[(-2.5, -5.), (2.5, 0.), (-2.5, 5.)]);
        }
        "phone" => {
            c.move_to(5., 1.5);
            c.line_to(11., 1.5);
            c.arc(11., 3., 1.5, -PI / 2., 0.);
            c.arc(11., 13., 1.5, 0., PI / 2.);
            c.arc(5., 13., 1.5, PI / 2., PI);
            c.arc(5., 3., 1.5, PI, PI * 1.5);
            c.close_path();
            line(7., 12., 9., 12.);
        }
        "expand-draft" => {
            path(&[(8.5, 2.), (14., 2.), (14., 7.5)]);
            line(14., 2., 9., 7.);
            path(&[(7.5, 14.), (2., 14.), (2., 8.5)]);
            line(2., 14., 7., 9.);
        }
        "list-add-symbolic" => plus(8., 8., 5.5),
        "window-close-symbolic" => {
            line(3., 3., 13., 13.);
            line(13., 3., 3., 13.);
        }
        "user-trash-symbolic" => {
            path(&[(3., 4.), (4., 14.), (12., 14.), (13., 4.)]);
            line(1.5, 4., 14.5, 4.);
            line(6., 1.5, 10., 1.5);
            line(6.5, 7., 6.5, 11.);
            line(9.5, 7., 9.5, 11.);
        }
        "view-refresh-symbolic" => {
            c.arc(8., 8., 5.8, 0.25, TAU - 0.54);
            path(&[(13.5, 1.5), (13.5, 5.5), (9.5, 5.5)]);
        }
        "edit-undo-symbolic" | "edit-redo-symbolic" => {
            if name == "edit-redo-symbolic" {
                flip()
            }
            path(&[(5.5, 2.5), (1.5, 6.5), (5.5, 10.5)]);
            line(2., 6.5, 8., 6.5);
            c.curve_to(12., 6.5, 14., 8., 14., 13.);
        }
        "edit-copy-symbolic" => {
            c.rectangle(5.5, 5.5, 8.5, 8.5);
            path(&[(2., 10.5), (2., 2.), (10.5, 2.)]);
        }
        "document-open-symbolic" | "folder-symbolic" => {
            path(&[
                (1.5, 13.5),
                (1.5, 2.5),
                (6., 2.5),
                (8., 4.5),
                (14.5, 4.5),
                (14.5, 13.5),
            ]);
            c.close_path();
            line(2., 7., 14., 7.);
        }
        "document-edit-symbolic" => {
            path(&[(2., 14.), (3., 10.), (11.5, 1.5), (14.5, 4.5), (6., 13.)]);
            c.close_path();
            line(9.5, 3.5, 12.5, 6.5);
            line(9.5, 14., 14., 14.);
        }
        "mail-attachment-symbolic" => {
            c.move_to(11., 6.);
            c.line_to(6.5, 10.5);
            c.curve_to(4.5, 12.5, 3., 10., 4.5, 8.5);
            c.line_to(10., 3.);
            c.curve_to(13., 0., 16.5, 4., 13.5, 7.);
            c.line_to(7.7, 12.8);
            c.curve_to(3.5, 17., -1.6, 11.5, 2.5, 7.4);
            c.line_to(7.5, 2.4);
        }
        "avatar-default-symbolic" => {
            circle(8., 5., 3.);
            c.move_to(2., 14.);
            c.curve_to(2., 8.5, 14., 8.5, 14., 14.);
        }
        "preferences-system-symbolic" => {
            for (x, y) in [(6., 4.), (10., 12.)] {
                line(1.5, y, x - 2., y);
                line(x + 2., y, 14.5, y);
                circle(x, y, 2.);
            }
        }
        "image-x-generic-symbolic" => {
            c.rectangle(1.5, 2.5, 13., 11.);
            circle(5.5, 6., 1.);
            path(&[(2., 12.), (6., 9.), (8., 11.), (11.5, 7.5), (14., 10.)]);
        }
        "audio-x-generic-symbolic" => {
            for (x, r) in [(2., 1.5), (5., 4.), (8., 6.), (11., 3.), (14., 1.)] {
                line(x, 8. - r, x, 8. + r);
            }
        }
        "video-x-generic-symbolic" => {
            c.rectangle(1.5, 3.5, 9., 9.);
            path(&[(10.5, 6.), (14.5, 4.), (14.5, 12.), (10.5, 10.)]);
        }
        "web-browser-symbolic" | "globe" => {
            circle(8., 8., 6.4);
            line(1.8, 8., 14.2, 8.);
            c.move_to(8., 1.6);
            c.curve_to(4.1, 5., 4.1, 11., 8., 14.4);
            c.curve_to(11.9, 11., 11.9, 5., 8., 1.6);
        }
        "zoom-in-symbolic"
        | "zoom-out-symbolic"
        | "zoom-original-symbolic"
        | "edit-find-symbolic" => {
            circle(6.6, 6.6, 5.);
            line(10.4, 10.4, 14.4, 14.4);
            match name {
                "zoom-in-symbolic" => plus(6.6, 6.6, 2.),
                "zoom-out-symbolic" => line(4.6, 6.6, 8.6, 6.6),
                _ => (),
            }
        }
        _ => {
            path(&[(3., 14.5), (3., 1.5), (9.5, 1.5), (13., 5.), (13., 14.5)]);
            c.close_path();
            path(&[(9., 2.), (9., 5.5), (12.5, 5.5)]);
            if name == "document-new-symbolic" {
                plus(8., 9.5, 2.5)
            } else {
                line(6., 8.5, 10., 8.5);
                line(6., 11., 9., 11.);
            }
        }
    }
    let _ = c.stroke();
    let _ = c.restore();
}

#[cfg(test)]
mod tests {
    use super::*;
    fn render(name: &str, scale: f64) -> Vec<u8> {
        let mut s = cairo::ImageSurface::create(cairo::Format::A8, 48, 48).unwrap();
        let cr = Context::new(&s).unwrap();
        cr.scale(scale, scale);
        cr.translate(2.25, 2.25);
        draw(&cr, name);
        drop(cr);
        let pixels = s.data().unwrap();
        pixels.to_vec()
    }
    #[test]
    fn native_strokes_stay_inside_bounds_at_fractional_scales() {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            for id in [
                "product-chat",
                "product-codex",
                "folder-symbolic",
                "globe",
                "mail-attachment-symbolic",
                "expand-draft",
                "phone",
                "preferences-system-symbolic",
            ] {
                let p = render(id, scale);
                assert!(p.contains(&255));
                assert!(p.iter().any(|a| *a > 0 && *a < 255));
                for (i, &a) in p.iter().enumerate().filter(|(_, a)| **a > 0) {
                    for pos in [i / 48, i % 48] {
                        assert!(
                            (pos as f64) >= (2.25 * scale).floor()
                                && (pos as f64) < (18.25 * scale).ceil(),
                            "{id} {a}"
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn product_glyphs_and_zoom_states_are_distinct() {
        let mut seen = std::collections::HashSet::new();
        for name in [
            "product-chat",
            "product-codex",
            "zoom-in-symbolic",
            "zoom-out-symbolic",
            "edit-find-symbolic",
        ] {
            assert!(seen.insert(render(name, 1.)));
        }
    }
}
