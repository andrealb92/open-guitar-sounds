//! Custom-drawn widgets for the editor: knobs, LEDs, footswitches, level meters and pedal plates.
//!
//! Everything is drawn with the vizia canvas (femtovg) so the editor does not depend on bitmap
//! assets and scales cleanly with the window DPI.

use nih_plug::prelude::*;
use nih_plug_vizia::vizia::prelude::*;
use nih_plug_vizia::vizia::vg;
use nih_plug_vizia::widgets::param_base::ParamWidgetBase;
use nih_plug_vizia::widgets::util::ModifiersExt;
use std::f32::consts::PI;
use std::sync::Arc;

use super::theme::Palette;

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

/// A rotary control bound to a [`FloatParam`]-like parameter.
///
/// Drag vertically to change the value, hold Shift for fine control, scroll for steps, and
/// double-click (or Ctrl/Cmd-click) to reset to the default.
pub struct Knob {
    param_base: ParamWidgetBase,
    /// Kept so a gesture still open when the knob is destroyed can be closed in `Drop`.
    gui: Arc<dyn GuiContext>,
    param_ptr: ParamPtr,
    accent: [u8; 3],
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
            drag_active: false,
            last_y: 0.0,
            scrolled_lines: 0.0,
        }
        .build(cx, |_| {})
        .bind(value_lens, |mut handle, _| handle.needs_redraw())
    }

    fn begin_drag(&mut self, cx: &mut EventContext) {
        // A second mouse-down without a mouse-up must not open a nested gesture.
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

    /// End the current drag gesture, if any.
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
    /// The editor rebuilds its widgets when the language, name mode or chain order changes (for
    /// example through host automation). If that happens mid-drag, the mouse-up never reaches
    /// this knob, so close the gesture here to keep the host's undo and automation state sane.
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
                // Close any gesture still open so the reset is never nested inside it.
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
                    // Work incrementally so toggling Shift mid-drag does not make the value jump.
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
                // A non-finite scroll delta would otherwise make the loops below spin forever.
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
        // Outer radius of the value ring; the body sits inside it.
        let ring_r = size * 0.5 - size * 0.03;
        let body_r = ring_r * 0.74;
        let hovered = mouse_inside(cx, &b) || self.drag_active;

        let start = (-KNOB_SWEEP_DEG - 90.0).to_radians();
        let end = (KNOB_SWEEP_DEG - 90.0).to_radians();
        let angle = start + (end - start) * value;

        // Soft drop shadow under the body.
        let shadow = vg::Paint::radial_gradient(
            cxp,
            cyp + body_r * 0.16,
            body_r * 0.8,
            body_r * 1.42,
            vg::Color::rgba(0, 0, 0, 150),
            vg::Color::rgba(0, 0, 0, 0),
        );
        let mut path = vg::Path::new();
        path.circle(cxp, cyp + body_r * 0.16, body_r * 1.42);
        canvas.fill_path(&path, &shadow);

        // Value ring: dark track, then a glowing active arc.
        let ring_w = (size * 0.045).max(2.0);
        let mut track = vg::Path::new();
        track.arc(cxp, cyp, ring_r, end, start, vg::Solidity::Solid);
        let mut track_paint = vg::Paint::color(vg::Color::rgba(0, 0, 0, 120));
        track_paint.set_line_width(ring_w);
        track_paint.set_line_cap(vg::LineCap::Round);
        canvas.stroke_path(&track, &track_paint);

        if value > 0.002 {
            let mut arc = vg::Path::new();
            arc.arc(cxp, cyp, ring_r, angle, start, vg::Solidity::Solid);
            // Glow first, crisp arc on top.
            let mut glow = vg::Paint::color(rgba(
                [self.accent[0], self.accent[1], self.accent[2], 70],
                1.0,
            ));
            glow.set_line_width(ring_w * 2.8);
            glow.set_line_cap(vg::LineCap::Round);
            canvas.stroke_path(&arc, &glow);
            let mut crisp = vg::Paint::color(rgb(self.accent));
            crisp.set_line_width(ring_w);
            crisp.set_line_cap(vg::LineCap::Round);
            canvas.stroke_path(&arc, &crisp);
        }

        // Scale ticks just outside the ring.
        let tick_in = ring_r + ring_w * 0.9;
        let tick_out = ring_r + ring_w * 0.9 + size * 0.025;
        let mut ticks = vg::Path::new();
        for i in 0..=10 {
            let a = start + (end - start) * (i as f32 / 10.0);
            ticks.move_to(cxp + a.cos() * tick_in, cyp + a.sin() * tick_in);
            ticks.line_to(cxp + a.cos() * tick_out, cyp + a.sin() * tick_out);
        }
        let mut tick_paint = vg::Paint::color(vg::Color::rgba(255, 255, 255, 46));
        tick_paint.set_line_width(1.0);
        canvas.stroke_path(&ticks, &tick_paint);

        // Knurled skirt: a darker disc with fine ridges around its edge.
        let skirt_r = body_r;
        let mut skirt = vg::Path::new();
        skirt.circle(cxp, cyp, skirt_r);
        let skirt_paint = vg::Paint::linear_gradient_stops(
            cxp,
            cyp - skirt_r,
            cxp,
            cyp + skirt_r,
            [
                (0.0, vg::Color::rgb(78, 80, 88)),
                (0.5, vg::Color::rgb(34, 35, 40)),
                (1.0, vg::Color::rgb(14, 14, 17)),
            ],
        );
        canvas.fill_path(&skirt, &skirt_paint);

        let ridges = 40;
        let mut ridge_path = vg::Path::new();
        for i in 0..ridges {
            let a = i as f32 / ridges as f32 * 2.0 * PI;
            ridge_path.move_to(cxp + a.cos() * skirt_r * 0.9, cyp + a.sin() * skirt_r * 0.9);
            ridge_path.line_to(
                cxp + a.cos() * skirt_r * 0.99,
                cyp + a.sin() * skirt_r * 0.99,
            );
        }
        let mut ridge_paint = vg::Paint::color(vg::Color::rgba(255, 255, 255, 34));
        ridge_paint.set_line_width(1.0);
        canvas.stroke_path(&ridge_path, &ridge_paint);

        // Brushed metal cap.
        let cap_r = skirt_r * 0.8;
        let mut cap = vg::Path::new();
        cap.circle(cxp, cyp, cap_r);
        let cap_paint = vg::Paint::linear_gradient_stops(
            cxp - cap_r,
            cyp - cap_r,
            cxp + cap_r,
            cyp + cap_r,
            [
                (0.0, vg::Color::rgb(226, 228, 233)),
                (0.45, vg::Color::rgb(142, 146, 156)),
                (1.0, vg::Color::rgb(64, 66, 74)),
            ],
        );
        canvas.fill_path(&cap, &cap_paint);
        let mut cap_edge = vg::Paint::color(vg::Color::rgba(0, 0, 0, 120));
        cap_edge.set_line_width(1.0);
        canvas.stroke_path(&cap, &cap_edge);

        // Concentric brushing lines.
        let mut brush = vg::Path::new();
        for i in 1..5 {
            brush.circle(cxp, cyp, cap_r * (i as f32 / 5.0));
        }
        let mut brush_paint = vg::Paint::color(vg::Color::rgba(255, 255, 255, 18));
        brush_paint.set_line_width(1.0);
        canvas.stroke_path(&brush, &brush_paint);

        // Specular highlight.
        let mut shine = vg::Path::new();
        shine.ellipse(
            cxp - cap_r * 0.22,
            cyp - cap_r * 0.42,
            cap_r * 0.5,
            cap_r * 0.28,
        );
        canvas.fill_path(
            &shine,
            &vg::Paint::radial_gradient(
                cxp - cap_r * 0.22,
                cyp - cap_r * 0.42,
                0.0,
                cap_r * 0.5,
                vg::Color::rgba(255, 255, 255, 80),
                vg::Color::rgba(255, 255, 255, 0),
            ),
        );

        // Pointer line.
        let mut pointer = vg::Path::new();
        pointer.move_to(
            cxp + angle.cos() * cap_r * 0.28,
            cyp + angle.sin() * cap_r * 0.28,
        );
        pointer.line_to(
            cxp + angle.cos() * cap_r * 0.9,
            cyp + angle.sin() * cap_r * 0.9,
        );
        let mut pointer_shadow = vg::Paint::color(vg::Color::rgba(0, 0, 0, 90));
        pointer_shadow.set_line_width((size * 0.075).max(3.0));
        pointer_shadow.set_line_cap(vg::LineCap::Round);
        canvas.stroke_path(&pointer, &pointer_shadow);
        let mut pointer_paint = vg::Paint::color(rgb(mix(self.accent, [255, 255, 255], 0.1)));
        pointer_paint.set_line_width((size * 0.05).max(2.0));
        pointer_paint.set_line_cap(vg::LineCap::Round);
        canvas.stroke_path(&pointer, &pointer_paint);

        // Hover/drag halo.
        if hovered {
            let mut halo = vg::Path::new();
            halo.circle(cxp, cyp, skirt_r + 1.5);
            let mut halo_paint = vg::Paint::color(rgba(
                [self.accent[0], self.accent[1], self.accent[2], 90],
                1.0,
            ));
            halo_paint.set_line_width(1.5);
            canvas.stroke_path(&halo, &halo_paint);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// LED
// ---------------------------------------------------------------------------------------------

/// A round indicator LED that lights up while the bound boolean lens is `true`.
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
            halo.circle(x, y, r * 3.0);
            canvas.fill_path(
                &halo,
                &vg::Paint::radial_gradient(
                    x,
                    y,
                    r * 0.6,
                    r * 3.0,
                    rgba([self.color[0], self.color[1], self.color[2], 150], 1.0),
                    rgba([self.color[0], self.color[1], self.color[2], 0], 1.0),
                ),
            );
        }
        // Bezel.
        let mut bezel = vg::Path::new();
        bezel.circle(x, y, r + 1.5);
        canvas.fill_path(
            &bezel,
            &vg::Paint::linear_gradient(
                x,
                y - r,
                x,
                y + r,
                vg::Color::rgb(20, 20, 24),
                vg::Color::rgb(90, 92, 100),
            ),
        );
        let mut lens = vg::Path::new();
        lens.circle(x, y, r);
        let (hi, lo) = if lit {
            (mix(self.color, [255, 255, 255], 0.65), self.color)
        } else {
            (
                mix(self.color, [0, 0, 0], 0.55),
                mix(self.color, [0, 0, 0], 0.85),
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

/// A chrome stomp switch bound to a boolean parameter.
pub struct Footswitch {
    param_base: ParamWidgetBase,
}

impl Footswitch {
    pub fn new<L, Params, P, FMap>(
        cx: &mut Context,
        params: L,
        params_to_param: FMap,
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
        let size = b.w.min(b.h);
        let (x, y) = (b.x + b.w * 0.5, b.y + b.h * 0.5);
        let r = size * 0.5;
        let pressed = self.param_base.modulated_normalized_value() < 0.5;
        let hovered = mouse_inside(cx, &b);

        // Recessed well.
        let mut well = vg::Path::new();
        well.circle(x, y, r);
        canvas.fill_path(
            &well,
            &vg::Paint::linear_gradient(
                x,
                y - r,
                x,
                y + r,
                vg::Color::rgb(8, 8, 10),
                vg::Color::rgb(70, 72, 80),
            ),
        );
        // Hex nut.
        let nut_r = r * 0.9;
        let mut nut = vg::Path::new();
        for i in 0..6 {
            let a = i as f32 / 6.0 * 2.0 * PI + PI / 6.0;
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
                    (0.0, vg::Color::rgb(210, 213, 220)),
                    (0.5, vg::Color::rgb(120, 124, 134)),
                    (1.0, vg::Color::rgb(190, 193, 200)),
                ],
            ),
        );
        // Stomp cap.
        let lift = if pressed { r * 0.04 } else { -r * 0.04 };
        let cap_r = r * 0.66;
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
                    (0.0, vg::Color::rgb(250, 250, 252)),
                    (0.4, vg::Color::rgb(168, 172, 182)),
                    (1.0, vg::Color::rgb(70, 72, 80)),
                ],
            ),
        );
        let mut rim = vg::Paint::color(vg::Color::rgba(0, 0, 0, if hovered { 60 } else { 130 }));
        rim.set_line_width(1.0);
        canvas.stroke_path(&cap, &rim);
        let mut ring = vg::Path::new();
        ring.circle(x, y + lift, cap_r * 0.55);
        let mut ring_paint = vg::Paint::color(vg::Color::rgba(255, 255, 255, 60));
        ring_paint.set_line_width(1.0);
        canvas.stroke_path(&ring, &ring_paint);
    }
}

// ---------------------------------------------------------------------------------------------
// Pedal plate and dimming overlay
// ---------------------------------------------------------------------------------------------

/// The painted enclosure of a pedal: gradient paint, bevel, screws and an engraved label plate.
pub struct Plate {
    palette: Palette,
}

impl Plate {
    pub fn new(cx: &mut Context, palette: Palette) -> Handle<'_, Self> {
        Self { palette }.build(cx, |_| {}).hoverable(false)
    }
}

impl View for Plate {
    fn element(&self) -> Option<&'static str> {
        Some("plate")
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &mut Canvas) {
        let b = cx.bounds();
        let p = &self.palette;
        let radius = 14.0;

        // Ground shadow.
        let shadow = vg::Paint::box_gradient(
            b.x,
            b.y + 6.0,
            b.w,
            b.h,
            radius,
            22.0,
            vg::Color::rgba(0, 0, 0, 170),
            vg::Color::rgba(0, 0, 0, 0),
        );
        let mut sp = vg::Path::new();
        sp.rect(b.x - 30.0, b.y - 24.0, b.w + 60.0, b.h + 70.0);
        canvas.fill_path(&sp, &shadow);

        // Body.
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
                    (0.55, rgb(mix(p.top, p.bottom, 0.6))),
                    (1.0, rgb(p.bottom)),
                ],
            ),
        );

        // Fine speckled-paint texture: cheap deterministic dots.
        let mut dots = vg::Path::new();
        let mut seed: u32 = 0x9E37_79B9;
        for _ in 0..90 {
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
        canvas.fill_path(&dots, &vg::Paint::color(vg::Color::rgba(255, 255, 255, 22)));

        // Bevel: bright top edge, dark bottom edge.
        let mut edge = vg::Path::new();
        edge.rounded_rect(b.x + 0.5, b.y + 0.5, b.w - 1.0, b.h - 1.0, radius);
        let mut edge_paint = vg::Paint::linear_gradient(
            b.x,
            b.y,
            b.x,
            b.y + b.h,
            vg::Color::rgba(255, 255, 255, 110),
            vg::Color::rgba(0, 0, 0, 150),
        );
        edge_paint.set_line_width(1.5);
        canvas.stroke_path(&edge, &edge_paint);

        // Engraved inner panel.
        let inset = 10.0;
        let mut panel = vg::Path::new();
        panel.rounded_rect(
            b.x + inset,
            b.y + inset,
            b.w - inset * 2.0,
            b.h - inset * 2.0,
            9.0,
        );
        let mut panel_paint = vg::Paint::color(vg::Color::rgba(0, 0, 0, 38));
        panel_paint.set_line_width(1.0);
        canvas.stroke_path(&panel, &panel_paint);

        // Screws.
        for (sx, sy) in [
            (b.x + 15.0, b.y + 15.0),
            (b.x + b.w - 15.0, b.y + 15.0),
            (b.x + 15.0, b.y + b.h - 15.0),
            (b.x + b.w - 15.0, b.y + b.h - 15.0),
        ] {
            let mut screw = vg::Path::new();
            screw.circle(sx, sy, 4.0);
            canvas.fill_path(
                &screw,
                &vg::Paint::linear_gradient(
                    sx - 3.0,
                    sy - 3.0,
                    sx + 3.0,
                    sy + 3.0,
                    vg::Color::rgb(210, 212, 218),
                    vg::Color::rgb(70, 72, 80),
                ),
            );
            let mut slot = vg::Path::new();
            slot.move_to(sx - 2.5, sy + 1.0);
            slot.line_to(sx + 2.5, sy - 1.0);
            let mut slot_paint = vg::Paint::color(vg::Color::rgba(0, 0, 0, 170));
            slot_paint.set_line_width(1.0);
            canvas.stroke_path(&slot, &slot_paint);
        }
    }
}

/// A translucent overlay that darkens a pedal while it is bypassed.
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
        path.rounded_rect(b.x, b.y, b.w, b.h, 14.0);
        canvas.fill_path(&path, &vg::Paint::color(vg::Color::rgba(8, 9, 12, 128)));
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

        // Well.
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

/// The window background: a dark brushed-metal gradient with a soft vignette.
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
                vg::Color::rgb(27, 29, 36),
                vg::Color::rgb(11, 12, 15),
            ),
        );
        canvas.fill_path(
            &full,
            &vg::Paint::radial_gradient(
                b.x + b.w * 0.5,
                b.y + b.h * 0.42,
                b.h * 0.2,
                b.w * 0.75,
                vg::Color::rgba(70, 78, 100, 46),
                vg::Color::rgba(0, 0, 0, 120),
            ),
        );
        // Fine horizontal brushing.
        let mut lines = vg::Path::new();
        let mut y = b.y;
        while y < b.y + b.h {
            lines.move_to(b.x, y);
            lines.line_to(b.x + b.w, y);
            y += 3.0;
        }
        let mut paint = vg::Paint::color(vg::Color::rgba(255, 255, 255, 5));
        paint.set_line_width(1.0);
        canvas.stroke_path(&lines, &paint);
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
