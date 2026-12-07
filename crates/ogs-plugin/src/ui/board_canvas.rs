//! Real pedalboard chassis, patch cable routing, 9V DC power harness, isolated power supply
//! brick, and 1/4" patchbay jack socket widgets.

use nih_plug_vizia::vizia::prelude::*;
use nih_plug_vizia::vizia::vg;
use parking_lot::Mutex;
use std::sync::Arc;

use super::theme::{CableJacket, CableRouting, PSU_MAX_MA};

/// Horizontal padding from the pedalboard deck edge to the outer pedals.
pub const DECK_PAD_X: f32 = 42.0;
/// Vertical padding from the pedalboard deck edge to the top/bottom pedal rows.
pub const DECK_PAD_Y: f32 = 18.0;
/// Logical width of one stompbox enclosure.
pub const PEDAL_W: f32 = 204.0;
/// Logical height of one stompbox enclosure.
pub const PEDAL_H: f32 = 296.0;
/// Horizontal gap between adjacent pedals (room for side 1/4" jacks and patch plugs).
pub const PEDAL_COL_GAP: f32 = 54.0;
/// Vertical gap between the top and bottom pedal rows (center cable channel).
pub const PEDAL_ROW_GAP: f32 = 34.0;

/// Total logical width of the pedalboard deck.
pub const DECK_W: f32 = DECK_PAD_X * 2.0 + PEDAL_W * 4.0 + PEDAL_COL_GAP * 3.0;
/// Total logical height of the pedalboard deck.
pub const DECK_H: f32 = DECK_PAD_Y * 2.0 + PEDAL_H * 2.0 + PEDAL_ROW_GAP;

/// Top-left `(x, y)` and `(w, h)` of slot `slot_idx` (`0..8`) relative to a deck origin `(dx, dy)`.
pub fn slot_rect(dx: f32, dy: f32, slot_idx: usize) -> (f32, f32, f32, f32) {
    let col = slot_idx % 4;
    let row = slot_idx / 4;
    let x = dx + DECK_PAD_X + col as f32 * (PEDAL_W + PEDAL_COL_GAP);
    let y = dy + DECK_PAD_Y + row as f32 * (PEDAL_H + PEDAL_ROW_GAP);
    (x, y, PEDAL_W, PEDAL_H)
}

/// Returns which pedal slot (`0..7`) contains or is closest to `(px, py)` inside the deck bounds.
pub fn slot_at_point(dx: f32, dy: f32, dw: f32, dh: f32, px: f32, py: f32) -> Option<usize> {
    if px < dx || px > dx + dw || py < dy || py > dy + dh {
        return None;
    }
    let rel_x = px - (dx + DECK_PAD_X);
    let rel_y = py - (dy + DECK_PAD_Y);
    let col_pitch = PEDAL_W + PEDAL_COL_GAP;
    let col = ((rel_x + PEDAL_COL_GAP * 0.5) / col_pitch)
        .floor()
        .clamp(0.0, 3.0) as usize;
    let row = if rel_y < PEDAL_H + PEDAL_ROW_GAP * 0.5 {
        0
    } else {
        1
    };
    let slot = row * 4 + col;
    // Slot 7 is the PSU + MIDI bay, so clamp drops onto the 7 pedal slots (0..=6).
    Some(slot.min(6))
}

/// Maps a window-space pointer `(px, py)` into a pedal slot (`0..7`) using the deck's actual
/// rendered bounding box `(dx, dy, dw, dh)` so hit-testing stays exact at any DPI/zoom scale.
pub fn slot_at_scaled_point(deck_bounds: (f32, f32, f32, f32), px: f32, py: f32) -> Option<usize> {
    let (dx, dy, dw, dh) = deck_bounds;
    if dw <= 1.0 || dh <= 1.0 {
        return None;
    }
    let norm_x = (px - dx) / dw * DECK_W;
    let norm_y = (py - dy) / dh * DECK_H;
    slot_at_point(0.0, 0.0, DECK_W, DECK_H, norm_x, norm_y)
}

/// Snapshot of board visual state consumed by [`PedalboardDeck`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeckVisualState {
    pub cable_routing: CableRouting,
    pub cable_jacket: CableJacket,
    pub show_dc_cables: bool,
    pub dragging_from: Option<usize>,
    pub drag_hover_slot: Option<usize>,
    /// Active/bypass state per visual chain slot `0..7`.
    pub slot_active: [bool; 7],
}

impl Data for DeckVisualState {
    fn same(&self, other: &Self) -> bool {
        self == other
    }
}

/// The real slatted aluminum pedalboard chassis with velcro rails, cable management, and 9V DC
/// power wiring drawn behind the interactive pedals.
pub struct PedalboardDeck<L: Lens<Target = DeckVisualState>> {
    state: L,
    bounds_out: Arc<Mutex<(f32, f32, f32, f32)>>,
}

impl<L: Lens<Target = DeckVisualState>> PedalboardDeck<L> {
    pub fn new(
        cx: &mut Context,
        state: L,
        bounds_out: Arc<Mutex<(f32, f32, f32, f32)>>,
    ) -> Handle<'_, Self> {
        Self { state, bounds_out }
            .build(cx, |_| {})
            .bind(state, |mut handle, _| handle.needs_redraw())
            .hoverable(false)
    }
}

impl<L: Lens<Target = DeckVisualState>> View for PedalboardDeck<L> {
    fn element(&self) -> Option<&'static str> {
        Some("pedalboard-deck")
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &mut Canvas) {
        let b = cx.bounds();
        if b.w < 10.0 || b.h < 10.0 {
            return;
        }
        *self.bounds_out.lock() = (b.x, b.y, b.w, b.h);
        let st = self.state.get(cx);

        draw_board_frame(canvas, b);

        // Draw 9V DC power harness first so audio patch cables sit cleanly on top of DC wires.
        if st.show_dc_cables {
            draw_dc_power_harness(canvas, b, &st.slot_active);
        }

        // Draw audio patch cables according to selected cable management mode.
        if st.cable_routing != CableRouting::Off {
            draw_audio_patch_cables(canvas, b, st.cable_routing, st.cable_jacket);
        }

        // Highlight drag-and-drop source and target slots.
        if let Some(from) = st.dragging_from {
            draw_slot_highlight(canvas, b, from, false);
        }
        if let (Some(from), Some(hover)) = (st.dragging_from, st.drag_hover_slot) {
            if hover != from {
                draw_slot_highlight(canvas, b, hover, true);
            }
        }
    }
}

fn draw_board_frame(canvas: &mut Canvas, b: BoundingBox) {
    let radius = 14.0;

    // Deep floor shadow under the pedalboard frame.
    let shadow = vg::Paint::box_gradient(
        b.x,
        b.y + 8.0,
        b.w,
        b.h,
        radius,
        26.0,
        vg::Color::rgba(0, 0, 0, 195),
        vg::Color::rgba(0, 0, 0, 0),
    );
    let mut sp = vg::Path::new();
    sp.rect(b.x - 28.0, b.y - 20.0, b.w + 56.0, b.h + 60.0);
    canvas.fill_path(&sp, &shadow);

    // Dark studio carpet / stage floor visible through the slatted rail gaps.
    let mut floor = vg::Path::new();
    floor.rounded_rect(b.x, b.y, b.w, b.h, radius);
    canvas.fill_path(
        &floor,
        &vg::Paint::linear_gradient(
            b.x,
            b.y,
            b.x,
            b.y + b.h,
            vg::Color::rgb(13, 14, 17),
            vg::Color::rgb(8, 9, 11),
        ),
    );

    // Horizontal black-anodized aluminum rails with velcro strips.
    let rail_inset_x = 18.0;
    let rail_w = b.w - rail_inset_x * 2.0;
    let rail_specs: [(f32, f32); 5] = [
        (DECK_PAD_Y + 28.0, 68.0),
        (DECK_PAD_Y + 188.0, 74.0),
        (DECK_PAD_Y + PEDAL_H + 5.0, 24.0), // Center cable channel rail
        (DECK_PAD_Y + PEDAL_H + PEDAL_ROW_GAP + 28.0, 68.0),
        (DECK_PAD_Y + PEDAL_H + PEDAL_ROW_GAP + 188.0, 74.0),
    ];

    for (idx, (ry_off, rh)) in rail_specs.iter().enumerate() {
        let rx = b.x + rail_inset_x;
        let ry = b.y + *ry_off;

        // Rail cast shadow onto stage floor.
        let mut rsh = vg::Path::new();
        rsh.rect(rx, ry + *rh, rail_w, 8.0);
        canvas.fill_path(
            &rsh,
            &vg::Paint::linear_gradient(
                rx,
                ry + *rh,
                rx,
                ry + *rh + 8.0,
                vg::Color::rgba(0, 0, 0, 145),
                vg::Color::rgba(0, 0, 0, 0),
            ),
        );

        // Aluminum rail extrusion.
        let mut rail = vg::Path::new();
        rail.rounded_rect(rx, ry, rail_w, *rh, 3.0);
        canvas.fill_path(
            &rail,
            &vg::Paint::linear_gradient_stops(
                rx,
                ry,
                rx,
                ry + *rh,
                [
                    (0.0, vg::Color::rgb(52, 55, 64)),
                    (0.08, vg::Color::rgb(30, 32, 38)),
                    (0.90, vg::Color::rgb(22, 24, 29)),
                    (1.0, vg::Color::rgb(12, 13, 16)),
                ],
            ),
        );

        // Velcro loop strip on the four pedal-mounting rails (skip the narrow center channel).
        if idx != 2 {
            let v_pad = 6.0;
            let mut velcro = vg::Path::new();
            velcro.rounded_rect(rx + 10.0, ry + v_pad, rail_w - 20.0, *rh - v_pad * 2.0, 2.0);
            canvas.fill_path(&velcro, &vg::Paint::color(vg::Color::rgb(18, 19, 23)));

            // Subtle velcro fabric grain dots.
            let mut grain = vg::Path::new();
            let mut seed: u32 = 0x51A7_1001u32.wrapping_add(idx as u32 * 997);
            for _ in 0..220 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let fx = (seed >> 8) as f32 / (1u32 << 24) as f32;
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let fy = (seed >> 8) as f32 / (1u32 << 24) as f32;
                grain.rect(
                    rx + 14.0 + fx * (rail_w - 28.0),
                    ry + v_pad + 2.0 + fy * (*rh - v_pad * 2.0 - 4.0),
                    1.2,
                    1.2,
                );
            }
            canvas.fill_path(
                &grain,
                &vg::Paint::color(vg::Color::rgba(255, 255, 255, 14)),
            );
        } else {
            // Center cable channel: draw small nylon zip-tie cable clips.
            for col in 0..4 {
                let cx = b.x + DECK_PAD_X + col as f32 * (PEDAL_W + PEDAL_COL_GAP) + PEDAL_W * 0.5;
                let mut clip = vg::Path::new();
                clip.rounded_rect(cx - 5.0, ry - 1.0, 10.0, *rh + 2.0, 2.0);
                canvas.fill_path(&clip, &vg::Paint::color(vg::Color::rgb(42, 45, 54)));
                let mut clip_hi = vg::Paint::color(vg::Color::rgba(255, 255, 255, 28));
                clip_hi.set_line_width(1.0);
                canvas.stroke_path(&clip, &clip_hi);
            }
        }

        // Top chamfer specular highlight on rail.
        let mut hi = vg::Path::new();
        hi.move_to(rx + 2.0, ry + 0.8);
        hi.line_to(rx + rail_w - 2.0, ry + 0.8);
        let mut hi_p = vg::Paint::color(vg::Color::rgba(255, 255, 255, 36));
        hi_p.set_line_width(1.0);
        canvas.stroke_path(&hi, &hi_p);
    }

    // Left and right heavy anodized aluminum side rails / end-caps.
    let cap_w = 18.0;
    for side in [0, 1] {
        let sx = if side == 0 { b.x } else { b.x + b.w - cap_w };
        let mut cap = vg::Path::new();
        cap.rounded_rect(sx, b.y, cap_w, b.h, 6.0);
        canvas.fill_path(
            &cap,
            &vg::Paint::linear_gradient_stops(
                sx,
                b.y,
                sx + cap_w,
                b.y,
                [
                    (0.0, vg::Color::rgb(56, 60, 70)),
                    (0.45, vg::Color::rgb(34, 37, 44)),
                    (1.0, vg::Color::rgb(20, 22, 27)),
                ],
            ),
        );
        // Hex bolts along the side rails.
        for by in [b.y + 38.0, b.y + b.h * 0.5, b.y + b.h - 38.0] {
            let bx = sx + cap_w * 0.5;
            let mut bolt = vg::Path::new();
            bolt.circle(bx, by, 4.0);
            canvas.fill_path(&bolt, &vg::Paint::color(vg::Color::rgb(18, 19, 24)));
            let mut inner = vg::Path::new();
            inner.circle(bx, by, 2.2);
            canvas.fill_path(&inner, &vg::Paint::color(vg::Color::rgb(82, 86, 96)));
        }
    }

    // Outer frame bevel stroke.
    let mut border = vg::Path::new();
    border.rounded_rect(b.x + 0.5, b.y + 0.5, b.w - 1.0, b.h - 1.0, radius);
    let mut bp = vg::Paint::linear_gradient(
        b.x,
        b.y,
        b.x,
        b.y + b.h,
        vg::Color::rgba(255, 255, 255, 42),
        vg::Color::rgba(0, 0, 0, 160),
    );
    bp.set_line_width(1.5);
    canvas.stroke_path(&border, &bp);
}

fn draw_dc_power_harness(canvas: &mut Canvas, b: BoundingBox, slot_active: &[bool; 7]) {
    // Isolated PSU sits in the top half of slot 7 (bottom-right bay).
    let (psu_x, psu_y, psu_w, _) = slot_rect(b.x, b.y, 7);
    let bus_y = b.y + DECK_PAD_Y + PEDAL_H + PEDAL_ROW_GAP * 0.5;

    for (slot, &active) in slot_active.iter().enumerate() {
        let (sx, sy, sw, _sh) = slot_rect(b.x, b.y, slot);
        // 9V DC barrel jack sits at the top-center of each pedal.
        let jack_x = sx + sw * 0.5;
        let jack_y = sy - 3.0;
        let psu_port_x = psu_x + 22.0 + slot as f32 * ((psu_w - 44.0) / 6.0);
        let psu_port_y = psu_y - 2.0;

        let alpha = if active { 215 } else { 115 };
        let wire_col = vg::Color::rgba(20, 22, 26, alpha);
        let stripe_col = vg::Color::rgba(190, 52, 48, if active { 165 } else { 70 });

        let mut path = vg::Path::new();
        if slot < 4 {
            // Route from PSU top into the center bus, then up through the rail gap to the pedal's
            // top 9V DC jack.
            let lane_y = bus_y - 6.0 + (slot as f32 - 1.5) * 2.2;
            path.move_to(psu_port_x, psu_port_y);
            path.bezier_to(psu_port_x, lane_y, jack_x + 18.0, lane_y, jack_x, lane_y);
            path.line_to(jack_x, jack_y - 10.0);
            path.line_to(jack_x, jack_y);
        } else {
            // Bottom row pedals: route cleanly from PSU top along the center bus straight down to
            // each bottom pedal's top 9V DC jack.
            let lane_y = bus_y + 3.0 + (slot as f32 - 4.0) * 2.5;
            path.move_to(psu_port_x, psu_port_y);
            path.bezier_to(
                psu_port_x,
                lane_y - 8.0,
                jack_x + 14.0,
                lane_y - 8.0,
                jack_x,
                lane_y,
            );
            path.line_to(jack_x, jack_y);
        }

        // Cable drop shadow.
        let mut sh_paint = vg::Paint::color(vg::Color::rgba(0, 0, 0, 100));
        sh_paint.set_line_width(4.2);
        sh_paint.set_line_cap(vg::LineCap::Round);
        sh_paint.set_line_join(vg::LineJoin::Round);
        canvas.stroke_path(&path, &sh_paint);

        // Main black 9V DC cord.
        let mut wire_paint = vg::Paint::color(wire_col);
        wire_paint.set_line_width(2.6);
        wire_paint.set_line_cap(vg::LineCap::Round);
        wire_paint.set_line_join(vg::LineJoin::Round);
        canvas.stroke_path(&path, &wire_paint);

        // Thin red center-negative polarity stripe highlight.
        let mut stripe_paint = vg::Paint::color(stripe_col);
        stripe_paint.set_line_width(0.8);
        stripe_paint.set_line_cap(vg::LineCap::Round);
        stripe_paint.set_line_join(vg::LineJoin::Round);
        canvas.stroke_path(&path, &stripe_paint);

        // Right-angle 2.1mm DC barrel plug cap at the pedal's top edge.
        let mut plug = vg::Path::new();
        plug.rounded_rect(jack_x - 5.0, jack_y - 8.0, 10.0, 10.0, 2.5);
        canvas.fill_path(&plug, &vg::Paint::color(vg::Color::rgb(26, 28, 34)));
        let mut rim = vg::Paint::color(vg::Color::rgba(255, 255, 255, 40));
        rim.set_line_width(0.9);
        canvas.stroke_path(&plug, &rim);
    }
}

fn draw_audio_patch_cables(
    canvas: &mut Canvas,
    b: BoundingBox,
    routing: CableRouting,
    jacket: CableJacket,
) {
    let (base_rgb, hi_rgb) = jacket.colors();
    let jack_y_ratio = 0.34; // Upper-third side jacks (classic stompbox jack height).

    let jack_in = |slot: usize| -> (f32, f32) {
        let (x, y, _w, h) = slot_rect(b.x, b.y, slot);
        (x, y + h * jack_y_ratio)
    };
    let jack_out = |slot: usize| -> (f32, f32) {
        let (x, y, w, h) = slot_rect(b.x, b.y, slot);
        (x + w, y + h * jack_y_ratio)
    };

    // 1. Input cable from left edge patchbay -> Slot 0 IN.
    let (in0_x, in0_y) = jack_in(0);
    draw_cable_curve(
        canvas,
        b.x + 8.0,
        in0_y,
        b.x + 22.0,
        in0_y,
        in0_x - 22.0,
        in0_y,
        in0_x - 9.0,
        in0_y,
        base_rgb,
        hi_rgb,
    );
    draw_pancake_plug(canvas, in0_x, in0_y, false);

    // 2. Top row adjacent patch cables: 0->1, 1->2, 2->3.
    for slot in 0..3 {
        let (ox, oy) = jack_out(slot);
        let (ix, iy) = jack_in(slot + 1);
        draw_adjacent_patch(canvas, ox, oy, ix, iy, routing, base_rgb, hi_rgb);
    }

    // 3. Row transition cable: Slot 3 OUT -> center channel -> Slot 4 IN.
    let (o3x, o3y) = jack_out(3);
    let (i4x, i4y) = jack_in(4);
    let mid_y = b.y + DECK_PAD_Y + PEDAL_H + PEDAL_ROW_GAP * 0.5;
    draw_pancake_plug(canvas, o3x, o3y, true);
    draw_pancake_plug(canvas, i4x, i4y, false);
    {
        let mut p = vg::Path::new();
        match routing {
            CableRouting::Tidy => {
                // Tight touring route tucked along the right rail and through the center channel.
                let rx = o3x + 20.0;
                let lx = i4x - 20.0;
                p.move_to(o3x + 9.0, o3y);
                p.bezier_to(rx, o3y, rx, o3y + 20.0, rx, mid_y - 10.0);
                p.bezier_to(rx, mid_y, rx - 14.0, mid_y, rx - 30.0, mid_y);
                p.line_to(lx + 30.0, mid_y);
                p.bezier_to(lx, mid_y, lx, mid_y + 12.0, lx, i4y - 16.0);
                p.bezier_to(lx, i4y, lx + 8.0, i4y, i4x - 9.0, i4y);
            }
            CableRouting::Studio => {
                // Smooth sweeping studio cable arcing through the center channel.
                let rx = o3x + 26.0;
                let lx = i4x - 26.0;
                p.move_to(o3x + 9.0, o3y);
                p.bezier_to(
                    rx + 8.0,
                    o3y + 6.0,
                    rx + 6.0,
                    mid_y + 6.0,
                    rx - 24.0,
                    mid_y + 2.0,
                );
                p.line_to(lx + 24.0, mid_y - 2.0);
                p.bezier_to(lx - 8.0, mid_y - 4.0, lx - 8.0, i4y - 6.0, i4x - 9.0, i4y);
            }
            CableRouting::Off => {}
        }
        stroke_styled_cable(canvas, &p, base_rgb, hi_rgb);
    }

    // 4. Bottom row adjacent patch cables: 4->5, 5->6.
    for slot in 4..6 {
        let (ox, oy) = jack_out(slot);
        let (ix, iy) = jack_in(slot + 1);
        draw_adjacent_patch(canvas, ox, oy, ix, iy, routing, base_rgb, hi_rgb);
    }

    // 5. Output cable: Slot 6 OUT -> routed neatly around bay 8 to right edge Output Patchbay.
    let (o6x, o6y) = jack_out(6);
    draw_pancake_plug(canvas, o6x, o6y, true);
    let out_y = b.y + DECK_PAD_Y + PEDAL_H + PEDAL_ROW_GAP + 146.0;
    let out_x = b.x + b.w - 8.0;
    {
        let mut p = vg::Path::new();
        let drop_x = o6x + 24.0;
        let under_y = b.y + b.h - 10.0;
        p.move_to(o6x + 9.0, o6y);
        p.bezier_to(drop_x, o6y, drop_x, o6y + 24.0, drop_x, under_y - 16.0);
        p.bezier_to(
            drop_x,
            under_y,
            drop_x + 20.0,
            under_y,
            drop_x + 48.0,
            under_y,
        );
        p.line_to(out_x - 24.0, under_y);
        p.bezier_to(
            out_x - 10.0,
            under_y,
            out_x - 10.0,
            out_y + 20.0,
            out_x,
            out_y,
        );
        stroke_styled_cable(canvas, &p, base_rgb, hi_rgb);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_adjacent_patch(
    canvas: &mut Canvas,
    ox: f32,
    oy: f32,
    ix: f32,
    iy: f32,
    routing: CableRouting,
    base_rgb: [u8; 3],
    hi_rgb: [u8; 3],
) {
    draw_pancake_plug(canvas, ox, oy, true);
    draw_pancake_plug(canvas, ix, iy, false);

    let x0 = ox + 9.0;
    let x1 = ix - 9.0;
    let sag = match routing {
        CableRouting::Tidy => 14.0,
        CableRouting::Studio => 42.0,
        CableRouting::Off => 0.0,
    };
    draw_cable_curve(
        canvas,
        x0,
        oy,
        x0 + 8.0,
        oy + sag,
        x1 - 8.0,
        iy + sag,
        x1,
        iy,
        base_rgb,
        hi_rgb,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_cable_curve(
    canvas: &mut Canvas,
    x0: f32,
    y0: f32,
    cx0: f32,
    cy0: f32,
    cx1: f32,
    cy1: f32,
    x1: f32,
    y1: f32,
    base_rgb: [u8; 3],
    hi_rgb: [u8; 3],
) {
    let mut p = vg::Path::new();
    p.move_to(x0, y0);
    p.bezier_to(cx0, cy0, cx1, cy1, x1, y1);
    stroke_styled_cable(canvas, &p, base_rgb, hi_rgb);
}

fn stroke_styled_cable(canvas: &mut Canvas, path: &vg::Path, base_rgb: [u8; 3], hi_rgb: [u8; 3]) {
    // Soft shadow under the cable.
    let mut shadow = vg::Paint::color(vg::Color::rgba(0, 0, 0, 145));
    shadow.set_line_width(8.0);
    shadow.set_line_cap(vg::LineCap::Round);
    shadow.set_line_join(vg::LineJoin::Round);
    canvas.stroke_path(path, &shadow);

    // Outer dark jacket border.
    let mut outer = vg::Paint::color(vg::Color::rgb(12, 13, 16));
    outer.set_line_width(6.2);
    outer.set_line_cap(vg::LineCap::Round);
    outer.set_line_join(vg::LineJoin::Round);
    canvas.stroke_path(path, &outer);

    // Primary colored jacket.
    let mut body = vg::Paint::color(vg::Color::rgb(base_rgb[0], base_rgb[1], base_rgb[2]));
    body.set_line_width(4.6);
    body.set_line_cap(vg::LineCap::Round);
    body.set_line_join(vg::LineJoin::Round);
    canvas.stroke_path(path, &body);

    // Specular / woven highlight ridge.
    let mut hi = vg::Paint::color(vg::Color::rgba(hi_rgb[0], hi_rgb[1], hi_rgb[2], 150));
    hi.set_line_width(1.6);
    hi.set_line_cap(vg::LineCap::Round);
    hi.set_line_join(vg::LineJoin::Round);
    canvas.stroke_path(path, &hi);
}

/// Draws a right-angle 1/4" pancake TS plug emerging from a pedal's left or right side jack.
fn draw_pancake_plug(canvas: &mut Canvas, edge_x: f32, y: f32, right_side: bool) {
    let dir = if right_side { 1.0 } else { -1.0 };

    // Hex jack nut protruding from enclosure wall.
    let nut_x = if right_side { edge_x } else { edge_x - 4.0 };
    let mut nut = vg::Path::new();
    nut.rounded_rect(nut_x, y - 6.0, 4.0, 12.0, 1.0);
    canvas.fill_path(&nut, &vg::Paint::color(vg::Color::rgb(180, 184, 194)));

    // Flat chrome pancake plug body.
    let body_x = if right_side {
        edge_x + 3.5
    } else {
        edge_x - 12.5
    };
    let mut plug = vg::Path::new();
    plug.rounded_rect(body_x, y - 9.0, 9.0, 18.0, 3.0);
    canvas.fill_path(
        &plug,
        &vg::Paint::linear_gradient(
            body_x,
            y - 9.0,
            body_x,
            y + 9.0,
            vg::Color::rgb(218, 222, 230),
            vg::Color::rgb(104, 108, 118),
        ),
    );
    let mut rim = vg::Paint::color(vg::Color::rgba(0, 0, 0, 140));
    rim.set_line_width(1.0);
    canvas.stroke_path(&plug, &rim);

    // Strain-relief rubber boot.
    let boot_x = edge_x + dir * 10.0;
    let mut boot = vg::Path::new();
    boot.circle(boot_x, y, 3.2);
    canvas.fill_path(&boot, &vg::Paint::color(vg::Color::rgb(26, 28, 34)));
}

fn draw_slot_highlight(canvas: &mut Canvas, b: BoundingBox, slot: usize, is_target: bool) {
    let (sx, sy, sw, sh) = slot_rect(b.x, b.y, slot);
    let pad = 6.0;
    let mut frame = vg::Path::new();
    frame.rounded_rect(sx - pad, sy - pad, sw + pad * 2.0, sh + pad * 2.0, 14.0);
    if is_target {
        canvas.fill_path(&frame, &vg::Paint::color(vg::Color::rgba(255, 178, 64, 34)));
        let mut stroke = vg::Paint::color(vg::Color::rgba(255, 190, 76, 235));
        stroke.set_line_width(2.5);
        canvas.stroke_path(&frame, &stroke);
    } else {
        let mut stroke = vg::Paint::color(vg::Color::rgba(255, 255, 255, 95));
        stroke.set_line_width(1.8);
        canvas.stroke_path(&frame, &stroke);
    }
}

// ---------------------------------------------------------------------------------------------
// Isolated Power Supply Unit (PSU)
// ---------------------------------------------------------------------------------------------

/// State snapshot for the board-mounted isolated 9V DC power supply brick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PsuVisualState {
    pub slot_active: [bool; 7],
    pub total_ma: u16,
    pub show_dc_cables: bool,
}

impl Data for PsuVisualState {
    fn same(&self, other: &Self) -> bool {
        self == other
    }
}

/// Brushed matte-black isolated 9V DC power supply panel with 7 individual output LEDs,
/// current draw bar, and cooling vents.
pub struct PowerSupplyPlate<L: Lens<Target = PsuVisualState>> {
    state: L,
}

impl<L: Lens<Target = PsuVisualState>> PowerSupplyPlate<L> {
    pub fn new(cx: &mut Context, state: L) -> Handle<'_, Self> {
        Self { state }
            .build(cx, |_| {})
            .bind(state, |mut handle, _| handle.needs_redraw())
            .hoverable(false)
    }
}

impl<L: Lens<Target = PsuVisualState>> View for PowerSupplyPlate<L> {
    fn element(&self) -> Option<&'static str> {
        Some("psu-plate")
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &mut Canvas) {
        let b = cx.bounds();
        if b.w < 10.0 || b.h < 10.0 {
            return;
        }
        let st = self.state.get(cx);
        let radius = 10.0;

        // Shadow.
        let shadow = vg::Paint::box_gradient(
            b.x,
            b.y + 4.0,
            b.w,
            b.h,
            radius,
            14.0,
            vg::Color::rgba(0, 0, 0, 175),
            vg::Color::rgba(0, 0, 0, 0),
        );
        let mut sp = vg::Path::new();
        sp.rect(b.x - 16.0, b.y - 12.0, b.w + 32.0, b.h + 36.0);
        canvas.fill_path(&sp, &shadow);

        // Anodized black aluminum brick body.
        let mut body = vg::Path::new();
        body.rounded_rect(b.x, b.y, b.w, b.h, radius);
        canvas.fill_path(
            &body,
            &vg::Paint::linear_gradient_stops(
                b.x,
                b.y,
                b.x,
                b.y + b.h,
                [
                    (0.0, vg::Color::rgb(44, 48, 56)),
                    (0.45, vg::Color::rgb(26, 28, 34)),
                    (1.0, vg::Color::rgb(16, 17, 21)),
                ],
            ),
        );

        // Metallic edge bevel.
        let mut edge = vg::Path::new();
        edge.rounded_rect(b.x + 0.5, b.y + 0.5, b.w - 1.0, b.h - 1.0, radius);
        let mut ep = vg::Paint::linear_gradient(
            b.x,
            b.y,
            b.x,
            b.y + b.h,
            vg::Color::rgba(255, 255, 255, 65),
            vg::Color::rgba(0, 0, 0, 160),
        );
        ep.set_line_width(1.2);
        canvas.stroke_path(&edge, &ep);

        // Side heat-sink cooling vents.
        let mut vents = vg::Path::new();
        for i in 0..5 {
            let vy = b.y + 22.0 + i as f32 * 8.0;
            vents.rounded_rect(b.x + 5.0, vy, 6.0, 3.0, 1.5);
            vents.rounded_rect(b.x + b.w - 11.0, vy, 6.0, 3.0, 1.5);
        }
        canvas.fill_path(&vents, &vg::Paint::color(vg::Color::rgb(8, 9, 12)));

        // Top 7 isolated 9V DC output barrel jacks + individual status LEDs.
        let port_y = b.y + 11.0;
        let led_y = b.y + 23.0;
        let span = b.w - 44.0;
        for (i, &active) in st.slot_active.iter().enumerate() {
            let px = b.x + 22.0 + i as f32 * (span / 6.0);

            // DC barrel jack socket.
            let mut jack = vg::Path::new();
            jack.circle(px, port_y, 4.2);
            canvas.fill_path(&jack, &vg::Paint::color(vg::Color::rgb(10, 11, 14)));
            let mut pin = vg::Path::new();
            pin.circle(px, port_y, 1.3);
            canvas.fill_path(&pin, &vg::Paint::color(vg::Color::rgb(175, 180, 190)));

            // Isolated output LED (green when pedal engaged, dim emerald when bypassed).
            if active {
                let mut glow = vg::Path::new();
                glow.circle(px, led_y, 6.5);
                canvas.fill_path(
                    &glow,
                    &vg::Paint::radial_gradient(
                        px,
                        led_y,
                        1.0,
                        6.5,
                        vg::Color::rgba(64, 232, 136, 120),
                        vg::Color::rgba(64, 232, 136, 0),
                    ),
                );
            }
            let mut led = vg::Path::new();
            led.circle(px, led_y, 2.5);
            canvas.fill_path(
                &led,
                &vg::Paint::color(if active {
                    vg::Color::rgb(96, 245, 158)
                } else {
                    vg::Color::rgb(24, 54, 38)
                }),
            );
        }

        // Load meter bar near the bottom.
        let bar_x = b.x + 16.0;
        let bar_y = b.y + b.h - 24.0;
        let bar_w = b.w - 32.0;
        let bar_h = 6.0;
        let mut track = vg::Path::new();
        track.rounded_rect(bar_x, bar_y, bar_w, bar_h, 3.0);
        canvas.fill_path(&track, &vg::Paint::color(vg::Color::rgb(10, 11, 14)));

        let frac = (st.total_ma as f32 / PSU_MAX_MA as f32).clamp(0.0, 1.0);
        if frac > 0.005 {
            let mut fill = vg::Path::new();
            fill.rounded_rect(bar_x, bar_y, (bar_w * frac).max(4.0), bar_h, 3.0);
            canvas.fill_path(
                &fill,
                &vg::Paint::linear_gradient(
                    bar_x,
                    bar_y,
                    bar_x + bar_w,
                    bar_y,
                    vg::Color::rgb(64, 224, 136),
                    vg::Color::rgb(255, 186, 62),
                ),
            );
        }

        // Corner hex screws.
        for (sx, sy) in [
            (b.x + 10.0, b.y + b.h - 10.0),
            (b.x + b.w - 10.0, b.y + b.h - 10.0),
        ] {
            let mut screw = vg::Path::new();
            screw.circle(sx, sy, 2.8);
            canvas.fill_path(&screw, &vg::Paint::color(vg::Color::rgb(92, 96, 108)));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// 1/4" Patchbay Jack Socket
// ---------------------------------------------------------------------------------------------

/// A realistic 1/4" chrome locking jack socket for the Input / Output patchbay strips.
pub struct JackSocket;

impl JackSocket {
    pub fn new(cx: &mut Context) -> Handle<'_, Self> {
        Self.build(cx, |_| {}).hoverable(false)
    }
}

impl View for JackSocket {
    fn element(&self) -> Option<&'static str> {
        Some("jack-socket")
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &mut Canvas) {
        let b = cx.bounds();
        let size = b.w.min(b.h);
        if size < 6.0 {
            return;
        }
        let cxp = b.x + b.w * 0.5;
        let cyp = b.y + b.h * 0.5;
        let r = size * 0.46;

        // Outer washer ring.
        let mut washer = vg::Path::new();
        washer.circle(cxp, cyp, r);
        canvas.fill_path(
            &washer,
            &vg::Paint::linear_gradient(
                cxp - r,
                cyp - r,
                cxp + r,
                cyp + r,
                vg::Color::rgb(220, 224, 232),
                vg::Color::rgb(78, 82, 92),
            ),
        );

        // Hex nut.
        let nut_r = r * 0.82;
        let mut nut = vg::Path::new();
        for i in 0..6 {
            let a = i as f32 / 6.0 * std::f32::consts::TAU + std::f32::consts::FRAC_PI_6;
            let (px, py) = (cxp + a.cos() * nut_r, cyp + a.sin() * nut_r);
            if i == 0 {
                nut.move_to(px, py);
            } else {
                nut.line_to(px, py);
            }
        }
        nut.close();
        canvas.fill_path(
            &nut,
            &vg::Paint::linear_gradient(
                cxp - nut_r,
                cyp - nut_r,
                cxp + nut_r,
                cyp + nut_r,
                vg::Color::rgb(172, 176, 188),
                vg::Color::rgb(108, 112, 124),
            ),
        );

        // Inner barrel sleeve.
        let mut sleeve = vg::Path::new();
        sleeve.circle(cxp, cyp, r * 0.56);
        canvas.fill_path(&sleeve, &vg::Paint::color(vg::Color::rgb(212, 216, 224)));

        // Dark 1/4" bore.
        let mut bore = vg::Path::new();
        bore.circle(cxp, cyp, r * 0.38);
        canvas.fill_path(&bore, &vg::Paint::color(vg::Color::rgb(10, 11, 14)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_at_point_maps_every_pedal_slot_and_clamps_bay8() {
        for slot in 0..7 {
            let (sx, sy, sw, sh) = slot_rect(100.0, 50.0, slot);
            let hit = slot_at_point(100.0, 50.0, DECK_W, DECK_H, sx + sw * 0.5, sy + sh * 0.5);
            assert_eq!(hit, Some(slot), "center of slot {slot} should hit itself");
        }
        // Bay 8 (PSU/MIDI) clamps to slot 6.
        let (sx, sy, sw, sh) = slot_rect(100.0, 50.0, 7);
        assert_eq!(
            slot_at_point(100.0, 50.0, DECK_W, DECK_H, sx + sw * 0.5, sy + sh * 0.5),
            Some(6)
        );
        // Outside deck returns None.
        assert_eq!(slot_at_point(100.0, 50.0, DECK_W, DECK_H, 10.0, 10.0), None);
    }
}
