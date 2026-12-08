//! Custom-drawn widgets for the editor: hardware-authentic knobs, LEDs, footswitches,
//! stompbox enclosures, drag handles, level meters, logo and backdrop.
//!
//! Everything is drawn with the vizia canvas (femtovg) so the editor does not depend on bitmap
//! assets and scales cleanly with the window DPI.

use nih_plug::prelude::*;
use nih_plug_vizia::vizia::prelude::*;
use nih_plug_vizia::vizia::vg;
use nih_plug_vizia::widgets::param_base::ParamWidgetBase;
use nih_plug_vizia::widgets::util::ModifiersExt;
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

use super::theme::{EnclosureStyle, FootswitchStyle, KnobStyle, Palette};

/// Angle (degrees from 12 o'clock) swept by a knob on each side of its centre position.
const KNOB_SWEEP_DEG: f32 = 140.0;
/// Normalised value change per pixel of vertical mouse travel.
const DRAG_PER_PIXEL: f32 = 1.0 / 220.0;
/// Multiplier applied to the drag speed while Shift is held.
const FINE_DRAG_FACTOR: f32 = 0.12;

fn rgba(c: [u8; 4], alpha: f32) -> vg::Color {
    vg::Color::rgba(
        c[0],
        c[1],
        c[2],
        (c[3] as f32 * alpha.clamp(0.0, 1.0)) as u8,
    )
}

/// True when the mouse cursor is over `b`.
fn mouse_inside(cx: &DrawContext, b: &BoundingBox) -> bool {
    let m = cx.mouse();
    m.cursorx >= b.x && m.cursorx <= b.x + b.w && m.cursory >= b.y && m.cursory <= b.y + b.h
}

fn rgb(c: [u8; 3]) -> vg::Color {
    vg::Color::rgb(c[0], c[1], c[2])
}

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t) as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t) as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t) as u8,
    ]
}

// ---------------------------------------------------------------------------------------------
// Knob
// ---------------------------------------------------------------------------------------------

/// A rotary control bound to a [`FloatParam`]-like parameter, rendered in a specific stompbox
/// hardware knob style.
///
/// Drag vertically to change the value, hold Shift for fine control, scroll for steps, and
/// double-click (or Ctrl/Cmd-click) to reset to the default.
pub struct Knob {
    param_base: ParamWidgetBase,
    /// Kept so a gesture still open when the knob is destroyed can be closed in `Drop`.
    gui: Arc<dyn GuiContext>,
    param_ptr: ParamPtr,
    accent: [u8; 3],
    style: KnobStyle,
    drag_active: bool,
    last_y: f32,
    scrolled_lines: f32,
}

impl Knob {
    pub fn new<L, Params, P, FMap>(
        cx: &mut Context,
        gui: Arc<dyn GuiContext>,
        params: L,
        params_to_param: FMap,
        accent: [u8; 3],
        style: KnobStyle,
    ) -> Handle<'_, Self>
    where
        L: Lens<Target = Params> + Clone,
        Params: Clone + 'static,
        P: Param + 'static,
        FMap: Fn(&Params) -> &P + Copy + 'static,
    {
        let value_lens =
            ParamWidgetBase::make_lens(params, params_to_param, |p| p.modulated_normalized_value());
        let param_ptr = params_to_param(&params.get(cx)).as_ptr();
        Self {
            param_base: ParamWidgetBase::new(cx, params, params_to_param),
            gui,
            param_ptr,
            accent,
            style,
            drag_active: false,
            last_y: 0.0,
            scrolled_lines: 0.0,
        }
        .build(cx, |_| {})
        .bind(value_lens, |mut handle, _| handle.needs_redraw())
    }

    fn begin_drag(&mut self, cx: &mut EventContext) {
        if self.drag_active {
            return;
        }
        self.drag_active = true;
        cx.capture();
        cx.focus();
        cx.set_active(true);
        self.param_base.begin_set_parameter(cx);
        self.last_y = cx.mouse().cursory;
    }

    fn end_drag(&mut self, cx: &mut EventContext) {
        if self.drag_active {
            self.drag_active = false;
            cx.release();
            cx.set_active(false);
            self.param_base.end_set_parameter(cx);
        }
    }

    fn reset(&self, cx: &mut EventContext) {
        self.param_base.begin_set_parameter(cx);
        self.param_base
            .set_normalized_value(cx, self.param_base.default_normalized_value());
        self.param_base.end_set_parameter(cx);
    }
}

impl Drop for Knob {
    fn drop(&mut self) {
        if self.drag_active {
            // SAFETY: `param_ptr` points into the plugin's params, which outlive the editor, and
            // the gesture was opened by this knob through the same context.
            unsafe { self.gui.raw_end_set_parameter(self.param_ptr) };
        }
    }
}

impl View for Knob {
    fn element(&self) -> Option<&'static str> {
        Some("knob")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|window_event, meta| match window_event {
            WindowEvent::MouseDown(MouseButton::Left) => {
                if cx.modifiers().command() {
                    self.end_drag(cx);
                    self.reset(cx);
                } else {
                    self.begin_drag(cx);
                }
                meta.consume();
            }
            WindowEvent::MouseDoubleClick(MouseButton::Left)
            | WindowEvent::MouseDown(MouseButton::Right) => {
                self.end_drag(cx);
                self.reset(cx);
                meta.consume();
            }
            WindowEvent::MouseUp(MouseButton::Left) => {
                if self.drag_active {
                    self.end_drag(cx);
                    meta.consume();
                }
            }
            WindowEvent::MouseMove(_x, y) => {
                if self.drag_active {
                    let dy = self.last_y - *y;
                    self.last_y = *y;
                    let factor = if cx.modifiers().shift() {
                        FINE_DRAG_FACTOR
                    } else {
                        1.0
                    };
                    let current = self.param_base.unmodulated_normalized_value();
                    let next = (current + dy * DRAG_PER_PIXEL * factor).clamp(0.0, 1.0);
                    self.param_base.set_normalized_value(cx, next);
                }
            }
            WindowEvent::MouseScroll(_x, y) => {
                if y.is_finite() {
                    self.scrolled_lines += y;
                }
                self.scrolled_lines = self.scrolled_lines.clamp(-16.0, 16.0);
                if self.scrolled_lines.abs() >= 1.0 {
                    let finer = cx.modifiers().shift();
                    if !self.drag_active {
                        self.param_base.begin_set_parameter(cx);
                    }
                    let mut value = self.param_base.unmodulated_normalized_value();
                    while self.scrolled_lines >= 1.0 {
                        value = self.param_base.next_normalized_step(value, finer);
                        self.param_base.set_normalized_value(cx, value);
                        self.scrolled_lines -= 1.0;
                    }
                    while self.scrolled_lines <= -1.0 {
                        value = self.param_base.previous_normalized_step(value, finer);
                        self.param_base.set_normalized_value(cx, value);
                        self.scrolled_lines += 1.0;
                    }
                    if !self.drag_active {
                        self.param_base.end_set_parameter(cx);
                    }
                }
                meta.consume();
            }
            _ => {}
        });
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &mut Canvas) {
        let b = cx.bounds();
        if b.w <= 1.0 || b.h <= 1.0 {
            return;
        }
        let value = self.param_base.modulated_normalized_value().clamp(0.0, 1.0);
        let cxp = b.x + b.w * 0.5;
        let cyp = b.y + b.h * 0.5;
        let size = b.w.min(b.h);
        let ring_r = size * 0.47;
        let body_r = ring_r * 0.78;
        let hovered = mouse_inside(cx, &b) || self.drag_active;

        let start = (-KNOB_SWEEP_DEG - 90.0).to_radians();
        let end = (KNOB_SWEEP_DEG - 90.0).to_radians();
        let angle = start + (end - start) * value;

        // Authentic printed scale ticks around the knob perimeter (bolder min/mid/max marks).
        let tick_in = body_r * 1.07;
        let tick_out = ring_r;
        let mut minor_ticks = vg::Path::new();
        let mut major_ticks = vg::Path::new();
        for i in 0..=10 {
            let a = start + (end - start) * (i as f32 / 10.0);
            let p = if i == 0 || i == 5 || i == 10 {
                &mut major_ticks
            } else {
                &mut minor_ticks
            };
            p.move_to(cxp + a.cos() * tick_in, cyp + a.sin() * tick_in);
            p.line_to(cxp + a.cos() * tick_out, cyp + a.sin() * tick_out);
        }
        let mut tick_paint = vg::Paint::color(vg::Color::rgba(0, 0, 0, 88));
        tick_paint.set_line_width(1.0);
        canvas.stroke_path(&minor_ticks, &tick_paint);
        let mut major_paint = vg::Paint::color(vg::Color::rgba(255, 255, 255, 90));
        major_paint.set_line_width(1.5);
        canvas.stroke_path(&major_ticks, &major_paint);

        // Soft cast shadow under the knob body.
        let shadow = vg::Paint::radial_gradient(
            cxp + body_r * 0.06,
            cyp + body_r * 0.18,
            body_r * 0.72,
            body_r * 1.38,
            vg::Color::rgba(0, 0, 0, 165),
            vg::Color::rgba(0, 0, 0, 0),
        );
        let mut sp = vg::Path::new();
        sp.circle(cxp + body_r * 0.06, cyp + body_r * 0.18, body_r * 1.38);
        canvas.fill_path(&sp, &shadow);

        match self.style {
            KnobStyle::FlutedBlack => draw_knob_fluted(canvas, cxp, cyp, body_r, angle, 6, false),
            KnobStyle::MxrFluted => draw_knob_fluted(canvas, cxp, cyp, body_r, angle, 10, true),
            KnobStyle::BossCap(cap) => draw_knob_boss(canvas, cxp, cyp, body_r, angle, cap),
            KnobStyle::SilverSkirt => draw_knob_silver_skirt(canvas, cxp, cyp, body_r, angle),
            KnobStyle::MachinedAluminum => {
                draw_knob_machined(canvas, cxp, cyp, body_r, angle, self.accent)
            }
        }

        // Subtle focus/hover ring.
        if hovered {
            let mut halo = vg::Path::new();
            halo.circle(cxp, cyp, body_r + 2.2);
            let mut halo_paint = vg::Paint::color(rgba(
                [self.accent[0], self.accent[1], self.accent[2], 140],
                1.0,
            ));
            halo_paint.set_line_width(1.6);
            canvas.stroke_path(&halo, &halo_paint);
        }
    }
}

/// Fluted black stompbox knob (TS-808/TS9 with 6 flutes, or MXR Phase 90 with 10 rubber ridges).
fn draw_knob_fluted(
    canvas: &mut Canvas,
    cx: f32,
    cy: f32,
    r: f32,
    angle: f32,
    flutes: usize,
    mxr_grip: bool,
) {
    // Base skirt disc.
    let mut base = vg::Path::new();
    base.circle(cx, cy, r);
    canvas.fill_path(
        &base,
        &vg::Paint::linear_gradient(
            cx,
            cy - r,
            cx,
            cy + r,
            vg::Color::rgb(52, 54, 60),
            vg::Color::rgb(12, 13, 16),
        ),
    );

    // Fluted perimeter lobes rotating with `angle`.
    let mut lobe_path = vg::Path::new();
    let steps = flutes * 6;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = angle + t * TAU;
        let wave = (t * flutes as f32 * TAU).cos();
        let depth = if mxr_grip { 0.085 } else { 0.065 };
        let rad = r * (0.94 + depth * wave);
        let (px, py) = (cx + a.cos() * rad, cy + a.sin() * rad);
        if i == 0 {
            lobe_path.move_to(px, py);
        } else {
            lobe_path.line_to(px, py);
        }
    }
    lobe_path.close();
    canvas.fill_path(
        &lobe_path,
        &vg::Paint::linear_gradient(
            cx - r,
            cy - r,
            cx + r,
            cy + r,
            vg::Color::rgb(64, 66, 74),
            vg::Color::rgb(16, 17, 21),
        ),
    );
    let mut rim = vg::Paint::color(vg::Color::rgba(0, 0, 0, 150));
    rim.set_line_width(1.0);
    canvas.stroke_path(&lobe_path, &rim);

    // Matte top cap.
    let cap_r = r * 0.72;
    let mut cap = vg::Path::new();
    cap.circle(cx, cy, cap_r);
    canvas.fill_path(
        &cap,
        &vg::Paint::radial_gradient(
            cx - cap_r * 0.25,
            cy - cap_r * 0.3,
            0.0,
            cap_r * 1.2,
            vg::Color::rgb(68, 70, 78),
            vg::Color::rgb(20, 21, 26),
        ),
    );

    // Bold white pointer bar.
    let mut ptr = vg::Path::new();
    ptr.move_to(
        cx + angle.cos() * cap_r * 0.12,
        cy + angle.sin() * cap_r * 0.12,
    );
    ptr.line_to(cx + angle.cos() * r * 0.92, cy + angle.sin() * r * 0.92);
    let mut pp = vg::Paint::color(vg::Color::rgb(246, 247, 250));
    pp.set_line_width((r * 0.15).max(2.4));
    pp.set_line_cap(vg::LineCap::Round);
    canvas.stroke_path(&ptr, &pp);
}

/// Classic Japanese compact knob (DS-1 / DD-3 / DM-2): black ribbed skirt + colored metallic cap.
fn draw_knob_boss(canvas: &mut Canvas, cx: f32, cy: f32, r: f32, angle: f32, cap_rgb: [u8; 3]) {
    // Black cylindrical skirt with fine vertical grip ribs.
    let mut skirt = vg::Path::new();
    skirt.circle(cx, cy, r);
    canvas.fill_path(
        &skirt,
        &vg::Paint::linear_gradient(
            cx,
            cy - r,
            cx,
            cy + r,
            vg::Color::rgb(58, 60, 68),
            vg::Color::rgb(12, 13, 16),
        ),
    );

    let mut ribs = vg::Path::new();
    for i in 0..24 {
        let a = angle + i as f32 / 24.0 * TAU;
        ribs.move_to(cx + a.cos() * r * 0.78, cy + a.sin() * r * 0.78);
        ribs.line_to(cx + a.cos() * r * 0.98, cy + a.sin() * r * 0.98);
    }
    let mut rp = vg::Paint::color(vg::Color::rgba(255, 255, 255, 24));
    rp.set_line_width(1.0);
    canvas.stroke_path(&ribs, &rp);

    // Inner dark collar.
    let mut collar = vg::Path::new();
    collar.circle(cx, cy, r * 0.78);
    canvas.fill_path(&collar, &vg::Paint::color(vg::Color::rgb(20, 21, 25)));

    // Colored brushed metallic top disc.
    let cap_r = r * 0.68;
    let hi = mix(cap_rgb, [255, 255, 255], 0.35);
    let lo = mix(cap_rgb, [0, 0, 0], 0.35);
    let mut cap = vg::Path::new();
    cap.circle(cx, cy, cap_r);
    canvas.fill_path(
        &cap,
        &vg::Paint::linear_gradient(
            cx - cap_r,
            cy - cap_r,
            cx + cap_r,
            cy + cap_r,
            rgb(hi),
            rgb(lo),
        ),
    );

    // High-contrast pointer line extending across cap and skirt.
    let mut ptr = vg::Path::new();
    ptr.move_to(
        cx + angle.cos() * cap_r * 0.25,
        cy + angle.sin() * cap_r * 0.25,
    );
    ptr.line_to(cx + angle.cos() * r * 0.96, cy + angle.sin() * r * 0.96);
    let mut p_shadow = vg::Paint::color(vg::Color::rgba(0, 0, 0, 140));
    p_shadow.set_line_width((r * 0.18).max(3.2));
    p_shadow.set_line_cap(vg::LineCap::Round);
    canvas.stroke_path(&ptr, &p_shadow);
    let mut p_fill = vg::Paint::color(vg::Color::rgb(252, 252, 254));
    p_fill.set_line_width((r * 0.11).max(2.0));
    p_fill.set_line_cap(vg::LineCap::Round);
    canvas.stroke_path(&ptr, &p_fill);
}

/// Vintage CE-1 skirted knob: wide black fluted skirt with gleaming brushed silver top disc.
fn draw_knob_silver_skirt(canvas: &mut Canvas, cx: f32, cy: f32, r: f32, angle: f32) {
    let mut skirt = vg::Path::new();
    skirt.circle(cx, cy, r);
    canvas.fill_path(
        &skirt,
        &vg::Paint::linear_gradient(
            cx,
            cy - r,
            cx,
            cy + r,
            vg::Color::rgb(62, 65, 74),
            vg::Color::rgb(14, 15, 19),
        ),
    );

    let cap_r = r * 0.74;
    let mut cap = vg::Path::new();
    cap.circle(cx, cy, cap_r);
    canvas.fill_path(
        &cap,
        &vg::Paint::linear_gradient_stops(
            cx - cap_r,
            cy - cap_r,
            cx + cap_r,
            cy + cap_r,
            [
                (0.0, vg::Color::rgb(236, 240, 246)),
                (0.45, vg::Color::rgb(168, 174, 186)),
                (1.0, vg::Color::rgb(96, 102, 114)),
            ],
        ),
    );
    let mut rim = vg::Paint::color(vg::Color::rgba(0, 0, 0, 130));
    rim.set_line_width(1.0);
    canvas.stroke_path(&cap, &rim);

    // Dark engraved pointer on the silver cap.
    let mut ptr = vg::Path::new();
    ptr.move_to(
        cx + angle.cos() * cap_r * 0.2,
        cy + angle.sin() * cap_r * 0.2,
    );
    ptr.line_to(
        cx + angle.cos() * cap_r * 0.94,
        cy + angle.sin() * cap_r * 0.94,
    );
    let mut pp = vg::Paint::color(vg::Color::rgb(18, 22, 32));
    pp.set_line_width((r * 0.14).max(2.2));
    pp.set_line_cap(vg::LineCap::Round);
    canvas.stroke_path(&ptr, &pp);
}

/// Boutique machined aluminum knob (Cab Sim & I/O patchbays).
fn draw_knob_machined(canvas: &mut Canvas, cx: f32, cy: f32, r: f32, angle: f32, accent: [u8; 3]) {
    let mut skirt = vg::Path::new();
    skirt.circle(cx, cy, r);
    canvas.fill_path(
        &skirt,
        &vg::Paint::linear_gradient(
            cx,
            cy - r,
            cx,
            cy + r,
            vg::Color::rgb(78, 82, 92),
            vg::Color::rgb(18, 19, 24),
        ),
    );

    // Fine knurling around outer skirt.
    let mut knurl = vg::Path::new();
    for i in 0..36 {
        let a = i as f32 / 36.0 * TAU;
        knurl.move_to(cx + a.cos() * r * 0.86, cy + a.sin() * r * 0.86);
        knurl.line_to(cx + a.cos() * r * 0.99, cy + a.sin() * r * 0.99);
    }
    let mut kp = vg::Paint::color(vg::Color::rgba(255, 255, 255, 34));
    kp.set_line_width(1.0);
    canvas.stroke_path(&knurl, &kp);

    // Chamfered silver ring.
    let cap_r = r * 0.80;
    let mut cap = vg::Path::new();
    cap.circle(cx, cy, cap_r);
    canvas.fill_path(
        &cap,
        &vg::Paint::linear_gradient(
            cx - cap_r,
            cy - cap_r,
            cx + cap_r,
            cy + cap_r,
            vg::Color::rgb(54, 58, 68),
            vg::Color::rgb(24, 26, 32),
        ),
    );
    let mut chamfer = vg::Paint::color(vg::Color::rgba(220, 224, 234, 120));
    chamfer.set_line_width(1.2);
    canvas.stroke_path(&cap, &chamfer);

    // Accent pointer line.
    let mut ptr = vg::Path::new();
    ptr.move_to(
        cx + angle.cos() * cap_r * 0.25,
        cy + angle.sin() * cap_r * 0.25,
    );
    ptr.line_to(
        cx + angle.cos() * cap_r * 0.92,
        cy + angle.sin() * cap_r * 0.92,
    );
    let mut pp = vg::Paint::color(rgb(mix(accent, [255, 255, 255], 0.2)));
    pp.set_line_width((r * 0.13).max(2.2));
    pp.set_line_cap(vg::LineCap::Round);
    canvas.stroke_path(&ptr, &pp);
}

// ---------------------------------------------------------------------------------------------
// LED
// ---------------------------------------------------------------------------------------------

/// A round 5mm indicator LED that lights up while the bound boolean lens is `true`.
pub struct Led<L: Lens<Target = bool>> {
    lit: L,
    color: [u8; 3],
}

impl<L: Lens<Target = bool>> Led<L> {
    pub fn new(cx: &mut Context, lit: L, color: [u8; 3]) -> Handle<'_, Self> {
        Self { lit, color }
            .build(cx, |_| {})
            .bind(lit, |mut handle, _| handle.needs_redraw())
            .hoverable(false)
    }
}

impl<L: Lens<Target = bool>> View for Led<L> {
    fn element(&self) -> Option<&'static str> {
        Some("led")
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &mut Canvas) {
        let b = cx.bounds();
        let lit = self.lit.get(cx);
        let r = b.w.min(b.h) * 0.5;
        let (x, y) = (b.x + b.w * 0.5, b.y + b.h * 0.5);
        if lit {
            let mut halo = vg::Path::new();
            halo.circle(x, y, r * 3.4);
            canvas.fill_path(
                &halo,
                &vg::Paint::radial_gradient(
                    x,
                    y,
                    r * 0.5,
                    r * 3.4,
                    rgba([self.color[0], self.color[1], self.color[2], 165], 1.0),
                    rgba([self.color[0], self.color[1], self.color[2], 0], 1.0),
                ),
            );
        }
        // Dark chrome bezel.
        let mut bezel = vg::Path::new();
        bezel.circle(x, y, r + 1.6);
        canvas.fill_path(
            &bezel,
            &vg::Paint::linear_gradient(
                x,
                y - r,
                x,
                y + r,
                vg::Color::rgb(18, 18, 22),
                vg::Color::rgb(98, 102, 112),
            ),
        );
        let mut lens = vg::Path::new();
        lens.circle(x, y, r);
        let (hi, lo) = if lit {
            (mix(self.color, [255, 255, 255], 0.72), self.color)
        } else {
            (
                mix(self.color, [0, 0, 0], 0.62),
                mix(self.color, [0, 0, 0], 0.88),
            )
        };
        canvas.fill_path(
            &lens,
            &vg::Paint::radial_gradient(x - r * 0.25, y - r * 0.3, 0.0, r * 1.15, rgb(hi), rgb(lo)),
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Footswitch
// ---------------------------------------------------------------------------------------------

/// A hardware-styled stomp switch bound to a boolean parameter.
pub struct Footswitch {
    param_base: ParamWidgetBase,
    style: FootswitchStyle,
}

impl Footswitch {
    pub fn new<L, Params, P, FMap>(
        cx: &mut Context,
        params: L,
        params_to_param: FMap,
        style: FootswitchStyle,
    ) -> Handle<'_, Self>
    where
        L: Lens<Target = Params> + Clone,
        Params: 'static,
        P: Param + 'static,
        FMap: Fn(&Params) -> &P + Copy + 'static,
    {
        let value_lens =
            ParamWidgetBase::make_lens(params, params_to_param, |p| p.modulated_normalized_value());
        Self {
            param_base: ParamWidgetBase::new(cx, params, params_to_param),
            style,
        }
        .build(cx, |_| {})
        .bind(value_lens, |mut handle, _| handle.needs_redraw())
    }
}

impl View for Footswitch {
    fn element(&self) -> Option<&'static str> {
        Some("footswitch")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|window_event, meta| {
            if let WindowEvent::MouseDown(MouseButton::Left) = window_event {
                let on = self.param_base.unmodulated_normalized_value() >= 0.5;
                self.param_base.begin_set_parameter(cx);
                self.param_base
                    .set_normalized_value(cx, if on { 0.0 } else { 1.0 });
                self.param_base.end_set_parameter(cx);
                meta.consume();
            }
        });
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &mut Canvas) {
        let b = cx.bounds();
        if b.w < 6.0 || b.h < 6.0 {
            return;
        }
        let active = self.param_base.modulated_normalized_value() >= 0.5;
        let hovered = mouse_inside(cx, &b);

        match self.style {
            FootswitchStyle::Chrome3Pdt => draw_footswitch_chrome(canvas, b, !active, hovered),
            FootswitchStyle::RectangularPad => {
                draw_footswitch_rectangular_pad(canvas, b, active, hovered)
            }
            FootswitchStyle::BossTreadle => {
                draw_footswitch_boss_treadle(canvas, b, active, hovered)
            }
            FootswitchStyle::VintagePad => draw_footswitch_vintage_pad(canvas, b, active, hovered),
        }
    }
}

fn draw_footswitch_chrome(canvas: &mut Canvas, b: BoundingBox, pressed: bool, hovered: bool) {
    let size = b.w.min(b.h);
    let (x, y) = (b.x + b.w * 0.5, b.y + b.h * 0.5);
    let r = size * 0.48;

    // Flat chrome washer + serrated star lock-washer edge.
    let mut washer = vg::Path::new();
    washer.circle(x, y, r);
    canvas.fill_path(
        &washer,
        &vg::Paint::linear_gradient(
            x,
            y - r,
            x,
            y + r,
            vg::Color::rgb(228, 232, 240),
            vg::Color::rgb(90, 94, 106),
        ),
    );
    let mut teeth = vg::Path::new();
    for i in 0..16 {
        let a = i as f32 / 16.0 * TAU;
        teeth.move_to(x + a.cos() * (r * 0.88), y + a.sin() * (r * 0.88));
        teeth.line_to(x + a.cos() * r, y + a.sin() * r);
    }
    let mut tp = vg::Paint::color(vg::Color::rgba(0, 0, 0, 85));
    tp.set_line_width(1.0);
    canvas.stroke_path(&teeth, &tp);

    // Hex nut.
    let nut_r = r * 0.84;
    let mut nut = vg::Path::new();
    for i in 0..6 {
        let a = i as f32 / 6.0 * TAU + PI / 6.0;
        let (px, py) = (x + a.cos() * nut_r, y + a.sin() * nut_r);
        if i == 0 {
            nut.move_to(px, py);
        } else {
            nut.line_to(px, py);
        }
    }
    nut.close();
    canvas.fill_path(
        &nut,
        &vg::Paint::linear_gradient_stops(
            x - nut_r,
            y - nut_r,
            x + nut_r,
            y + nut_r,
            [
                (0.0, vg::Color::rgb(232, 236, 242)),
                (0.5, vg::Color::rgb(122, 126, 138)),
                (1.0, vg::Color::rgb(206, 210, 218)),
            ],
        ),
    );

    // Chrome domed plunger.
    let lift = if pressed { r * 0.05 } else { -r * 0.04 };
    let cap_r = r * 0.58;
    let mut cap = vg::Path::new();
    cap.circle(x, y + lift, cap_r);
    canvas.fill_path(
        &cap,
        &vg::Paint::radial_gradient_stops(
            x - cap_r * 0.3,
            y + lift - cap_r * 0.35,
            0.0,
            cap_r * 1.4,
            [
                (0.0, vg::Color::rgb(252, 252, 255)),
                (0.45, vg::Color::rgb(174, 178, 190)),
                (1.0, vg::Color::rgb(72, 75, 84)),
            ],
        ),
    );
    let mut rim = vg::Paint::color(vg::Color::rgba(0, 0, 0, if hovered { 55 } else { 135 }));
    rim.set_line_width(1.1);
    canvas.stroke_path(&cap, &rim);
}

/// Iconic TS-808/TS9 wide rectangular black rubber stomp pad in a brushed silver bezel.
fn draw_footswitch_rectangular_pad(
    canvas: &mut Canvas,
    b: BoundingBox,
    active: bool,
    hovered: bool,
) {
    let shift = if active { 0.0 } else { 1.2 };

    // Outer metallic recess frame.
    let mut frame = vg::Path::new();
    frame.rounded_rect(b.x, b.y, b.w, b.h, 6.0);
    canvas.fill_path(
        &frame,
        &vg::Paint::linear_gradient(
            b.x,
            b.y,
            b.x,
            b.y + b.h,
            vg::Color::rgb(184, 190, 196),
            vg::Color::rgb(72, 78, 84),
        ),
    );

    // Inner dark rubber pad.
    let pad_inset = 5.0;
    let mut pad = vg::Path::new();
    pad.rounded_rect(
        b.x + pad_inset,
        b.y + pad_inset + shift,
        b.w - pad_inset * 2.0,
        b.h - pad_inset * 2.0 - shift,
        4.0,
    );
    canvas.fill_path(
        &pad,
        &vg::Paint::linear_gradient(
            b.x,
            b.y + pad_inset,
            b.x,
            b.y + b.h - pad_inset,
            vg::Color::rgb(46, 48, 54),
            vg::Color::rgb(18, 19, 23),
        ),
    );

    // Horizontal grip ribs across the rubber pad.
    let mut ribs = vg::Path::new();
    let rib_count = 6;
    let top_y = b.y + pad_inset + 6.0 + shift;
    let span = (b.h - pad_inset * 2.0 - 12.0).max(4.0);
    for i in 0..rib_count {
        let ry = top_y + i as f32 * (span / (rib_count - 1) as f32);
        ribs.move_to(b.x + pad_inset + 7.0, ry);
        ribs.line_to(b.x + b.w - pad_inset - 7.0, ry);
    }
    let mut rp = vg::Paint::color(vg::Color::rgba(
        255,
        255,
        255,
        if hovered { 55 } else { 32 },
    ));
    rp.set_line_width(1.6);
    rp.set_line_cap(vg::LineCap::Round);
    canvas.stroke_path(&ribs, &rp);
}

/// Iconic Boss hinged black rubber treadle pad with raised ribs and bottom silver thumbscrew.
fn draw_footswitch_boss_treadle(canvas: &mut Canvas, b: BoundingBox, active: bool, hovered: bool) {
    let shift = if active { 0.0 } else { 1.4 };
    let pad_h = b.h - 10.0;

    // Hinged metallic treadle base shadow.
    let mut base = vg::Path::new();
    base.rounded_rect(b.x, b.y + shift, b.w, pad_h, 6.0);
    canvas.fill_path(&base, &vg::Paint::color(vg::Color::rgb(12, 13, 16)));

    // Matte black rubber tread pad.
    let mut rubber = vg::Path::new();
    rubber.rounded_rect(b.x + 2.5, b.y + 2.5 + shift, b.w - 5.0, pad_h - 5.0, 4.5);
    canvas.fill_path(
        &rubber,
        &vg::Paint::linear_gradient(
            b.x,
            b.y,
            b.x,
            b.y + pad_h,
            vg::Color::rgb(42, 44, 50),
            vg::Color::rgb(20, 21, 25),
        ),
    );

    // Top & bottom rubber tread bars (leaving a smooth center band for the stamped label).
    let mut ribs = vg::Path::new();
    for ry in [
        b.y + 8.0 + shift,
        b.y + 13.5 + shift,
        b.y + pad_h - 14.5 + shift,
        b.y + pad_h - 9.0 + shift,
    ] {
        ribs.move_to(b.x + 12.0, ry);
        ribs.line_to(b.x + b.w - 12.0, ry);
    }
    let mut rp = vg::Paint::color(vg::Color::rgba(
        255,
        255,
        255,
        if hovered { 52 } else { 28 },
    ));
    rp.set_line_width(2.0);
    rp.set_line_cap(vg::LineCap::Round);
    canvas.stroke_path(&ribs, &rp);

    // Center recessed matte badge stripe.
    let mut badge = vg::Path::new();
    badge.rounded_rect(
        b.x + 14.0,
        b.y + 20.0 + shift,
        b.w - 28.0,
        (pad_h - 40.0).max(12.0),
        3.0,
    );
    canvas.fill_path(&badge, &vg::Paint::color(vg::Color::rgb(16, 17, 20)));
    let mut bp = vg::Paint::color(vg::Color::rgba(
        255,
        255,
        255,
        if hovered { 48 } else { 24 },
    ));
    bp.set_line_width(1.0);
    canvas.stroke_path(&badge, &bp);

    // Iconic knurled silver thumbscrew at the bottom center.
    let sx = b.x + b.w * 0.5;
    let sy = b.y + b.h - 4.5;
    let mut screw = vg::Path::new();
    screw.circle(sx, sy, 5.2);
    canvas.fill_path(
        &screw,
        &vg::Paint::radial_gradient(
            sx - 1.5,
            sy - 1.5,
            0.0,
            6.5,
            vg::Color::rgb(236, 238, 244),
            vg::Color::rgb(82, 86, 96),
        ),
    );
    let mut rim = vg::Paint::color(vg::Color::rgba(0, 0, 0, 150));
    rim.set_line_width(1.0);
    canvas.stroke_path(&screw, &rim);
}

/// Vintage CE-1 heavy-duty recessed rubber stomp pad with brushed aluminum bezel.
fn draw_footswitch_vintage_pad(canvas: &mut Canvas, b: BoundingBox, active: bool, hovered: bool) {
    let shift = if active { 0.0 } else { 1.2 };
    let mut bezel = vg::Path::new();
    bezel.rounded_rect(b.x, b.y, b.w, b.h, 7.0);
    canvas.fill_path(
        &bezel,
        &vg::Paint::linear_gradient(
            b.x,
            b.y,
            b.x,
            b.y + b.h,
            vg::Color::rgb(206, 214, 226),
            vg::Color::rgb(88, 96, 112),
        ),
    );
    let mut pad = vg::Path::new();
    pad.rounded_rect(
        b.x + 5.0,
        b.y + 5.0 + shift,
        b.w - 10.0,
        b.h - 10.0 - shift,
        4.5,
    );
    canvas.fill_path(
        &pad,
        &vg::Paint::linear_gradient(
            b.x,
            b.y + 5.0,
            b.x,
            b.y + b.h - 5.0,
            vg::Color::rgb(36, 42, 56),
            vg::Color::rgb(14, 17, 24),
        ),
    );
    let mut ribs = vg::Path::new();
    for i in 0..5 {
        let ry = b.y + 11.0 + shift + i as f32 * ((b.h - 22.0).max(4.0) / 4.0);
        ribs.move_to(b.x + 12.0, ry);
        ribs.line_to(b.x + b.w - 12.0, ry);
    }
    let mut rp = vg::Paint::color(vg::Color::rgba(
        255,
        255,
        255,
        if hovered { 58 } else { 32 },
    ));
    rp.set_line_width(1.6);
    canvas.stroke_path(&ribs, &rp);
}

// ---------------------------------------------------------------------------------------------
// Pedal plate (hardware enclosure) and dimming overlay
// ---------------------------------------------------------------------------------------------

/// The painted hardware enclosure of a pedal, rendered to match its real-world inspiration
/// without any brand logo.
pub struct Plate {
    palette: Palette,
    style: EnclosureStyle,
}

impl Plate {
    pub fn new(cx: &mut Context, palette: Palette, style: EnclosureStyle) -> Handle<'_, Self> {
        Self { palette, style }.build(cx, |_| {}).hoverable(false)
    }
}

impl View for Plate {
    fn element(&self) -> Option<&'static str> {
        Some("plate")
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &mut Canvas) {
        let b = cx.bounds();
        let p = &self.palette;
        let radius = match self.style {
            EnclosureStyle::MxrCompact => 9.0,
            EnclosureStyle::BossCompact => 11.0,
            _ => 12.0,
        };

        // Ground shadow onto the velcro rails.
        let shadow = vg::Paint::box_gradient(
            b.x + 2.0,
            b.y + 8.0,
            b.w,
            b.h,
            radius,
            20.0,
            vg::Color::rgba(0, 0, 0, 195),
            vg::Color::rgba(0, 0, 0, 0),
        );
        let mut sp = vg::Path::new();
        sp.rect(b.x - 24.0, b.y - 16.0, b.w + 52.0, b.h + 56.0);
        canvas.fill_path(&sp, &shadow);

        // Main painted cast-aluminum enclosure body.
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
                    (0.0, rgb(p.top)),
                    (0.55, rgb(mix(p.top, p.bottom, 0.55))),
                    (1.0, rgb(p.bottom)),
                ],
            ),
        );

        // Subtle powder-coat metallic speckle texture.
        let mut dots = vg::Path::new();
        let mut seed: u32 = 0x9E37_79B9;
        for _ in 0..85 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let fx = (seed >> 8) as f32 / (1u32 << 24) as f32;
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let fy = (seed >> 8) as f32 / (1u32 << 24) as f32;
            dots.rect(
                b.x + 8.0 + fx * (b.w - 16.0),
                b.y + 8.0 + fy * (b.h - 16.0),
                1.0,
                1.0,
            );
        }
        canvas.fill_path(&dots, &vg::Paint::color(vg::Color::rgba(255, 255, 255, 20)));

        // Style-specific authentic hardware details.
        match self.style {
            EnclosureStyle::TubeOverdrive => {
                // Iconic TS-808/TS9 beveled shoulder inset & upper control panel trim.
                let mut upper_trim = vg::Path::new();
                upper_trim.rounded_rect(b.x + 8.0, b.y + 32.0, b.w - 16.0, b.h * 0.42, 6.0);
                canvas.fill_path(&upper_trim, &vg::Paint::color(vg::Color::rgba(0, 0, 0, 18)));
                let mut ut_p = vg::Paint::color(vg::Color::rgba(255, 255, 255, 42));
                ut_p.set_line_width(1.0);
                canvas.stroke_path(&upper_trim, &ut_p);

                // Four subtle cast-aluminum corner screw bosses.
                for (sx, sy) in [
                    (b.x + 12.0, b.y + 12.0),
                    (b.x + b.w - 12.0, b.y + 12.0),
                    (b.x + 12.0, b.y + b.h - 12.0),
                    (b.x + b.w - 12.0, b.y + b.h - 12.0),
                ] {
                    draw_phillips_screw(canvas, sx, sy, 3.0);
                }

                // Iconic dark charcoal horizontal nameplate band with twin silver pinstripes.
                let band_y = b.y + b.h * 0.54;
                let mut band = vg::Path::new();
                band.rounded_rect(b.x + 10.0, band_y, b.w - 20.0, 26.0, 3.0);
                canvas.fill_path(
                    &band,
                    &vg::Paint::linear_gradient(
                        b.x,
                        band_y,
                        b.x,
                        band_y + 26.0,
                        vg::Color::rgb(24, 34, 28),
                        vg::Color::rgb(12, 18, 14),
                    ),
                );
                let mut hi = vg::Paint::color(vg::Color::rgba(220, 236, 226, 130));
                hi.set_line_width(1.1);
                canvas.stroke_path(&band, &hi);
                let mut inner_line = vg::Path::new();
                inner_line.rounded_rect(b.x + 13.0, band_y + 3.0, b.w - 26.0, 20.0, 2.0);
                let mut il_p = vg::Paint::color(vg::Color::rgba(220, 236, 226, 48));
                il_p.set_line_width(0.8);
                canvas.stroke_path(&inner_line, &il_p);
            }
            EnclosureStyle::BossCompact => {
                // Classic Boss 2-tier stepped upper control deck with deep molded wall shadow.
                let deck_h = b.h * 0.50;
                let mut deck = vg::Path::new();
                deck.rounded_rect(b.x + 8.0, b.y + 30.0, b.w - 16.0, deck_h - 18.0, 6.0);
                canvas.fill_path(
                    &deck,
                    &vg::Paint::linear_gradient(
                        b.x,
                        b.y + 30.0,
                        b.x,
                        b.y + 12.0 + deck_h,
                        vg::Color::rgba(0, 0, 0, 38),
                        vg::Color::rgba(0, 0, 0, 12),
                    ),
                );
                let mut deck_line = vg::Paint::color(vg::Color::rgba(0, 0, 0, 95));
                deck_line.set_line_width(1.3);
                canvas.stroke_path(&deck, &deck_line);

                // Horizontal cast step ridge separating control deck from lower hinged treadle.
                let ridge_y = b.y + deck_h + 15.0;
                let mut ridge_sh = vg::Path::new();
                ridge_sh.move_to(b.x + 5.0, ridge_y + 1.8);
                ridge_sh.line_to(b.x + b.w - 5.0, ridge_y + 1.8);
                let mut rsh_p = vg::Paint::color(vg::Color::rgba(0, 0, 0, 95));
                rsh_p.set_line_width(2.0);
                canvas.stroke_path(&ridge_sh, &rsh_p);

                let mut ridge = vg::Path::new();
                ridge.move_to(b.x + 5.0, ridge_y);
                ridge.line_to(b.x + b.w - 5.0, ridge_y);
                let mut rp = vg::Paint::color(vg::Color::rgba(255, 255, 255, 85));
                rp.set_line_width(1.5);
                canvas.stroke_path(&ridge, &rp);

                // Molded lower thumbscrew recess arc at the bottom center edge.
                let mut recess = vg::Path::new();
                recess.circle(b.x + b.w * 0.5, b.y + b.h - 12.0, 9.5);
                canvas.fill_path(&recess, &vg::Paint::color(vg::Color::rgba(0, 0, 0, 52)));
            }
            EnclosureStyle::VintageChorus => {
                // Classic 1976 CE-1 heavy steel console: brushed dark upper control bay,
                // double vintage pinstripes, and 4 exposed corner Phillips screws.
                let mut face = vg::Path::new();
                face.rounded_rect(b.x + 9.0, b.y + 30.0, b.w - 18.0, b.h * 0.51, 6.0);
                canvas.fill_path(
                    &face,
                    &vg::Paint::linear_gradient(
                        b.x,
                        b.y + 30.0,
                        b.x,
                        b.y + 30.0 + b.h * 0.51,
                        vg::Color::rgba(14, 24, 46, 130),
                        vg::Color::rgba(8, 14, 30, 150),
                    ),
                );
                let mut fp = vg::Paint::color(vg::Color::rgba(232, 238, 248, 125));
                fp.set_line_width(1.2);
                canvas.stroke_path(&face, &fp);

                let mut inner_rule = vg::Path::new();
                inner_rule.rounded_rect(b.x + 12.5, b.y + 33.5, b.w - 25.0, b.h * 0.51 - 7.0, 4.0);
                let mut ir_p = vg::Paint::color(vg::Color::rgba(232, 238, 248, 42));
                ir_p.set_line_width(0.8);
                canvas.stroke_path(&inner_rule, &ir_p);

                for (sx, sy) in [
                    (b.x + 11.0, b.y + 11.0),
                    (b.x + b.w - 11.0, b.y + 11.0),
                    (b.x + 11.0, b.y + b.h - 11.0),
                    (b.x + b.w - 11.0, b.y + b.h - 11.0),
                ] {
                    draw_phillips_screw(canvas, sx, sy, 3.6);
                }
            }
            EnclosureStyle::MxrCompact => {
                // Iconic MXR Phase 90 double-line black printed perimeter frame.
                let mut outer = vg::Path::new();
                outer.rounded_rect(b.x + 8.0, b.y + 8.0, b.w - 16.0, b.h - 16.0, 5.0);
                let mut op = vg::Paint::color(vg::Color::rgba(22, 12, 4, 165));
                op.set_line_width(1.8);
                canvas.stroke_path(&outer, &op);

                let mut inner = vg::Path::new();
                inner.rounded_rect(b.x + 11.5, b.y + 11.5, b.w - 23.0, b.h - 23.0, 3.5);
                let mut ip = vg::Paint::color(vg::Color::rgba(22, 12, 4, 85));
                ip.set_line_width(0.9);
                canvas.stroke_path(&inner, &ip);
            }
            EnclosureStyle::BoutiqueCab => {
                // Woven vintage speaker grill cloth band across the lower section,
                // subtle 12" speaker cone depth behind the cloth, and brass piping.
                let grill_y = b.y + b.h - 88.0;
                let grill_h = 76.0;
                let mut grill = vg::Path::new();
                grill.rounded_rect(b.x + 10.0, grill_y, b.w - 20.0, grill_h, 6.0);
                canvas.fill_path(&grill, &vg::Paint::color(vg::Color::rgb(16, 17, 21)));

                // Subtle speaker cone & dust-cap depth behind the grill cloth.
                let spk_x = b.x + b.w * 0.5;
                let spk_y = grill_y + grill_h * 0.5;
                let mut cone = vg::Path::new();
                cone.circle(spk_x, spk_y, 31.0);
                canvas.fill_path(
                    &cone,
                    &vg::Paint::radial_gradient(
                        spk_x,
                        spk_y,
                        8.0,
                        32.0,
                        vg::Color::rgba(54, 48, 40, 68),
                        vg::Color::rgba(10, 11, 14, 0),
                    ),
                );
                let mut cap = vg::Path::new();
                cap.circle(spk_x, spk_y, 11.0);
                canvas.fill_path(&cap, &vg::Paint::color(vg::Color::rgba(10, 11, 14, 120)));

                // Basketweave speaker cloth threads (golden tan + charcoal).
                let mut weave = vg::Path::new();
                let mut x = b.x + 13.0;
                while x < b.x + b.w - 13.0 {
                    weave.move_to(x, grill_y + 3.0);
                    weave.line_to(x, grill_y + grill_h - 3.0);
                    x += 4.5;
                }
                let mut y = grill_y + 3.5;
                while y < grill_y + grill_h - 3.0 {
                    weave.move_to(b.x + 13.0, y);
                    weave.line_to(b.x + b.w - 13.0, y);
                    y += 4.5;
                }
                let mut wp = vg::Paint::color(vg::Color::rgba(216, 184, 122, 34));
                wp.set_line_width(1.0);
                canvas.stroke_path(&weave, &wp);

                // Warm brass amp piping pinstripe above grill cloth.
                let mut brass = vg::Path::new();
                brass.move_to(b.x + 11.0, grill_y - 3.0);
                brass.line_to(b.x + b.w - 11.0, grill_y - 3.0);
                let mut bp = vg::Paint::color(vg::Color::rgba(238, 190, 92, 195));
                bp.set_line_width(1.6);
                canvas.stroke_path(&brass, &bp);

                // Four dark chrome corner amp-protector screws.
                for (sx, sy) in [
                    (b.x + 11.0, b.y + 11.0),
                    (b.x + b.w - 11.0, b.y + 11.0),
                    (b.x + 11.0, b.y + b.h - 11.0),
                    (b.x + b.w - 11.0, b.y + b.h - 11.0),
                ] {
                    draw_phillips_screw(canvas, sx, sy, 3.0);
                }
            }
        }

        // Top 9V DC barrel jack collar centered on top edge.
        let mut dc = vg::Path::new();
        dc.rounded_rect(b.x + b.w * 0.5 - 6.0, b.y - 1.0, 12.0, 4.0, 1.5);
        canvas.fill_path(&dc, &vg::Paint::color(vg::Color::rgb(18, 19, 23)));

        // Cast bevel highlight: bright top edge, dark bottom edge.
        let mut edge = vg::Path::new();
        edge.rounded_rect(b.x + 0.5, b.y + 0.5, b.w - 1.0, b.h - 1.0, radius);
        let mut edge_paint = vg::Paint::linear_gradient(
            b.x,
            b.y,
            b.x,
            b.y + b.h,
            vg::Color::rgba(255, 255, 255, 115),
            vg::Color::rgba(0, 0, 0, 160),
        );
        edge_paint.set_line_width(1.5);
        canvas.stroke_path(&edge, &edge_paint);
    }
}

/// Draws a recessed Phillips-head stainless steel enclosure screw.
fn draw_phillips_screw(canvas: &mut Canvas, cx: f32, cy: f32, r: f32) {
    let mut head = vg::Path::new();
    head.circle(cx, cy, r);
    canvas.fill_path(
        &head,
        &vg::Paint::radial_gradient(
            cx - r * 0.3,
            cy - r * 0.3,
            0.0,
            r * 1.3,
            vg::Color::rgb(218, 222, 230),
            vg::Color::rgb(68, 72, 82),
        ),
    );
    let mut rim = vg::Paint::color(vg::Color::rgba(0, 0, 0, 140));
    rim.set_line_width(0.8);
    canvas.stroke_path(&head, &rim);

    let slot = r * 0.58;
    let mut cross = vg::Path::new();
    cross.move_to(cx - slot, cy);
    cross.line_to(cx + slot, cy);
    cross.move_to(cx, cy - slot);
    cross.line_to(cx, cy + slot);
    let mut sp = vg::Paint::color(vg::Color::rgba(14, 16, 20, 185));
    sp.set_line_width(1.0);
    canvas.stroke_path(&cross, &sp);
}

/// A translucent overlay that subtly darkens a pedal while it is bypassed.
pub struct Dim<L: Lens<Target = bool>> {
    bypassed: L,
}

impl<L: Lens<Target = bool>> Dim<L> {
    pub fn new(cx: &mut Context, bypassed: L) -> Handle<'_, Self> {
        Self { bypassed }
            .build(cx, |_| {})
            .bind(bypassed, |mut handle, _| handle.needs_redraw())
            .hoverable(false)
    }
}

impl<L: Lens<Target = bool>> View for Dim<L> {
    fn element(&self) -> Option<&'static str> {
        Some("dim")
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &mut Canvas) {
        if !self.bypassed.get(cx) {
            return;
        }
        let b = cx.bounds();
        let mut path = vg::Path::new();
        path.rounded_rect(b.x, b.y, b.w, b.h, 12.0);
        canvas.fill_path(&path, &vg::Paint::color(vg::Color::rgba(6, 7, 10, 96)));
    }
}

// ---------------------------------------------------------------------------------------------
// Drag grip handle (for drag-and-drop pedal reordering)
// ---------------------------------------------------------------------------------------------

type DragPointCb = Box<dyn Fn(&mut EventContext, f32, f32)>;

/// A compact 6-dot tactile grip handle that initiates pointer-captured drag-and-drop reordering.
pub struct DragGrip {
    dragging: bool,
    on_begin: Box<dyn Fn(&mut EventContext)>,
    on_move: DragPointCb,
    on_end: DragPointCb,
    light_ink: bool,
}

impl DragGrip {
    pub fn new(
        cx: &mut Context,
        light_ink: bool,
        on_begin: impl Fn(&mut EventContext) + 'static,
        on_move: impl Fn(&mut EventContext, f32, f32) + 'static,
        on_end: impl Fn(&mut EventContext, f32, f32) + 'static,
    ) -> Handle<'_, Self> {
        Self {
            dragging: false,
            on_begin: Box::new(on_begin),
            on_move: Box::new(on_move),
            on_end: Box::new(on_end),
            light_ink,
        }
        .build(cx, |_| {})
    }
}

impl View for DragGrip {
    fn element(&self) -> Option<&'static str> {
        Some("drag-grip")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|window_event, meta| match window_event {
            WindowEvent::MouseDown(MouseButton::Left) => {
                self.dragging = true;
                cx.capture();
                (self.on_begin)(cx);
                meta.consume();
            }
            WindowEvent::MouseMove(x, y) if self.dragging => {
                (self.on_move)(cx, *x, *y);
                meta.consume();
            }
            WindowEvent::MouseUp(MouseButton::Left) if self.dragging => {
                self.dragging = false;
                cx.release();
                let m = cx.mouse();
                (self.on_end)(cx, m.cursorx, m.cursory);
                meta.consume();
            }
            _ => {}
        });
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &mut Canvas) {
        let b = cx.bounds();
        let hovered = mouse_inside(cx, &b) || self.dragging;
        let alpha = if self.dragging {
            235
        } else if hovered {
            185
        } else {
            105
        };
        let col = if self.light_ink {
            vg::Color::rgba(255, 255, 255, alpha)
        } else {
            vg::Color::rgba(28, 20, 8, alpha)
        };

        // Subtle pill background on hover/drag.
        if hovered {
            let mut bg = vg::Path::new();
            bg.rounded_rect(b.x, b.y, b.w, b.h, 4.0);
            canvas.fill_path(&bg, &vg::Paint::color(vg::Color::rgba(0, 0, 0, 48)));
        }

        // 2x3 grip dot matrix.
        let cxp = b.x + b.w * 0.5;
        let cyp = b.y + b.h * 0.5;
        let mut dots = vg::Path::new();
        for row in [-1.0f32, 0.0, 1.0] {
            for col_off in [-1.0f32, 1.0] {
                dots.circle(cxp + col_off * 2.6, cyp + row * 3.8, 1.15);
            }
        }
        canvas.fill_path(&dots, &vg::Paint::color(col));
    }
}

// ---------------------------------------------------------------------------------------------
// Level meter
// ---------------------------------------------------------------------------------------------

/// Display range of the meters in dBFS.
pub const METER_MIN_DB: f32 = -60.0;
pub const METER_MAX_DB: f32 = 3.0;

/// Fraction (0..1) of the meter height that a level occupies.
pub fn meter_fraction(db: f32) -> f32 {
    ((db - METER_MIN_DB) / (METER_MAX_DB - METER_MIN_DB)).clamp(0.0, 1.0)
}

/// A vertical LED-segment meter showing RMS as a bar and the peak as a floating segment.
pub struct LevelMeter<R: Lens<Target = f32>, P: Lens<Target = f32>> {
    rms_db: R,
    peak_db: P,
}

impl<R: Lens<Target = f32>, P: Lens<Target = f32>> LevelMeter<R, P> {
    pub fn new(cx: &mut Context, rms_db: R, peak_db: P) -> Handle<'_, Self> {
        Self { rms_db, peak_db }
            .build(cx, |_| {})
            .bind(rms_db, |mut handle, _| handle.needs_redraw())
            .bind(peak_db, |mut handle, _| handle.needs_redraw())
            .hoverable(false)
    }
}

impl<R: Lens<Target = f32>, P: Lens<Target = f32>> View for LevelMeter<R, P> {
    fn element(&self) -> Option<&'static str> {
        Some("level-meter")
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &mut Canvas) {
        let b = cx.bounds();
        if b.w < 4.0 || b.h < 4.0 {
            return;
        }
        let rms = meter_fraction(self.rms_db.get(cx));
        let peak = meter_fraction(self.peak_db.get(cx));

        let mut well = vg::Path::new();
        well.rounded_rect(b.x, b.y, b.w, b.h, 4.0);
        canvas.fill_path(&well, &vg::Paint::color(vg::Color::rgb(7, 8, 10)));
        let mut well_edge = vg::Paint::color(vg::Color::rgba(255, 255, 255, 26));
        well_edge.set_line_width(1.0);
        canvas.stroke_path(&well, &well_edge);

        let segments = 36usize;
        let pad = 3.0;
        let gap = 1.5;
        let seg_h = (b.h - pad * 2.0 - gap * (segments as f32 - 1.0)) / segments as f32;
        let seg_w = b.w - pad * 2.0;
        if seg_h < 1.0 || seg_w < 1.0 {
            return;
        }
        let zero_db = meter_fraction(0.0);
        let warn_db = meter_fraction(-9.0);

        for i in 0..segments {
            let f = (i as f32 + 0.5) / segments as f32;
            let y = b.y + b.h - pad - (i as f32 + 1.0) * seg_h - i as f32 * gap;
            let base = if f >= zero_db {
                [236, 62, 58]
            } else if f >= warn_db {
                [244, 196, 48]
            } else {
                [58, 214, 120]
            };
            let lit_bar = f <= rms;
            let lit_peak = (f - peak).abs() <= 0.5 / segments as f32 + 0.0001 && peak > 0.0;
            let color = if lit_bar || lit_peak {
                vg::Color::rgb(base[0], base[1], base[2])
            } else {
                vg::Color::rgba(base[0], base[1], base[2], 30)
            };
            let mut seg = vg::Path::new();
            seg.rounded_rect(b.x + pad, y, seg_w, seg_h, 1.0);
            canvas.fill_path(&seg, &vg::Paint::color(color));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Logo
// ---------------------------------------------------------------------------------------------

/// The brand mark: a flat monochrome rotary dial icon.
pub struct Logo;

impl Logo {
    pub fn new(cx: &mut Context) -> Handle<'_, Self> {
        Self.build(cx, |_| {}).hoverable(false)
    }
}

impl View for Logo {
    fn element(&self) -> Option<&'static str> {
        Some("logo")
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &mut Canvas) {
        let b = cx.bounds();
        let s = b.w.min(b.h);
        if !b.x.is_finite() || !b.y.is_finite() || !b.w.is_finite() || !b.h.is_finite() || s <= 1.0
        {
            return;
        }
        let x = b.x + (b.w - s) * 0.5;
        let y = b.y + (b.h - s) * 0.5;
        let cx_pt = x + s * 0.5;
        let cy_pt = y + s * 0.5;

        let tile_bg = vg::Color::rgb(19, 20, 24);
        let tile_border = vg::Color::rgb(40, 43, 51);
        let ink = vg::Color::rgb(242, 242, 236);

        // Rounded matte charcoal tile.
        let mut tile = vg::Path::new();
        tile.rounded_rect(x + 0.5, y + 0.5, s - 1.0, s - 1.0, s * 0.22);
        canvas.fill_path(&tile, &vg::Paint::color(tile_bg));
        let mut border_paint = vg::Paint::color(tile_border);
        border_paint.set_line_width(1.2);
        canvas.stroke_path(&tile, &border_paint);

        // Full 360-degree outer ring.
        let mut ring = vg::Path::new();
        ring.circle(cx_pt, cy_pt, s * 0.305);
        let mut ring_paint = vg::Paint::color(ink);
        ring_paint.set_line_width(s * 0.085);
        canvas.stroke_path(&ring, &ring_paint);

        // Solid inner knob disc.
        let disc_r = s * 0.178;
        let mut disc = vg::Path::new();
        disc.circle(cx_pt, cy_pt, disc_r);
        canvas.fill_path(&disc, &vg::Paint::color(ink));

        // Negative-space indicator notch from centre to 1:30 edge.
        let diag = disc_r * 1.08 * std::f32::consts::FRAC_1_SQRT_2;
        let mut notch = vg::Path::new();
        notch.move_to(cx_pt, cy_pt);
        notch.line_to(cx_pt + diag, cy_pt - diag);
        let mut notch_paint = vg::Paint::color(tile_bg);
        notch_paint.set_line_width(s * 0.056);
        notch_paint.set_line_cap(vg::LineCap::Round);
        canvas.stroke_path(&notch, &notch_paint);
    }
}

// ---------------------------------------------------------------------------------------------
// Backdrop
// ---------------------------------------------------------------------------------------------

/// The window background: dark studio stage floor with a warm overhead spotlight vignette.
pub struct Backdrop;

impl Backdrop {
    pub fn new(cx: &mut Context) -> Handle<'_, Self> {
        Self.build(cx, |_| {}).hoverable(false)
    }
}

impl View for Backdrop {
    fn element(&self) -> Option<&'static str> {
        Some("backdrop")
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &mut Canvas) {
        let b = cx.bounds();
        let mut full = vg::Path::new();
        full.rect(b.x, b.y, b.w, b.h);
        canvas.fill_path(
            &full,
            &vg::Paint::linear_gradient(
                b.x,
                b.y,
                b.x,
                b.y + b.h,
                vg::Color::rgb(23, 24, 29),
                vg::Color::rgb(10, 11, 14),
            ),
        );
        canvas.fill_path(
            &full,
            &vg::Paint::radial_gradient(
                b.x + b.w * 0.5,
                b.y + b.h * 0.45,
                b.h * 0.15,
                b.w * 0.72,
                vg::Color::rgba(92, 82, 68, 34),
                vg::Color::rgba(0, 0, 0, 135),
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meter_fraction_is_clamped_and_monotonic() {
        assert_eq!(meter_fraction(METER_MIN_DB - 40.0), 0.0);
        assert_eq!(meter_fraction(METER_MAX_DB + 40.0), 1.0);
        assert!(meter_fraction(-30.0) < meter_fraction(-6.0));
        assert_eq!(meter_fraction(f32::NEG_INFINITY), 0.0);
        assert_eq!(meter_fraction(f32::INFINITY), 1.0);
    }
}
