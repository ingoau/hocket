use super::*;

const S: usize = 256;

struct Canvas {
    w: usize,
    h: usize,
    px: Vec<u8>,
}

impl Canvas {
    fn new(w: usize, h: usize, rgb: [u8; 3]) -> Canvas {
        let mut px = Vec::with_capacity(w * h * 4);
        for _ in 0..w * h {
            px.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        Canvas { w, h, px }
    }

    fn set(&mut self, x: usize, y: usize, rgb: [u8; 3]) {
        let i = (y * self.w + x) * 4;
        self.px[i..i + 3].copy_from_slice(&rgb);
    }

    fn fill(&mut self, x0: usize, y0: usize, w: usize, h: usize, rgb: [u8; 3]) {
        for y in y0..(y0 + h).min(self.h) {
            for x in x0..(x0 + w).min(self.w) {
                self.set(x, y, rgb);
            }
        }
    }

    /// A line of "glyphs": thin dark strokes, like a caption, with its top at `y`.
    fn caption(&mut self, x: usize, y: usize, rgb: [u8; 3]) {
        for i in 0..8 {
            let gx = x + i * 14;
            self.fill(gx, y, 3, 16, rgb);
            self.fill(gx, y, 9, 3, rgb);
            self.fill(gx + 6, y + 6, 3, 10, rgb);
        }
    }

    fn layout(&self, preference: ImmersiveArtwork, faces: Vec<FaceRect>) -> ArtworkLayout {
        layout(
            &self.px,
            self.w as u32,
            self.h as u32,
            &ArtworkLayoutRequest {
                faces,
                preference,
                theme: None,
            },
        )
    }

    fn auto(&self) -> ArtworkLayout {
        self.layout(ImmersiveArtwork::Automatic, vec![])
    }
}

/// A soft, low-contrast pattern: something a reflection continues nicely.
fn soft_texture() -> Canvas {
    let mut c = Canvas::new(S, S, [0; 3]);
    for y in 0..S {
        for x in 0..S {
            let v = ((x as f32 / 9.0).sin() * (y as f32 / 11.0).cos() * 0.5 + 0.5) * 120.0;
            c.set(
                x,
                y,
                [20 + v as u8, 40 + (v * 0.6) as u8, 50 + (v * 0.8) as u8],
            );
        }
    }
    c
}

/// [`soft_texture`] turned a quarter: its right and left edges are the soft texture's bottom and top.
fn soft_texture_turned() -> Canvas {
    let mut c = Canvas::new(S, S, [0; 3]);
    for y in 0..S {
        for x in 0..S {
            let v = ((y as f32 / 9.0).sin() * (x as f32 / 11.0).cos() * 0.5 + 0.5) * 120.0;
            c.set(
                x,
                y,
                [20 + v as u8, 40 + (v * 0.6) as u8, 50 + (v * 0.8) as u8],
            );
        }
    }
    c
}

/// Deterministic high-contrast noise: a busy cover.
fn noise() -> Canvas {
    let mut c = Canvas::new(S, S, [0; 3]);
    let mut seed = 0x2545_f491_u32;
    for y in 0..S {
        for x in 0..S {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let [r, g, b, _] = seed.to_le_bytes();
            c.set(x, y, [r, g, b]);
        }
    }
    c
}

#[test]
fn a_soft_texture_is_mirrored() {
    let l = soft_texture().auto();
    assert_eq!(l.bottom.style, ArtworkStyle::Mirror, "{:?}", l.bottom);
    assert!(!l.bottom.light);
}

#[test]
fn text_near_the_edge_of_a_plain_cover_extends_its_colour_instead_of_mirroring() {
    // The "Do It" case: white, with a caption just above the bottom edge.
    let mut c = Canvas::new(S, S, [255; 3]);
    c.caption(120, S - 30, [10; 3]);
    let l = c.auto();
    assert_eq!(l.bottom.style, ArtworkStyle::Extend, "{:?}", l.bottom);
    assert_eq!(l.bottom.reason, "extend:flat");
    assert!(
        l.bottom.edge_colors.iter().all(|&c| c == 0xffffff),
        "{:x?}",
        l.bottom.edge_colors
    );
    // White stays white: dark controls, no scrim.
    assert!(l.bottom.light);
    assert!(l.bottom.scrim < 0.01, "{}", l.bottom.scrim);
}

#[test]
fn text_in_the_reflection_zone_rules_a_mirror_out() {
    let mut c = soft_texture();
    c.caption(40, S - 26, [255; 3]);
    let l = c.auto();
    assert_ne!(l.bottom.style, ArtworkStyle::Mirror, "{:?}", l.bottom);
    assert!(
        l.bottom.metrics.marks >= MARKS_MAX,
        "{:?}",
        l.bottom.metrics
    );
}

#[test]
fn a_busy_cover_is_a_card_unless_always() {
    let c = noise();
    let l = c.auto();
    assert_eq!(l.bottom.style, ArtworkStyle::Card, "{:?}", l.bottom);
    assert_eq!(
        c.layout(ImmersiveArtwork::Always, vec![]).bottom.style,
        ArtworkStyle::Extend
    );
    assert_eq!(
        c.layout(ImmersiveArtwork::Always, vec![]).bottom.reason,
        "extend:always"
    );
}

#[test]
fn never_is_always_a_card() {
    let l = soft_texture().layout(ImmersiveArtwork::Never, vec![]);
    assert_eq!(l.bottom.style, ArtworkStyle::Card);
    assert_eq!(l.right.style, ArtworkStyle::Card);
    assert_eq!(l.left.style, ArtworkStyle::Card);
}

#[test]
fn a_face_by_the_edge_rules_a_mirror_out_but_not_extending() {
    // A close-up reaching into the zone a reflection shows sharply.
    let face = FaceRect {
        x: 0.3,
        y: 0.5,
        w: 0.4,
        h: 0.45,
    };
    let l = soft_texture().layout(ImmersiveArtwork::Automatic, vec![face]);
    assert_ne!(l.bottom.style, ArtworkStyle::Mirror);
    // The top edge sees it well clear of it.
    assert_eq!(l.top.style, ArtworkStyle::Mirror);
    // On the right of the cover, by that edge: the right is ruled out, the left still mirrors.
    let right = FaceRect {
        x: 0.55,
        y: 0.3,
        w: 0.4,
        h: 0.45,
    };
    let l = soft_texture_turned().layout(ImmersiveArtwork::Automatic, vec![right]);
    assert_ne!(l.right.style, ArtworkStyle::Mirror);
    assert_eq!(l.left.style, ArtworkStyle::Mirror);
    // And mirrored, the other way round.
    let left = FaceRect { x: 0.05, ..right };
    let l = soft_texture_turned().layout(ImmersiveArtwork::Automatic, vec![left]);
    assert_eq!(l.right.style, ArtworkStyle::Mirror);
    assert_ne!(l.left.style, ArtworkStyle::Mirror);
    // A portrait whose chin ends clear of the edge (Halsey's Manic) mirrors: only the neck and
    // shoulders reflect sharply.
    let portrait = FaceRect {
        x: 0.3,
        y: 0.25,
        w: 0.4,
        h: 0.55,
    };
    assert_eq!(
        soft_texture()
            .layout(ImmersiveArtwork::Automatic, vec![portrait])
            .bottom
            .style,
        ArtworkStyle::Mirror
    );
    // A portrait on a plain backdrop still extends.
    let mut c = Canvas::new(S, S, [200, 180, 160]);
    c.fill(90, 40, 80, 120, [90, 60, 50]);
    assert_eq!(
        c.layout(ImmersiveArtwork::Automatic, vec![face])
            .bottom
            .style,
        ArtworkStyle::Extend
    );
    // Tiny faces (a crowd far away) are ignored, even by the edge.
    let tiny = FaceRect {
        x: 0.5,
        y: 0.9,
        w: 0.06,
        h: 0.06,
    };
    assert_eq!(
        soft_texture()
            .layout(ImmersiveArtwork::Automatic, vec![tiny])
            .bottom
            .style,
        ArtworkStyle::Mirror
    );
}

#[test]
fn columns_that_hold_their_colour_extend_column_by_column() {
    // A left-to-right ramp, the same down every column, with a caption above the edge.
    let mut c = Canvas::new(S, S, [0; 3]);
    for y in 0..S {
        for x in 0..S {
            let v = (x * 255 / (S - 1)) as u8;
            c.set(x, y, [v, v / 2, 255 - v]);
        }
    }
    c.caption(60, S - 28, [255; 3]);
    let l = c.auto();
    assert_eq!(l.bottom.style, ArtworkStyle::Extend, "{:?}", l.bottom);
    assert_eq!(l.bottom.reason, "extend:columns");
    // A face anywhere, even one clear of the reflection zone, rules column extension out; the
    // caption, not the face, is what rules the mirror out.
    let far = FaceRect {
        x: 0.3,
        y: 0.1,
        w: 0.4,
        h: 0.45,
    };
    let with_face = c.layout(ImmersiveArtwork::Automatic, vec![far]);
    assert_eq!(
        with_face.bottom.reason, "card:marks",
        "{:?}",
        with_face.bottom
    );
    let first = l.bottom.edge_colors[0];
    let last = *l.bottom.edge_colors.last().unwrap();
    assert!(
        first & 0xff > 0xc0 && last >> 16 > 0xc0,
        "{first:06x} .. {last:06x}"
    );
}

#[test]
fn the_right_edge_is_decided_on_its_own() {
    // Busy on the left and bottom, a plain band down the right.
    let mut c = noise();
    c.fill(S - 60, 0, 60, S, [30, 60, 120]);
    let l = c.auto();
    assert_eq!(l.right.style, ArtworkStyle::Extend, "{:?}", l.right);
    assert_eq!(l.bottom.style, ArtworkStyle::Card, "{:?}", l.bottom);
    assert!(l
        .right
        .edge_colors
        .iter()
        .all(|&c| c == l.right.edge_colors[0]));
}

#[test]
fn a_flat_edge_says_how_deep_its_frame_runs() {
    // Busy art in a 10 px black frame (about 4% of the cover) all round.
    let mut c = Canvas::new(S, S, [0; 3]);
    let art = noise();
    for y in 10..S - 10 {
        for x in 10..S - 10 {
            let i = (y * S + x) * 4;
            c.set(x, y, [art.px[i], art.px[i + 1], art.px[i + 2]]);
        }
    }
    let l = c.auto();
    for e in [&l.right, &l.left, &l.bottom, &l.top] {
        assert_eq!(e.reason, "extend:flat", "{e:?}");
        assert!(
            (0.03..=0.045).contains(&e.metrics.frame),
            "{}",
            e.metrics.frame
        );
    }
    // A hairline of another colour outside a 20 px frame (deep enough that the strip the edge is
    // judged on, inside the outer row, is all frame): still the frame's depth.
    let mut c = Canvas::new(S, S, [0; 3]);
    for y in 20..S - 20 {
        for x in 20..S - 20 {
            let i = (y * S + x) * 4;
            c.set(x, y, [art.px[i], art.px[i + 1], art.px[i + 2]]);
        }
    }
    c.fill(S - 2, 0, 2, S, [255, 255, 255]);
    let right = c.auto().right;
    assert_eq!(right.reason, "extend:flat", "{right:?}");
    assert!(
        (0.07..=0.085).contains(&right.metrics.frame),
        "{}",
        right.metrics.frame
    );
    // A plain band down the right: as deep as the band.
    let mut c = noise();
    c.fill(S - 60, 0, 60, S, [30, 60, 120]);
    let frame = c.auto().right.metrics.frame;
    assert!((0.22..=0.24).contains(&frame), "{frame}");
    // One colour throughout: all of it. Anything but a flat edge: none.
    assert_eq!(
        Canvas::new(S, S, [200, 40, 40]).auto().right.metrics.frame,
        1.0
    );
    assert_eq!(soft_texture().auto().bottom.metrics.frame, 0.0);
}

#[test]
fn the_left_edge_is_decided_on_its_own() {
    // Busy on the right and bottom, a plain band down the left.
    let mut c = noise();
    c.fill(0, 0, 60, S, [30, 60, 120]);
    let l = c.auto();
    assert_eq!(l.left.style, ArtworkStyle::Extend, "{:?}", l.left);
    assert_eq!(l.right.style, ArtworkStyle::Card, "{:?}", l.right);
    assert_eq!(l.bottom.style, ArtworkStyle::Card, "{:?}", l.bottom);
    assert!(l
        .left
        .edge_colors
        .iter()
        .all(|&c| c == l.left.edge_colors[0]));
}

#[test]
fn the_left_edge_colours_run_top_to_bottom() {
    // Dark at the top of the left edge, light at the bottom; a busy right edge.
    let mut c = noise();
    c.fill(0, 0, 60, S / 2, [20, 20, 30]);
    c.fill(0, S / 2, 60, S / 2, [230, 225, 215]);
    let l = c.layout(ImmersiveArtwork::Always, vec![]);
    let (first, last) = (l.left.edge_colors[0], *l.left.edge_colors.last().unwrap());
    assert!(
        first & 0xff < 0x40 && last & 0xff > 0xc0,
        "{first:06x} .. {last:06x}"
    );
}

#[test]
fn the_top_edge_is_decided_on_its_own() {
    // Busy everywhere but a plain band across the top.
    let mut c = noise();
    c.fill(0, 0, S, 60, [30, 60, 120]);
    let l = c.auto();
    assert_eq!(l.top.style, ArtworkStyle::Extend, "{:?}", l.top);
    assert_eq!(l.top.reason, "extend:flat");
    assert_eq!(l.bottom.style, ArtworkStyle::Card, "{:?}", l.bottom);
    assert!(l.top.edge_colors.iter().all(|&c| c == l.top.edge_colors[0]));
}

#[test]
fn the_top_edge_colours_run_left_to_right() {
    // Dark at the left of the top edge, light at the right; a busy bottom.
    let mut c = noise();
    c.fill(0, 0, S / 2, 60, [20, 20, 30]);
    c.fill(S / 2, 0, S / 2, 60, [230, 225, 215]);
    let l = c.layout(ImmersiveArtwork::Always, vec![]);
    let (first, last) = (l.top.edge_colors[0], *l.top.edge_colors.last().unwrap());
    assert!(
        first & 0xff < 0x40 && last & 0xff > 0xc0,
        "{first:06x} .. {last:06x}"
    );
}

#[test]
fn a_cover_flipped_top_to_bottom_swaps_its_top_and_bottom_edges() {
    let l = soft_texture().auto();
    let flipped = {
        let c = soft_texture();
        let mut m = Canvas::new(S, S, [0; 3]);
        for y in 0..S {
            for x in 0..S {
                let i = ((S - 1 - y) * S + x) * 4;
                m.set(x, y, [c.px[i], c.px[i + 1], c.px[i + 2]]);
            }
        }
        m.auto()
    };
    for (a, b) in [(&l.top, &flipped.bottom), (&l.bottom, &flipped.top)] {
        assert_eq!(
            (a.style, &a.reason, &a.edge_colors),
            (b.style, &b.reason, &b.edge_colors)
        );
    }
}

#[test]
fn a_layout_without_a_top_edge_decodes_to_a_card() {
    let c = soft_texture();
    let out = layout_json(&c.px, S as u32, S as u32, "").unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&out).unwrap();
    value.as_object_mut().unwrap().remove("top");
    let back: ArtworkLayout = serde_json::from_value(value).unwrap();
    assert_eq!(back.top.style, ArtworkStyle::Card);
    assert_eq!(back.bottom.style, ArtworkStyle::Mirror);
}

#[test]
fn a_symmetric_cover_decides_both_sides_alike() {
    let l = soft_texture().auto();
    let mirrored = {
        let c = soft_texture();
        let mut m = Canvas::new(S, S, [0; 3]);
        for y in 0..S {
            for x in 0..S {
                let i = (y * S + S - 1 - x) * 4;
                m.set(x, y, [c.px[i], c.px[i + 1], c.px[i + 2]]);
            }
        }
        m.auto()
    };
    // Alike up to rounding (the metrics sum in another order).
    for (a, b) in [(&l.left, &mirrored.right), (&l.right, &mirrored.left)] {
        assert_eq!(
            (a.style, &a.reason, &a.edge_colors),
            (b.style, &b.reason, &b.edge_colors)
        );
        assert!((a.metrics.busy - b.metrics.busy).abs() < 1e-6);
    }
}

#[test]
fn a_layout_without_a_left_edge_decodes_to_a_card() {
    let c = soft_texture();
    let out = layout_json(&c.px, S as u32, S as u32, "").unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&out).unwrap();
    value.as_object_mut().unwrap().remove("left");
    let back: ArtworkLayout = serde_json::from_value(value).unwrap();
    assert_eq!(back.left.style, ArtworkStyle::Card);
    assert_eq!(back.bottom.style, ArtworkStyle::Mirror);
}

#[test]
fn a_non_square_cover_is_a_card() {
    let c = Canvas::new(S, S * 3 / 4, [255; 3]);
    assert_eq!(c.auto().bottom.reason, "card:notSquare");
    assert_eq!(
        c.layout(ImmersiveArtwork::Always, vec![]).bottom.style,
        ArtworkStyle::Card
    );
}

#[test]
fn a_dark_continuation_keeps_light_controls() {
    let l = Canvas::new(S, S, [12, 14, 20]).auto();
    assert_eq!(l.bottom.style, ArtworkStyle::Extend);
    assert!(!l.bottom.light);
    assert!(l.bottom.scrim < 0.01);
    assert!(!l.top_light);
}

#[test]
fn a_mid_tone_continuation_gets_a_scrim() {
    let l = Canvas::new(S, S, [125, 125, 125]).auto();
    assert!(l.bottom.scrim > 0.05, "{:?}", l.bottom);
}

#[test]
fn text_across_the_top_is_flagged() {
    let mut c = Canvas::new(S, S, [240, 235, 225]);
    c.caption(30, 6, [20; 3]);
    let l = c.auto();
    assert!(l.top_marks);
    assert!(l.top_light);
    assert!(!Canvas::new(S, S, [240, 235, 225]).auto().top_marks);
}

#[test]
fn bad_input_is_a_card() {
    assert_eq!(
        layout(&[0; 10], 4, 4, &ArtworkLayoutRequest::default())
            .bottom
            .style,
        ArtworkStyle::Card
    );
    assert_eq!(
        layout(&[], 0, 0, &ArtworkLayoutRequest::default())
            .right
            .style,
        ArtworkStyle::Card
    );
}

#[test]
fn small_covers_are_upsampled() {
    let mut c = Canvas::new(40, 40, [255; 3]);
    c.fill(0, 0, 40, 20, [0, 0, 0]);
    assert_eq!(c.auto().bottom.style, ArtworkStyle::Extend);
}

#[test]
fn json_round_trip() {
    let c = soft_texture();
    let out = layout_json(
        &c.px,
        S as u32,
        S as u32,
        r#"{"faces":[],"preference":"always"}"#,
    )
    .unwrap();
    let back: ArtworkLayout = serde_json::from_str(&out).unwrap();
    assert_eq!(back.bottom.style, ArtworkStyle::Mirror);
    // The texture's first column is one colour, but only that column: a fringe, not a backdrop,
    // so the left edge is decided on the texture like the bottom.
    assert_eq!(back.left.reason, "mirror");
    assert!(out.contains("\"edgeColors\""));
    let never = layout_json(&c.px, S as u32, S as u32, r#"{"preference":"never"}"#).unwrap();
    let never: ArtworkLayout = serde_json::from_str(&never).unwrap();
    assert_eq!(never.left.style, ArtworkStyle::Card);
    assert!(layout_json(&c.px, S as u32, S as u32, "").is_ok());
    assert!(layout_json(&c.px, S as u32, S as u32, "{").is_err());
}

#[test]
fn colour_round_trip() {
    for c in [[1.0, 0.0, 0.0], [0.2, 0.5, 0.9], [1.0, 1.0, 1.0]] {
        let back = srgb_of_lab(oklab_of_linear(c.map(srgb_to_linear)));
        for k in 0..3 {
            assert!((back[k] - c[k]).abs() < 0.002, "{c:?} -> {back:?}");
        }
    }
}

#[test]
fn near_black_noise_is_flat() {
    // A black background with JPEG-level noise (0..2) is one colour, not texture.
    let mut c = Canvas::new(S, S, [0; 3]);
    for y in 0..S {
        for x in 0..S {
            let v = ((x * 7 + y * 13) % 3) as u8;
            c.set(x, y, [v, v, v]);
        }
    }
    c.fill(80, 40, 96, 96, [230, 80, 70]);
    let l = c.auto();
    assert_eq!(l.bottom.reason, "extend:flat", "{:?}", l.bottom);
}

fn themed(c: &Canvas, theme: ArtworkTheme) -> ArtworkLayout {
    layout(
        &c.px,
        c.w as u32,
        c.h as u32,
        &ArtworkLayoutRequest {
            theme: Some(theme),
            ..Default::default()
        },
    )
}

#[test]
fn the_controls_follow_the_theme_over_a_mixed_cover() {
    let c = soft_texture();
    let mut red = Canvas::new(S, S, [230, 70, 65]);
    red.fill(60, 30, 130, 150, [30, 120, 140]);
    for c in [&c, &red] {
        let dark = themed(c, ArtworkTheme::Dark).bottom;
        let light = themed(c, ArtworkTheme::Light).bottom;
        assert!(!dark.light, "dark mode: light controls {dark:?}");
        assert!(light.light, "light mode: dark controls {light:?}");
    }
}

#[test]
fn an_almost_all_dark_or_light_cover_keeps_its_own_controls_in_either_theme() {
    // A circle on black, a white cover with a caption: the cover decides.
    let mut black = Canvas::new(S, S, [4, 4, 4]);
    black.fill(90, 60, 70, 70, [230, 80, 70]);
    let mut white = Canvas::new(S, S, [250, 250, 248]);
    white.caption(120, S - 30, [10; 3]);
    for theme in [ArtworkTheme::Dark, ArtworkTheme::Light] {
        let b = themed(&black, theme).bottom;
        assert!(
            !b.light && b.metrics.dark_share >= TONE_SHARE,
            "{theme:?}: {b:?}"
        );
        let w = themed(&white, theme).bottom;
        assert!(
            w.light && w.metrics.light_share >= TONE_SHARE,
            "{theme:?}: {w:?}"
        );
        assert!(w.scrim < 0.01, "a white cover stays white: {w:?}");
    }
}

#[test]
fn a_big_subject_on_white_still_carries_on_in_white_in_dark_mode() {
    // Under half the cover is white, but all that sits behind the controls is: dark controls.
    let mut c = Canvas::new(S, S, [252, 252, 250]);
    c.fill(30, 40, 196, 150, [120, 80, 60]);
    let l = themed(&c, ArtworkTheme::Dark).bottom;
    assert_eq!(l.style, ArtworkStyle::Extend, "{l:?}");
    assert!(l.light && l.scrim < 0.01, "{l:?}");
    assert!(l.metrics.light_share >= TONE_SHARE, "{:?}", l.metrics);
}

#[test]
fn a_plain_but_textured_edge_carries_on_in_its_own_colours_not_cut_crisp() {
    // Ground with a sparse grain of darker specks across all of it: plain enough to extend, but
    // not one colour, so a crisp cut into one flat colour would show where the grain stops.
    let mut c = Canvas::new(S, S, [150, 120, 90]);
    for by in 0..S / 2 {
        for bx in 0..S / 2 {
            if (bx * 7 + by * 3) % 10 == 0 {
                c.fill(bx * 2, by * 2, 2, 2, [95, 70, 45]);
            }
        }
    }
    let l = c.auto();
    assert_eq!(l.bottom.style, ArtworkStyle::Extend, "{:?}", l.bottom);
    // Not "extend:flat": the apps fade it in rather than cut it crisp.
    assert_eq!(l.bottom.reason, "extend:plain", "{:?}", l.bottom);
}

#[test]
fn a_fine_grain_on_one_colour_is_not_cut_crisp() {
    // A ceiling tile: one colour to the eye's tolerance, but every pixel a few levels off its
    // neighbours. A crisp cut into one flat colour would show where the grain stops.
    let mut c = Canvas::new(S, S, [120, 124, 132]);
    for y in 0..S {
        for x in 0..S {
            let v = ((x * 37 + y * 91 + x * y) % 9) as u8;
            c.set(x, y, [116 + v, 120 + v, 128 + v]);
        }
    }
    c.fill(80, 30, 96, 96, [230, 80, 70]);
    let l = c.auto();
    assert_eq!(l.bottom.style, ArtworkStyle::Extend, "{:?}", l.bottom);
    assert_eq!(l.bottom.reason, "extend:plain", "{:?}", l.bottom);
    assert!(l.bottom.metrics.grain > GRAIN_MAX, "{:?}", l.bottom.metrics);
}

#[test]
fn a_border_under_busy_art_is_not_carried_on_flat() {
    // A one-pixel line along the bottom of a busy cover: carrying it on would be a flat band the
    // art never shows.
    let mut c = noise();
    c.fill(0, S - 2, S, 2, [240; 3]);
    let l = c.auto();
    assert_ne!(l.bottom.reason, "extend:flat", "{:?}", l.bottom);
}

#[test]
fn a_border_with_a_caption_on_it_carries_on_flat() {
    // Surrender (RÜFÜS DU SOL): a photo framed in cream, the frame deep enough to be a backdrop,
    // the band names printed on it near the edge. The frame carries on in its colour, crisp.
    let mut c = noise();
    c.fill(0, S - 24, S, 24, [236, 230, 220]);
    c.fill(0, 0, 8, S, [236, 230, 220]);
    c.fill(S - 8, 0, 8, S, [236, 230, 220]);
    // The caption: a few short red marks in the frame.
    for i in 0..4 {
        c.fill(S - 40 + i * 8, S - 8, 5, 3, [200, 60, 60]);
    }
    let l = c.auto();
    assert_eq!(l.bottom.reason, "extend:flat", "{:?}", l.bottom);
}

#[test]
fn a_solid_margin_under_a_patterned_band_carries_on_flat() {
    // Perfect Pinterest Garden (Porter Robinson): art over a crimson band tiled with small pink
    // crosses, a caption on it, and a margin of plain crimson along the bottom. The pattern reads
    // as grain and the caption as marks, but the cover ends in one colour: carry it on.
    let crimson = [183, 5, 53];
    let mut c = noise();
    c.fill(0, S - 80, S, 80, crimson);
    for y in (S - 78..S - 4).step_by(6) {
        for x in (1..S).step_by(6) {
            c.fill(x + 1, y, 1, 3, [205, 60, 90]);
            c.fill(x, y + 1, 3, 1, [205, 60, 90]);
        }
    }
    c.caption(20, S - 40, [255; 3]);
    let l = c.auto();
    assert_eq!(l.bottom.reason, "extend:flat", "{:?}", l.bottom);
    // The margin's own grain (none), not the pattern's, goes over the extension.
    assert!(l.bottom.metrics.grain < 0.5, "{:?}", l.bottom.metrics);
}

#[test]
fn a_texture_running_to_the_edge_is_not_a_solid_margin() {
    // A crimson band with a fine, low-contrast texture all the way to the edge: one colour to
    // the eye's tolerance, but no plain row to carry on.
    let mut c = noise();
    c.fill(0, S - 80, S, 80, [183, 5, 53]);
    for y in 0..80 {
        for x in 0..S {
            if (x + y) % 3 == 0 {
                c.set(x, S - 1 - y, [191, 14, 62]);
            }
        }
    }
    let l = c.auto();
    assert_ne!(l.bottom.reason, "extend:flat", "{:?}", l.bottom);
}

#[test]
fn lines_along_the_edge_are_not_a_solid_margin() {
    // Soft stripes parallel to the edge, all the way out: the outer row (or rows, for stripes
    // thicker than a pixel) is smooth, but the texture steps from row to row and would stop dead
    // at a crisp cut. (Stripes 3 px thick are soft enough that the strip's own grain lets them
    // carry on crisp already.)
    for (thick, phase) in [(1, 0), (2, 0), (2, 1)] {
        let mut c = Canvas::new(S, S, [120; 3]);
        for y in 0..S {
            let v = if ((y + phase) / thick) % 2 == 0 {
                120
            } else {
                131
            };
            c.fill(0, y, S, 1, [v; 3]);
        }
        let l = c.auto();
        assert_ne!(
            l.bottom.reason, "extend:flat",
            "{thick} px +{phase}: {:?}",
            l.bottom
        );
    }
}

#[test]
fn a_soft_noise_to_the_edge_is_not_a_solid_margin() {
    // A few levels of noise on grey everywhere: one colour to the eye's tolerance, smooth enough
    // to pass for JPEG noise in a looser test, but grainier than a crisp edge may be.
    let mut c = Canvas::new(S, S, [120; 3]);
    for y in 0..S {
        for x in 0..S {
            // A hash, so neighbours are independent: steps of about 2.3 levels both ways.
            let mut v = (x as u32)
                .wrapping_mul(374_761_393)
                .wrapping_add((y as u32).wrapping_mul(668_265_263));
            v = (v ^ (v >> 13)).wrapping_mul(1_274_126_177);
            let v = 120 + ((v ^ (v >> 16)) % 7) as u8;
            c.set(x, y, [v; 3]);
        }
    }
    let l = c.auto();
    assert_ne!(l.bottom.reason, "extend:flat", "{:?}", l.bottom);
}

/// A plain cover with a faint texture across it: each pixel up to `amp` levels off `rgb`.
fn textured(rgb: [u8; 3], amp: i32) -> Canvas {
    let mut c = Canvas::new(S, S, rgb);
    let mut seed = 0x9e37_79b9_u32;
    for y in 0..S {
        for x in 0..S {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let n = (seed % (2 * amp as u32 + 1)) as i32 - amp;
            c.set(x, y, rgb.map(|v| (v as i32 + n).clamp(0, 255) as u8));
        }
    }
    c
}

fn channels(c: u32) -> [i32; 3] {
    [
        (c >> 16) as i32 & 0xff,
        (c >> 8) as i32 & 0xff,
        c as i32 & 0xff,
    ]
}

#[test]
fn a_flat_top_strip_smooths_a_texture_away() {
    // Fog or grain across the top: stretched upwards as it is, it would be streaks.
    let c = textured([110, 120, 125], 2);
    let l = c.auto();
    assert_eq!(l.top.reason, "extend:flat", "{:?}", l.top);
    assert_eq!(l.top_row.len(), S);
    for (x, &p) in l.top_row.iter().enumerate() {
        let [r, g, b] = channels(p);
        assert!(
            (r - 110).abs() <= 1 && (g - 120).abs() <= 1 && (b - 125).abs() <= 1,
            "{x}: {p:06x}"
        );
    }
}

#[test]
fn a_flat_top_strip_keeps_lines_that_stand_out() {
    // A rope running off the top and a thin border down the right: they carry on crisp.
    let mut c = textured([240, 220, 40], 2);
    c.fill(100, 0, 2, 60, [30, 20, 10]);
    c.fill(S - 3, 0, 3, S, [200, 30, 60]);
    let l = c.auto();
    assert_eq!(l.top.reason, "extend:flat", "{:?}", l.top);
    let at = |x: usize| channels(l.top_row[x]);
    assert!(at(100)[0] < 60, "rope {:06x}", l.top_row[100]);
    assert!(at(S - 1)[1] < 60, "border {:06x}", l.top_row[S - 1]);
    // Just beside them, the background, barely touched by the blur.
    for x in [90, 112, S - 12] {
        let [r, g, b] = at(x);
        assert!(
            (r - 240).abs() <= 6 && (g - 220).abs() <= 6 && (b - 40).abs() <= 6,
            "{x}: {:06x}",
            l.top_row[x]
        );
    }
}

#[test]
fn only_a_flat_top_has_a_strip_row() {
    let l = noise().auto();
    assert_ne!(l.top.reason, "extend:flat");
    assert!(l.top_row.is_empty());
}

#[test]
fn a_flat_top_strip_drops_dots_that_do_not_carry_on() {
    // Stars on a night sky: a bright pixel in the first rows only would stretch into a streak.
    let mut c = textured([12, 14, 30], 1);
    for x in [40, 41, 130, 200] {
        c.fill(x, 0, 1, 2, [230, 230, 240]);
    }
    let l = c.auto();
    assert_eq!(l.top.reason, "extend:flat", "{:?}", l.top);
    for x in [40, 41, 130, 200] {
        let [r, g, b] = channels(l.top_row[x]);
        assert!(r < 30 && g < 30 && b < 50, "{x}: {:06x}", l.top_row[x]);
    }
}
