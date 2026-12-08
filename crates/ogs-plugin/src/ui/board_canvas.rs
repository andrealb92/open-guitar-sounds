//! Real pedalboard chassis, patch cable routing, 9V DC power harness, isolated power supply
//! brick, and 1/4" patchbay jack socket widgets.

use nih_plug_vizia::vizia::prelude::*;
use nih_plug_vizia::vizia::vg;
use parking_lot::Mutex;
use std::sync::Arc;

use super::theme::{CableJacket, CableRouting, PEDALS, PSU_MAX_MA, PX_PER_MM};

/// Horizontal padding from the pedalboard deck edge to the outer pedals.
pub const DECK_PAD_X: f32 = 34.0;
/// Vertical padding from the pedalboard deck edge to the top/bottom pedal rows.
pub const DECK_PAD_Y: f32 = 14.0;
/// Gap between adjacent pedals in a row, in millimetres (room for 1/4" plugs).
pub const PEDAL_GAP_MM: f32 = 24.0;
/// Gap between adjacent pedals in a row, in logical pixels.
pub const PEDAL_GAP: f32 = PEDAL_GAP_MM * PX_PER_MM;
/// Vertical gap between the two pedal rows (centre cable channel), in millimetres.
pub const ROW_GAP_MM: f32 = 32.0;
/// Vertical gap between the two pedal rows, in logical pixels.
pub const ROW_GAP: f32 = ROW_GAP_MM * PX_PER_MM;
/// Thin editor strip above each pedal (drag handle, slot number, reorder arrows).
pub const STRIP_H: f32 = 14.0;
/// Width of the isolated power supply / MIDI column, in millimetres.
pub const PSU_COL_MM: f32 = 150.0;
/// Width of the isolated power supply / MIDI column, in logical pixels.
pub const PSU_COL_W: f32 = PSU_COL_MM * PX_PER_MM;
/// Widest possible row: the CE-1 plus the three widest compact pedals and their gaps
/// (260 + 94 + 73 + 73 + 3 * 24 = 572 mm). A unit test keeps this in sync with `PEDALS`.
pub const MAX_ROW_MM: f32 = 572.0;

/// Total logical width of the pedalboard deck. Fixed so reordering never resizes the board.
pub const DECK_W: f32 = DECK_PAD_X * 2.0 + MAX_ROW_MM * PX_PER_MM;
/// Total logical height of the pedalboard deck. The CE-1 contributes its depth to exactly one
/// row, so the sum of both rows is constant regardless of chain order.
pub const DECK_H: f32 = DECK_PAD_Y * 2.0 + (180.0 + 129.0) * PX_PER_MM + 2.0 * STRIP_H + ROW_GAP;

/// An axis-aligned rectangle in deck coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }

    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w * 0.5, self.y + self.h * 0.5)
    }
}

/// Physical placement of the seven pedals and the power/MIDI column for one chain order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoardLayout {
    /// Height of each row, including the editor strip above its pedals.
    pub row_h: [f32; 2],
    /// Top edge of each row.
    pub row_y: [f32; 2],
    /// Face rectangle (without the editor strip) of the pedal at each chain position.
    pub pedals: [Rect; 7],
    /// Power supply / MIDI column.
    pub psu: Rect,
    /// Row that holds the power supply / MIDI column.
    pub psu_row: usize,
}

/// Face size of a pedal in logical pixels, from its real enclosure dimensions.
pub fn pedal_face_size(idx: usize) -> (f32, f32) {
    let spec = PEDALS[idx];
    (spec.width_mm * PX_PER_MM, spec.depth_mm * PX_PER_MM)
}

/// Side 1/4" jack height as a fraction of the pedal depth, per model.
pub fn jack_y_frac(idx: usize) -> f32 {
    match idx {
        2 => 0.20, // CE-1 jacks sit on the top panel
        3 => 0.34, // MXR
        _ => 0.28, // TS and Boss compacts
    }
}

/// Computes the physical board layout for a chain order (pedal indices by chain position).
pub fn compute_layout(order: &[usize; 7]) -> BoardLayout {
    let mut row_h = [0.0f32; 2];
    let mut row_w = [0.0f32; 2];
    for (pos, &idx) in order.iter().enumerate() {
        let row = pos / 4;
        let (w, h) = pedal_face_size(idx);
        row_h[row] = row_h[row].max(h);
        row_w[row] += w;
    }
    row_h[0] += STRIP_H;
    row_h[1] += STRIP_H;
    let row_y = [DECK_PAD_Y, DECK_PAD_Y + row_h[0] + ROW_GAP];

    let mut pedals = [Rect::default(); 7];
    let mut next_x = [DECK_PAD_X; 2];
    for (pos, &idx) in order.iter().enumerate() {
        let row = pos / 4;
        let (w, h) = pedal_face_size(idx);
        let face_y = row_y[row] + row_h[row] - h;
        pedals[pos] = Rect {
            x: next_x[row],
            y: face_y,
            w,
            h,
        };
        next_x[row] += w + PEDAL_GAP;
    }

    // Place the power/MIDI column at the far right of the row with fewer pedals.
    let free0 = DECK_W - DECK_PAD_X - (next_x[0] - PEDAL_GAP);
    let free1 = DECK_W - DECK_PAD_X - (next_x[1] - PEDAL_GAP);
    let psu_row = if free1 >= PSU_COL_W + PEDAL_GAP {
        1
    } else if free0 >= PSU_COL_W + PEDAL_GAP {
        0
    } else {
        1
    };
    let psu = Rect {
        x: DECK_W - DECK_PAD_X - PSU_COL_W,
        y: row_y[psu_row] + STRIP_H,
        w: PSU_COL_W,
        h: row_h[psu_row] - STRIP_H,
    };

    BoardLayout {
        row_h,
        row_y,
        pedals,
        psu,
        psu_row,
    }
}

/// Returns the chain position whose pedal is nearest to `(px, py)` inside the deck.
pub fn pedal_at_point(layout: &BoardLayout, px: f32, py: f32) -> Option<usize> {
    if px < 0.0 || px > DECK_W || py < 0.0 || py > DECK_H {
        return None;
    }
    for (pos, rect) in layout.pedals.iter().enumerate() {
        if rect.contains(px, py) {
            return Some(pos);
        }
    }
    let mut best = 0usize;
    let mut best_d = f32::INFINITY;
    for (pos, rect) in layout.pedals.iter().enumerate() {
        let (cx, cy) = rect.center();
        let d = (px - cx) * (px - cx) + (py - cy) * (py - cy);
        if d < best_d {
            best_d = d;
            best = pos;
        }
    }
    Some(best)
}

/// Maps a window-space pointer into a chain position using the deck's rendered bounding box.
pub fn pedal_at_scaled_point(
    deck_bounds: (f32, f32, f32, f32),
    px: f32,
    py: f32,
    order: &[usize; 7],
) -> Option<usize> {
    let (dx, dy, dw, dh) = deck_bounds;
    if dw <= 1.0 || dh <= 1.0 {
        return None;
    }
    let norm_x = (px - dx) / dw * DECK_W;
    let norm_y = (py - dy) / dh * DECK_H;
    let layout = compute_layout(order);
    pedal_at_point(&layout, norm_x, norm_y)
}

/// Snapshot of board visual state consumed by [`PedalboardDeck`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeckVisualState {
    pub cable_routing: CableRouting,
    pub cable_jacket: CableJacket,
    pub show_dc_cables: bool,
    pub dragging_from: Option<usize>,
    pub drag_hover_slot: Option<usize>,
    /// Active/bypass state per chain position `0..7`.
    pub slot_active: [bool; 7],
    /// Pedal index at each chain position.
    pub order: [usize; 7],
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
        let layout = compute_layout(&st.order);

        draw_board_frame(canvas, b);

        // 9V DC harness first, so audio patch cables sit cleanly on top of the DC wires.
        if st.show_dc_cables {
            draw_dc_power_harness(canvas, b, &layout, &st.slot_active);
        }

        if st.cable_routing != CableRouting::Off {
            draw_long_cables(
                canvas,
                b,
                &layout,
                &st.order,
                st.cable_routing,
                st.cable_jacket,
            );
        }
        let _ = (&st.order, st.dragging_from, st.drag_hover_slot);
    }
}

/// Audio patch cables and drag highlights drawn on top of the pedals, like a real board where
/// patch cables loop over the enclosures.
pub struct PatchCableOverlay<L: Lens<Target = DeckVisualState>> {
    state: L,
}

impl<L: Lens<Target = DeckVisualState>> PatchCableOverlay<L> {
    pub fn new(cx: &mut Context, state: L) -> Handle<'_, Self> {
        Self { state }
            .build(cx, |_| {})
            .bind(state, |mut handle, _| handle.needs_redraw())
            .hoverable(false)
    }
}

impl<L: Lens<Target = DeckVisualState>> View for PatchCableOverlay<L> {
    fn element(&self) -> Option<&'static str> {
        Some("patch-cable-overlay")
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &mut Canvas) {
        let b = cx.bounds();
        if b.w < 10.0 || b.h < 10.0 {
            return;
        }
        let st = self.state.get(cx);
        let layout = compute_layout(&st.order);

        if st.cable_routing != CableRouting::Off {
            draw_short_cables(
                canvas,
                b,
                &layout,
                &st.order,
                st.cable_routing,
                st.cable_jacket,
            );
        }

        if let Some(from) = st.dragging_from {
            draw_slot_highlight(canvas, b, &layout, from, false);
        }
        if let (Some(from), Some(hover)) = (st.dragging_from, st.drag_hover_slot) {
            if hover != from {
                draw_slot_highlight(canvas, b, &layout, hover, true);
            }
        }
    }
}

fn draw_board_frame(canvas: &mut Canvas, b: BoundingBox) {
    let radius = 12.0;

    // Soft floor shadow under the board.
    let shadow = vg::Paint::box_gradient(
        b.x + 2.0,
        b.y + 10.0,
        b.w,
        b.h,
        radius,
        34.0,
        vg::Color::rgba(0, 0, 0, 205),
        vg::Color::rgba(0, 0, 0, 0),
    );
    let mut sp = vg::Path::new();
    sp.rect(b.x - 34.0, b.y - 24.0, b.w + 68.0, b.h + 74.0);
    canvas.fill_path(&sp, &shadow);

    // Matte black pedalboard deck.
    let mut board = vg::Path::new();
    board.rounded_rect(b.x, b.y, b.w, b.h, radius);
    canvas.fill_path(
        &board,
        &vg::Paint::linear_gradient_stops(
            b.x,
            b.y,
            b.x,
            b.y + b.h,
            [
                (0.0, vg::Color::rgb(26, 27, 31)),
                (0.35, vg::Color::rgb(18, 19, 22)),
                (1.0, vg::Color::rgb(11, 12, 14)),
            ],
        ),
    );

    // Fine matte grain.
    let mut grain = vg::Path::new();
    let mut seed: u32 = 0x9E37_79B9;
    let count = (b.w * b.h / 400.0) as usize;
    for _ in 0..count {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let fx = (seed >> 8) as f32 / (1u32 << 24) as f32;
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let fy = (seed >> 8) as f32 / (1u32 << 24) as f32;
        grain.rect(
            b.x + 6.0 + fx * (b.w - 12.0),
            b.y + 6.0 + fy * (b.h - 12.0),
            1.0,
            1.0,
        );
    }
    canvas.fill_path(&grain, &vg::Paint::color(vg::Color::rgba(255, 255, 255, 5)));

    // Subtle top-left studio sheen across the deck.
    let mut sheen = vg::Path::new();
    sheen.rect(b.x, b.y, b.w, b.h);
    canvas.fill_path(
        &sheen,
        &vg::Paint::radial_gradient(
            b.x + b.w * 0.22,
            b.y + b.h * 0.12,
            b.h * 0.05,
            b.w * 0.75,
            vg::Color::rgba(255, 255, 255, 10),
            vg::Color::rgba(0, 0, 0, 0),
        ),
    );

    // Brushed aluminium perimeter frame with a dark inner rebate.
    let mut frame_outer = vg::Path::new();
    frame_outer.rounded_rect(b.x + 1.0, b.y + 1.0, b.w - 2.0, b.h - 2.0, radius);
    let mut fo = vg::Paint::linear_gradient_stops(
        b.x,
        b.y,
        b.x + b.w,
        b.y + b.h,
        [
            (0.0, vg::Color::rgb(226, 229, 234)),
            (0.45, vg::Color::rgb(150, 155, 164)),
            (0.7, vg::Color::rgb(196, 200, 208)),
            (1.0, vg::Color::rgb(108, 112, 120)),
        ],
    );
    fo.set_line_width(2.6);
    canvas.stroke_path(&frame_outer, &fo);

    let mut frame_inner = vg::Path::new();
    frame_inner.rounded_rect(b.x + 4.5, b.y + 4.5, b.w - 9.0, b.h - 9.0, radius - 3.0);
    let mut fi = vg::Paint::linear_gradient(
        b.x,
        b.y,
        b.x,
        b.y + b.h,
        vg::Color::rgba(0, 0, 0, 190),
        vg::Color::rgba(255, 255, 255, 40),
    );
    fi.set_line_width(1.0);
    canvas.stroke_path(&frame_inner, &fi);

    // Corner and mid-edge Phillips screws, like a Pedaltrain-style frame.
    let screws = [
        (b.x + 12.0, b.y + 12.0),
        (b.x + b.w - 12.0, b.y + 12.0),
        (b.x + 12.0, b.y + b.h - 12.0),
        (b.x + b.w - 12.0, b.y + b.h - 12.0),
        (b.x + b.w * 0.5, b.y + 10.0),
        (b.x + b.w * 0.5, b.y + b.h - 10.0),
    ];
    for (sx, sy) in screws {
        draw_frame_screw(canvas, sx, sy, 4.2);
    }
}

/// Recessed Phillips screw head set into the aluminium frame.
fn draw_frame_screw(canvas: &mut Canvas, cx: f32, cy: f32, r: f32) {
    let mut head = vg::Path::new();
    head.circle(cx, cy, r);
    canvas.fill_path(
        &head,
        &vg::Paint::radial_gradient(
            cx - r * 0.3,
            cy - r * 0.3,
            0.0,
            r * 1.3,
            vg::Color::rgb(206, 210, 218),
            vg::Color::rgb(62, 66, 74),
        ),
    );
    let mut rim = vg::Paint::color(vg::Color::rgba(0, 0, 0, 170));
    rim.set_line_width(0.9);
    canvas.stroke_path(&head, &rim);

    let slot = r * 0.58;
    let mut cross = vg::Path::new();
    cross.move_to(cx - slot, cy);
    cross.line_to(cx + slot, cy);
    cross.move_to(cx, cy - slot);
    cross.line_to(cx, cy + slot);
    let mut sp = vg::Paint::color(vg::Color::rgba(14, 16, 20, 200));
    sp.set_line_width(1.2);
    canvas.stroke_path(&cross, &sp);
}

fn draw_dc_power_harness(
    canvas: &mut Canvas,
    b: BoundingBox,
    layout: &BoardLayout,
    slot_active: &[bool; 7],
) {
    let psu = layout.psu;
    let bus_y = b.y + layout.row_y[1] - ROW_GAP * 0.5;

    for (pos, &active) in slot_active.iter().enumerate() {
        let face = layout.pedals[pos];
        let jack_x = b.x + face.x + face.w * 0.5;
        let jack_y = b.y + face.y - 3.0;
        let port_x = b.x + psu.x + 22.0 + pos as f32 * ((psu.w - 44.0) / 6.0);
        let port_y = b.y + psu.y + 14.0;

        let alpha = if active { 215 } else { 115 };
        let wire_col = vg::Color::rgba(20, 22, 26, alpha);
        let stripe_col = vg::Color::rgba(190, 52, 48, if active { 165 } else { 70 });

        let mut path = vg::Path::new();
        let lane_y = bus_y + (pos as f32 - 3.0) * 2.2;
        path.move_to(port_x, port_y);
        path.bezier_to(port_x, lane_y, jack_x + 18.0, lane_y, jack_x, lane_y);
        if pos / 4 == 0 {
            path.line_to(jack_x, jack_y + 10.0);
            path.line_to(jack_x, jack_y);
        } else {
            path.line_to(jack_x, jack_y - 10.0);
            path.line_to(jack_x, jack_y);
        }

        let mut sh_paint = vg::Paint::color(vg::Color::rgba(0, 0, 0, 100));
        sh_paint.set_line_width(4.2);
        sh_paint.set_line_cap(vg::LineCap::Round);
        sh_paint.set_line_join(vg::LineJoin::Round);
        canvas.stroke_path(&path, &sh_paint);

        let mut wire_paint = vg::Paint::color(wire_col);
        wire_paint.set_line_width(2.6);
        wire_paint.set_line_cap(vg::LineCap::Round);
        wire_paint.set_line_join(vg::LineJoin::Round);
        canvas.stroke_path(&path, &wire_paint);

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

/// Input cable and the short patch loops between adjacent pedals in each row.
fn draw_short_cables(
    canvas: &mut Canvas,
    b: BoundingBox,
    layout: &BoardLayout,
    order: &[usize; 7],
    routing: CableRouting,
    jacket: CableJacket,
) {
    let (base_rgb, hi_rgb) = jacket.colors();

    let jack_in = |pos: usize| -> (f32, f32) {
        let r = layout.pedals[pos];
        (b.x + r.x, b.y + r.y + r.h * jack_y_frac(order[pos]))
    };
    let jack_out = |pos: usize| -> (f32, f32) {
        let r = layout.pedals[pos];
        (b.x + r.x + r.w, b.y + r.y + r.h * jack_y_frac(order[pos]))
    };

    // Input cable from the left patchbay to the first pedal.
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

    for pos in 0..3 {
        draw_adjacent_patch(
            canvas,
            jack_out(pos).0,
            jack_out(pos).1,
            jack_in(pos + 1).0,
            jack_in(pos + 1).1,
            routing,
            base_rgb,
            hi_rgb,
        );
    }
    for pos in 4..6 {
        draw_adjacent_patch(
            canvas,
            jack_out(pos).0,
            jack_out(pos).1,
            jack_in(pos + 1).0,
            jack_in(pos + 1).1,
            routing,
            base_rgb,
            hi_rgb,
        );
    }
}

/// Row-transition and output runs, drawn behind the pedal enclosures like cables tucked under
/// the board.
fn draw_long_cables(
    canvas: &mut Canvas,
    b: BoundingBox,
    layout: &BoardLayout,
    order: &[usize; 7],
    routing: CableRouting,
    jacket: CableJacket,
) {
    let (base_rgb, hi_rgb) = jacket.colors();
    let jack_in = |pos: usize| -> (f32, f32) {
        let r = layout.pedals[pos];
        (b.x + r.x, b.y + r.y + r.h * jack_y_frac(order[pos]))
    };
    let jack_out = |pos: usize| -> (f32, f32) {
        let r = layout.pedals[pos];
        (b.x + r.x + r.w, b.y + r.y + r.h * jack_y_frac(order[pos]))
    };

    // Row transition: position 3 OUT -> centre channel -> position 4 IN.
    let (o3x, o3y) = jack_out(3);
    let (i4x, i4y) = jack_in(4);
    let mid_y = b.y + layout.row_y[1] - ROW_GAP * 0.5;
    draw_pancake_plug(canvas, o3x, o3y, true);
    draw_pancake_plug(canvas, i4x, i4y, false);
    {
        let mut p = vg::Path::new();
        match routing {
            CableRouting::Tidy => {
                let rx = o3x + 16.0;
                let lx = i4x - 16.0;
                p.move_to(o3x + 9.0, o3y);
                p.bezier_to(rx, o3y, rx, o3y + 20.0, rx, mid_y - 10.0);
                p.bezier_to(rx, mid_y, rx - 14.0, mid_y, rx - 30.0, mid_y);
                p.line_to(lx + 30.0, mid_y);
                p.bezier_to(lx, mid_y, lx, mid_y + 12.0, lx, i4y - 16.0);
                p.bezier_to(lx, i4y, lx + 8.0, i4y, i4x - 9.0, i4y);
            }
            CableRouting::Studio => {
                let rx = o3x + 22.0;
                let lx = i4x - 22.0;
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

    // Output cable from the last pedal around the bottom edge to the right patchbay.
    let (o6x, o6y) = jack_out(6);
    draw_pancake_plug(canvas, o6x, o6y, true);
    let out_x = b.x + b.w - 8.0;
    let out_y = b.y + layout.row_y[1] + layout.row_h[1] * 0.55;
    {
        let mut p = vg::Path::new();
        let drop_x = o6x + 22.0;
        let under_y = b.y + b.h - 12.0;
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
        CableRouting::Tidy => 40.0,
        CableRouting::Studio => 56.0,
        CableRouting::Off => 0.0,
    };
    draw_cable_curve(
        canvas,
        x0,
        oy,
        x0 + 14.0,
        oy - sag,
        x1 - 14.0,
        iy - sag,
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
    let mut shadow = vg::Paint::color(vg::Color::rgba(0, 0, 0, 145));
    shadow.set_line_width(8.0);
    shadow.set_line_cap(vg::LineCap::Round);
    shadow.set_line_join(vg::LineJoin::Round);
    canvas.stroke_path(path, &shadow);

    let mut outer = vg::Paint::color(vg::Color::rgb(12, 13, 16));
    outer.set_line_width(6.2);
    outer.set_line_cap(vg::LineCap::Round);
    outer.set_line_join(vg::LineJoin::Round);
    canvas.stroke_path(path, &outer);

    let mut body = vg::Paint::color(vg::Color::rgb(base_rgb[0], base_rgb[1], base_rgb[2]));
    body.set_line_width(4.6);
    body.set_line_cap(vg::LineCap::Round);
    body.set_line_join(vg::LineJoin::Round);
    canvas.stroke_path(path, &body);

    let mut hi = vg::Paint::color(vg::Color::rgba(hi_rgb[0], hi_rgb[1], hi_rgb[2], 150));
    hi.set_line_width(1.6);
    hi.set_line_cap(vg::LineCap::Round);
    hi.set_line_join(vg::LineJoin::Round);
    canvas.stroke_path(path, &hi);
}

/// Draws a right-angle 1/4" pancake TS plug emerging from a pedal's left or right side jack.
fn draw_pancake_plug(canvas: &mut Canvas, edge_x: f32, y: f32, right_side: bool) {
    let dir = if right_side { 1.0 } else { -1.0 };

    let nut_x = if right_side { edge_x } else { edge_x - 4.0 };
    let mut nut = vg::Path::new();
    nut.rounded_rect(nut_x, y - 6.0, 4.0, 12.0, 1.0);
    canvas.fill_path(&nut, &vg::Paint::color(vg::Color::rgb(180, 184, 194)));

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

    let boot_x = edge_x + dir * 10.0;
    let mut boot = vg::Path::new();
    boot.circle(boot_x, y, 3.2);
    canvas.fill_path(&boot, &vg::Paint::color(vg::Color::rgb(26, 28, 34)));
}

fn draw_slot_highlight(
    canvas: &mut Canvas,
    b: BoundingBox,
    layout: &BoardLayout,
    pos: usize,
    is_target: bool,
) {
    let r = layout.pedals[pos];
    let pad = 5.0;
    let mut frame = vg::Path::new();
    frame.rounded_rect(
        b.x + r.x - pad,
        b.y + r.y - pad,
        r.w + pad * 2.0,
        r.h + pad * 2.0,
        12.0,
    );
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
    use ogs_core::board::index_to_order7;

    fn overlaps(a: Rect, b: Rect) -> bool {
        a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
    }

    #[test]
    fn layout_uses_real_relative_sizes() {
        let order = index_to_order7(0);
        let layout = compute_layout(&order);
        // The CE-1 is a large landscape console; the compacts are roughly half its width.
        let ce1 = (0..7)
            .find(|&pos| order[pos] == 2)
            .map(|pos| layout.pedals[pos])
            .unwrap();
        let boss = (0..7)
            .find(|&pos| order[pos] == 1)
            .map(|pos| layout.pedals[pos])
            .unwrap();
        assert!(ce1.w > boss.w * 3.0);
        assert!(ce1.h > boss.h);
    }

    #[test]
    fn every_pedal_center_hits_its_own_position() {
        let order = index_to_order7(0);
        let layout = compute_layout(&order);
        for pos in 0..7 {
            let r = layout.pedals[pos];
            let (cx, cy) = r.center();
            assert_eq!(pedal_at_point(&layout, cx, cy), Some(pos));
        }
        // Outside the deck returns None.
        assert_eq!(pedal_at_point(&layout, -10.0, -10.0), None);
    }

    #[test]
    fn deck_constants_cover_every_real_row() {
        let mut widths: Vec<f32> = PEDALS.iter().map(|p| p.width_mm).collect();
        widths.sort_by(|a, b| b.partial_cmp(a).unwrap());
        let widest = widths[..4].iter().sum::<f32>() + 3.0 * PEDAL_GAP_MM;
        assert!(
            widest <= MAX_ROW_MM + 0.01,
            "MAX_ROW_MM={MAX_ROW_MM} < widest real row {widest}"
        );
        assert!(
            MAX_ROW_MM - widest < 1.0,
            "MAX_ROW_MM should be the tight real maximum"
        );

        let mut depths: Vec<f32> = PEDALS.iter().map(|p| p.depth_mm).collect();
        depths.sort_by(|a, b| b.partial_cmp(a).unwrap());
        let real_rows = depths[0] + depths[1];
        let deck_rows = (DECK_H - DECK_PAD_Y * 2.0 - 2.0 * STRIP_H - ROW_GAP) / PX_PER_MM;
        assert!(
            (deck_rows - real_rows).abs() < 0.01,
            "DECK_H rows {deck_rows} mm do not match the two deepest pedals {real_rows} mm"
        );
    }

    #[test]
    fn every_chain_order_fits_and_never_overlaps() {
        for index in 0..5040 {
            let order = index_to_order7(index);
            let layout = compute_layout(&order);
            for (pos, r) in layout.pedals.iter().enumerate() {
                assert!(
                    r.x >= 0.0 && r.y >= 0.0,
                    "pedal {pos} starts outside the deck for order {index}"
                );
                assert!(
                    r.x + r.w <= DECK_W + 0.01 && r.y + r.h <= DECK_H + 0.01,
                    "pedal {pos} overflows the deck for order {index}"
                );
            }
            let psu = layout.psu;
            assert!(
                psu.x >= 0.0
                    && psu.y >= 0.0
                    && psu.x + psu.w <= DECK_W + 0.01
                    && psu.y + psu.h <= DECK_H + 0.01,
                "PSU overflows the deck for order {index}"
            );
            for i in 0..7 {
                for j in (i + 1)..7 {
                    assert!(
                        !overlaps(layout.pedals[i], layout.pedals[j]),
                        "pedals {i} and {j} overlap for order {index}"
                    );
                }
                assert!(
                    !overlaps(layout.pedals[i], psu),
                    "pedal {i} overlaps the PSU for order {index}"
                );
            }
        }
    }

    #[test]
    fn scaled_hit_testing_works_for_a_reordered_chain() {
        let order = [2usize, 0, 1, 3, 4, 5, 6];
        let layout = compute_layout(&order);
        let bounds = (37.0, 11.0, 900.0, 640.0);
        for (pos, r) in layout.pedals.iter().enumerate() {
            let (cx, cy) = r.center();
            let px = bounds.0 + cx / DECK_W * bounds.2;
            let py = bounds.1 + cy / DECK_H * bounds.3;
            assert_eq!(
                pedal_at_scaled_point(bounds, px, py, &order),
                Some(pos),
                "scaled center of position {pos} did not hit itself"
            );
        }
    }
}
