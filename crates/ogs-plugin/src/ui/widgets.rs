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
    /// Silkscreen colour used for the printed level dots around the knob.
    print: [u8; 3],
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
        print: [u8; 3],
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
            print,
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
        let body_r = ring_r * 0.80;
        let hovered = mouse_inside(cx, &b) || self.drag_active;

        let start = (-KNOB_SWEEP_DEG - 90.0).to_radians();
        let end = (KNOB_SWEEP_DEG - 90.0).to_radians();
        let angle = start + (end - start) * value;

        // Printed level markers on the face, exactly where the original screen print sits.
        let tick_count = match self.style {
            KnobStyle::FlutedBlack | KnobStyle::MachinedAluminum => 11,
            KnobStyle::BossCap(_) => 3,
            KnobStyle::MxrFluted | KnobStyle::SilverSkirt => 0,
        };
        if tick_count > 0 {
            let mut dots = vg::Path::new();
            let dot_r = match self.style {
                KnobStyle::BossCap(_) => (size * 0.022).max(0.9),
                _ => (size * 0.016).max(0.8),
            };
            let dot_ring = ring_r * 1.16;
            for i in 0..tick_count {
                let t = if tick_count == 1 {
                    0.5
                } else {
                    i as f32 / (tick_count - 1) as f32
                };
                let a = start + (end - start) * t;
                dots.circle(cxp + a.cos() * dot_ring, cyp + a.sin() * dot_ring, dot_r);
            }
            canvas.fill_path(
                &dots,
                &vg::Paint::color(vg::Color::rgba(
                    self.print[0],
                    self.print[1],
                    self.print[2],
                    190,
                )),
            );
        }

        // Soft cast shadow under the knob body.
        let shadow = vg::Paint::radial_gradient(
            cxp + body_r * 0.08,
            cyp + body_r * 0.2,
            body_r * 0.72,
            body_r * 1.34,
            vg::Color::rgba(0, 0, 0, 150),
            vg::Color::rgba(0, 0, 0, 0),
        );
        let mut sp = vg::Path::new();
        sp.circle(cxp + body_r * 0.08, cyp + body_r * 0.2, body_r * 1.34);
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

/// Black fluted stompbox knob (TS-808/TS9 with 6 wide flutes, or MXR Phase 90 with 10 fine ridges).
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
            vg::Color::rgb(48, 50, 56),
            vg::Color::rgb(8, 9, 12),
        ),
    );

    // Fluted perimeter lobes rotating with `angle`.
    let mut lobe_path = vg::Path::new();
    let steps = flutes * 8;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = angle + t * TAU;
        let wave = (t * flutes as f32 * TAU).cos();
        let depth = if mxr_grip { 0.055 } else { 0.045 };
        let rad = r * (0.965 + depth * wave);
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
            vg::Color::rgb(58, 60, 68),
            vg::Color::rgb(12, 13, 17),
        ),
    );
    let mut rim = vg::Paint::color(vg::Color::rgba(0, 0, 0, 170));
    rim.set_line_width(1.0);
    canvas.stroke_path(&lobe_path, &rim);

    if mxr_grip {
        // MXR: one large domed black body with a crisp moulded edge.
        let dome_r = r * 0.90;
        let mut dome = vg::Path::new();
        dome.circle(cx, cy, dome_r);
        canvas.fill_path(
            &dome,
            &vg::Paint::radial_gradient(
                cx - dome_r * 0.35,
                cy - dome_r * 0.4,
                dome_r * 0.05,
                dome_r * 1.35,
                vg::Color::rgb(58, 60, 68),
                vg::Color::rgb(10, 11, 15),
            ),
        );
        // Moulded highlight along the upper-left edge.
        let mut glint = vg::Path::new();
        glint.arc(
            cx,
            cy,
            dome_r * 0.86,
            PI * 1.02,
            PI * 1.63,
            vg::Solidity::Solid,
        );
        let mut gp = vg::Paint::color(vg::Color::rgba(255, 255, 255, 34));
        gp.set_line_width(1.4);
        canvas.stroke_path(&glint, &gp);
    } else {
        // TS: shallow matte top cap with a soft chamfer.
        let cap_r = r * 0.86;
        let mut cap = vg::Path::new();
        cap.circle(cx, cy, cap_r);
        canvas.fill_path(
            &cap,
            &vg::Paint::radial_gradient(
                cx - cap_r * 0.3,
                cy - cap_r * 0.34,
                cap_r * 0.1,
                cap_r * 1.4,
                vg::Color::rgb(40, 42, 47),
                vg::Color::rgb(12, 13, 17),
            ),
        );
        let mut chamfer = vg::Paint::color(vg::Color::rgba(255, 255, 255, 26));
        chamfer.set_line_width(1.1);
        canvas.stroke_path(&cap, &chamfer);
    }

    // Bold white pointer bar painted to the rim.
    let mut ptr = vg::Path::new();
    ptr.move_to(cx + angle.cos() * r * 0.10, cy + angle.sin() * r * 0.10);
    ptr.line_to(cx + angle.cos() * r * 0.97, cy + angle.sin() * r * 0.97);
    let mut pp = vg::Paint::color(vg::Color::rgb(248, 249, 252));
    pp.set_line_width((r * 0.13).max(2.0));
    pp.set_line_cap(vg::LineCap::Round);
    canvas.stroke_path(&ptr, &pp);
}

/// Classic Japanese compact knob (DS-1 / DD-3 / DM-2): black ribbed skirt + polished metal cap.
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
            vg::Color::rgb(54, 56, 64),
            vg::Color::rgb(8, 9, 12),
        ),
    );

    let mut ribs = vg::Path::new();
    let ribs_n = 26;
    for i in 0..ribs_n {
        let a = i as f32 / ribs_n as f32 * TAU;
        ribs.move_to(cx + a.cos() * r * 0.80, cy + a.sin() * r * 0.80);
        ribs.line_to(cx + a.cos() * r * 0.985, cy + a.sin() * r * 0.985);
    }
    let mut rp = vg::Paint::color(vg::Color::rgba(255, 255, 255, 30));
    rp.set_line_width(1.0);
    canvas.stroke_path(&ribs, &rp);

    // Inner dark collar under the metal cap.
    let mut collar = vg::Path::new();
    collar.circle(cx, cy, r * 0.80);
    canvas.fill_path(&collar, &vg::Paint::color(vg::Color::rgb(16, 17, 21)));

    // Polished metal cap: bright chrome for DS-1/DM-2, colour-anodized for the DD-3.
    let cap_r = r * 0.70;
    let hi = mix(cap_rgb, [255, 255, 255], 0.62);
    let mid = cap_rgb;
    let lo = mix(cap_rgb, [0, 0, 0], 0.55);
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
                (0.0, rgb(hi)),
                (0.42, rgb(mid)),
                (0.62, rgb(mix(mid, [255, 255, 255], 0.30))),
                (1.0, rgb(lo)),
            ],
        ),
    );
    let mut cap_rim = vg::Paint::color(vg::Color::rgba(255, 255, 255, 120));
    cap_rim.set_line_width(1.0);
    canvas.stroke_path(&cap, &cap_rim);

    // Recessed screw-slot pointer running across the cap.
    let mut slot = vg::Path::new();
    slot.move_to(
        cx + angle.cos() * cap_r * 0.94,
        cy + angle.sin() * cap_r * 0.94,
    );
    slot.line_to(
        cx - angle.cos() * cap_r * 0.94,
        cy - angle.sin() * cap_r * 0.94,
    );
    let mut p_shadow = vg::Paint::color(vg::Color::rgba(0, 0, 0, 175));
    p_shadow.set_line_width((r * 0.10).max(2.0));
    p_shadow.set_line_cap(vg::LineCap::Round);
    canvas.stroke_path(&slot, &p_shadow);
    let mut p_fill = vg::Paint::color(vg::Color::rgba(255, 255, 255, 70));
    p_fill.set_line_width((r * 0.035).max(0.9));
    p_fill.set_line_cap(vg::LineCap::Round);
    canvas.stroke_path(&slot, &p_fill);
}

/// Vintage CE-1 skirted knob: wide black fluted skirt with a gleaming brushed silver top disc.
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
            vg::Color::rgb(58, 60, 68),
            vg::Color::rgb(10, 11, 15),
        ),
    );

    // 24 fine vertical ribs on the skirt.
    let mut ribs = vg::Path::new();
    for i in 0..24 {
        let a = i as f32 / 24.0 * TAU;
        ribs.move_to(cx + a.cos() * r * 0.78, cy + a.sin() * r * 0.78);
        ribs.line_to(cx + a.cos() * r * 0.98, cy + a.sin() * r * 0.98);
    }
    let mut rp = vg::Paint::color(vg::Color::rgba(255, 255, 255, 24));
    rp.set_line_width(1.0);
    canvas.stroke_path(&ribs, &rp);

    let cap_r = r * 0.72;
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
                (0.0, vg::Color::rgb(238, 242, 248)),
                (0.42, vg::Color::rgb(172, 178, 190)),
                (0.60, vg::Color::rgb(226, 231, 239)),
                (1.0, vg::Color::rgb(86, 92, 104)),
            ],
        ),
    );
    let mut rim = vg::Paint::color(vg::Color::rgba(0, 0, 0, 150));
    rim.set_line_width(1.0);
    canvas.stroke_path(&cap, &rim);

    // Dark engraved pointer on the silver cap.
    let mut ptr = vg::Path::new();
    ptr.move_to(
        cx + angle.cos() * cap_r * 0.16,
        cy + angle.sin() * cap_r * 0.16,
    );
    ptr.line_to(
        cx + angle.cos() * cap_r * 0.95,
        cy + angle.sin() * cap_r * 0.95,
    );
    let mut pp = vg::Paint::color(vg::Color::rgb(16, 20, 30));
    pp.set_line_width((r * 0.12).max(1.8));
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

    // Flat chrome washer.
    let mut washer = vg::Path::new();
    washer.circle(x, y, r);
    canvas.fill_path(
        &washer,
        &vg::Paint::linear_gradient(
            x,
            y - r,
            x,
            y + r,
            vg::Color::rgb(226, 230, 238),
            vg::Color::rgb(88, 92, 104),
        ),
    );
    let mut teeth = vg::Path::new();
    for i in 0..20 {
        let a = i as f32 / 20.0 * TAU;
        teeth.move_to(x + a.cos() * (r * 0.90), y + a.sin() * (r * 0.90));
        teeth.line_to(x + a.cos() * (r * 0.985), y + a.sin() * (r * 0.985));
    }
    let mut tp = vg::Paint::color(vg::Color::rgba(0, 0, 0, 70));
    tp.set_line_width(0.9);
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

/// Iconic TS-808/TS9 large square chrome stomp switch in a cast metal bezel.
fn draw_footswitch_rectangular_pad(
    canvas: &mut Canvas,
    b: BoundingBox,
    active: bool,
    hovered: bool,
) {
    let shift = if active { 1.2 } else { 0.0 };
    let radius = 4.0;

    // Cast bezel with a soft drop shadow.
    let shadow = vg::Paint::box_gradient(
        b.x + 1.0,
        b.y + 3.0,
        b.w,
        b.h,
        radius,
        8.0,
        vg::Color::rgba(0, 0, 0, 150),
        vg::Color::rgba(0, 0, 0, 0),
    );
    let mut sp = vg::Path::new();
    sp.rect(b.x - 4.0, b.y - 2.0, b.w + 8.0, b.h + 14.0);
    canvas.fill_path(&sp, &shadow);

    let mut frame = vg::Path::new();
    frame.rounded_rect(b.x, b.y, b.w, b.h, radius);
    canvas.fill_path(
        &frame,
        &vg::Paint::linear_gradient_stops(
            b.x,
            b.y,
            b.x,
            b.y + b.h,
            [
                (0.0, vg::Color::rgb(224, 228, 234)),
                (0.30, vg::Color::rgb(176, 182, 190)),
                (0.72, vg::Color::rgb(140, 146, 156)),
                (1.0, vg::Color::rgb(92, 98, 108)),
            ],
        ),
    );
    let mut frame_rim = vg::Paint::color(vg::Color::rgba(18, 20, 24, 170));
    frame_rim.set_line_width(1.0);
    canvas.stroke_path(&frame, &frame_rim);

    // Recessed inner well.
    let inset = 5.0;
    let mut well = vg::Path::new();
    well.rounded_rect(
        b.x + inset,
        b.y + inset,
        b.w - inset * 2.0,
        b.h - inset * 2.0,
        2.5,
    );
    canvas.fill_path(&well, &vg::Paint::color(vg::Color::rgb(72, 76, 84)));

    // Brushed chrome button face.
    let mut button = vg::Path::new();
    button.rounded_rect(
        b.x + inset + 1.5,
        b.y + inset + 1.5 + shift,
        b.w - (inset + 1.5) * 2.0,
        b.h - (inset + 1.5) * 2.0 - shift,
        2.0,
    );
    canvas.fill_path(
        &button,
        &vg::Paint::linear_gradient_stops(
            b.x,
            b.y + inset,
            b.x,
            b.y + b.h - inset,
            [
                (0.0, vg::Color::rgb(236, 238, 242)),
                (0.42, vg::Color::rgb(198, 202, 210)),
                (0.55, vg::Color::rgb(214, 218, 224)),
                (1.0, vg::Color::rgb(152, 157, 166)),
            ],
        ),
    );
    let mut bp = vg::Paint::color(vg::Color::rgba(30, 33, 38, if hovered { 120 } else { 170 }));
    bp.set_line_width(1.1);
    canvas.stroke_path(&button, &bp);

    // Faint brushed-metal grain.
    let mut grain = vg::Path::new();
    let mut gx = b.x + inset + 4.0;
    while gx < b.x + b.w - inset - 4.0 {
        grain.move_to(gx, b.y + inset + 3.0 + shift);
        grain.line_to(gx, b.y + b.h - inset - 3.0);
        gx += 3.0;
    }
    let mut gp = vg::Paint::color(vg::Color::rgba(255, 255, 255, 16));
    gp.set_line_width(0.7);
    canvas.stroke_path(&grain, &gp);
}

/// Iconic Boss hinged black rubber treadle pad with raised ribs and bottom silver thumbscrew.
fn draw_footswitch_boss_treadle(canvas: &mut Canvas, b: BoundingBox, active: bool, hovered: bool) {
    let shift = if active { 0.0 } else { 1.6 };
    let pad_h = b.h - 8.0;

    // Hinged metallic treadle base shadow.
    let mut base = vg::Path::new();
    base.rounded_rect(b.x, b.y + shift, b.w, pad_h, 7.0);
    canvas.fill_path(&base, &vg::Paint::color(vg::Color::rgb(10, 11, 14)));

    // Matte black rubber tread pad.
    let mut rubber = vg::Path::new();
    rubber.rounded_rect(b.x + 3.0, b.y + 3.0 + shift, b.w - 6.0, pad_h - 6.0, 5.0);
    canvas.fill_path(
        &rubber,
        &vg::Paint::linear_gradient_stops(
            b.x,
            b.y,
            b.x,
            b.y + pad_h,
            [
                (0.0, vg::Color::rgb(48, 50, 56)),
                (0.18, vg::Color::rgb(38, 40, 45)),
                (0.82, vg::Color::rgb(26, 27, 31)),
                (1.0, vg::Color::rgb(18, 19, 23)),
            ],
        ),
    );
    let mut rr = vg::Paint::color(vg::Color::rgba(255, 255, 255, 18));
    rr.set_line_width(1.0);
    canvas.stroke_path(&rubber, &rr);

    // Top & bottom rubber tread bars (leaving a smooth centre band for the stamped label).
    let mut ribs = vg::Path::new();
    let bar_inset = 13.0;
    for ry in [
        b.y + 9.0 + shift,
        b.y + 14.0 + shift,
        b.y + pad_h - 15.0 + shift,
        b.y + pad_h - 10.0 + shift,
    ] {
        ribs.move_to(b.x + bar_inset, ry);
        ribs.line_to(b.x + b.w - bar_inset, ry);
    }
    let mut rp = vg::Paint::color(vg::Color::rgba(
        255,
        255,
        255,
        if hovered { 46 } else { 22 },
    ));
    rp.set_line_width(2.0);
    rp.set_line_cap(vg::LineCap::Round);
    canvas.stroke_path(&ribs, &rp);

    // Iconic knurled silver thumbscrew at the bottom centre.
    let sx = b.x + b.w * 0.5;
    let sy = b.y + b.h - 3.0;
    let mut screw = vg::Path::new();
    screw.circle(sx, sy, 5.0);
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
    let mut slot = vg::Path::new();
    slot.move_to(sx - 2.6, sy);
    slot.line_to(sx + 2.6, sy);
    let mut sp = vg::Paint::color(vg::Color::rgba(10, 12, 16, 190));
    sp.set_line_width(1.0);
    canvas.stroke_path(&slot, &sp);
}

/// Vintage CE-1 heavy round chrome console switch set into a wide metal collar.
fn draw_footswitch_vintage_pad(canvas: &mut Canvas, b: BoundingBox, active: bool, hovered: bool) {
    let size = b.w.min(b.h);
    let (x, y) = (b.x + b.w * 0.5, b.y + b.h * 0.5);
    let r = size * 0.5;

    // Recessed dark well.
    let mut well = vg::Path::new();
    well.circle(x, y, r);
    canvas.fill_path(&well, &vg::Paint::color(vg::Color::rgb(24, 25, 28)));

    // Wide brushed aluminium collar.
    let collar_r = r * 0.94;
    let mut collar = vg::Path::new();
    collar.circle(x, y, collar_r);
    canvas.fill_path(
        &collar,
        &vg::Paint::linear_gradient_stops(
            x - collar_r,
            y - collar_r,
            x + collar_r,
            y + collar_r,
            [
                (0.0, vg::Color::rgb(228, 232, 238)),
                (0.35, vg::Color::rgb(168, 174, 184)),
                (0.62, vg::Color::rgb(208, 212, 220)),
                (1.0, vg::Color::rgb(104, 110, 122)),
            ],
        ),
    );
    let mut cr = vg::Paint::color(vg::Color::rgba(0, 0, 0, 170));
    cr.set_line_width(1.0);
    canvas.stroke_path(&collar, &cr);

    // Fine concentric machined rings on the collar.
    let mut rings = vg::Path::new();
    for i in 1..4 {
        let rr = collar_r * (0.72 + i as f32 * 0.05);
        rings.circle(x, y, rr);
    }
    let mut rg = vg::Paint::color(vg::Color::rgba(40, 44, 52, 60));
    rg.set_line_width(0.8);
    canvas.stroke_path(&rings, &rg);

    // Chrome plunger, raised when bypassed and sunk when engaged.
    let lift = if active { 0.0 } else { -1.4 };
    let cap_r = r * 0.56;
    let mut cap = vg::Path::new();
    cap.circle(x, y + lift, cap_r);
    canvas.fill_path(
        &cap,
        &vg::Paint::radial_gradient_stops(
            x - cap_r * 0.32,
            y + lift - cap_r * 0.4,
            0.0,
            cap_r * 1.5,
            [
                (0.0, vg::Color::rgb(250, 250, 252)),
                (0.40, vg::Color::rgb(196, 200, 208)),
                (0.68, vg::Color::rgb(222, 226, 232)),
                (1.0, vg::Color::rgb(96, 100, 110)),
            ],
        ),
    );
    let mut rim = vg::Paint::color(vg::Color::rgba(0, 0, 0, if hovered { 80 } else { 150 }));
    rim.set_line_width(1.2);
    canvas.stroke_path(&cap, &rim);
}

// ---------------------------------------------------------------------------------------------
// Pedal plate (hardware enclosure) and dimming overlay
// ---------------------------------------------------------------------------------------------

/// The painted hardware enclosure of a pedal, rendered to match its real-world inspiration
/// without any brand logo.
pub struct Plate {
    palette: Palette,
    style: EnclosureStyle,
    /// Enclosure width in millimetres.
    design_w: f32,
    /// Enclosure depth in millimetres.
    design_h: f32,
}

impl Plate {
    pub fn new(
        cx: &mut Context,
        palette: Palette,
        style: EnclosureStyle,
        design_w: f32,
        design_h: f32,
    ) -> Handle<'_, Self> {
        Self {
            palette,
            style,
            design_w,
            design_h,
        }
        .build(cx, |_| {})
        .hoverable(false)
    }
}

impl View for Plate {
    fn element(&self) -> Option<&'static str> {
        Some("plate")
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &mut Canvas) {
        let b = cx.bounds();
        if b.w <= 2.0 || b.h <= 2.0 {
            return;
        }
        let p = &self.palette;
        // Draw in the enclosure's real millimetre coordinates and let the canvas scale everything
        // to the widget bounds, so line weights and hardware details stay proportional at any zoom.
        canvas.save();
        canvas.translate(b.x, b.y);
        canvas.scale(b.w / self.design_w, b.h / self.design_h);
        let local = BoundingBox {
            x: 0.0,
            y: 0.0,
            w: self.design_w,
            h: self.design_h,
        };
        match self.style {
            EnclosureStyle::TubeOverdrive => draw_plate_ts(canvas, local, p),
            EnclosureStyle::BossCompact => draw_plate_boss(canvas, local, p, false),
            EnclosureStyle::BossCompactPanel => draw_plate_boss(canvas, local, p, true),
            EnclosureStyle::VintageChorus => draw_plate_ce1(canvas, local, p),
            EnclosureStyle::MxrCompact => draw_plate_mxr(canvas, local, p),
            EnclosureStyle::BoutiqueCab => draw_plate_cab(canvas, local, p),
        }
        canvas.restore();
    }
}

/// Soft contact shadow cast by the enclosure onto the board. Coordinates are millimetres.
fn enclosure_shadow(canvas: &mut Canvas, b: BoundingBox, radius: f32) {
    let shadow = vg::Paint::box_gradient(
        b.x + 0.5,
        b.y + 1.6,
        b.w,
        b.h,
        radius,
        5.0,
        vg::Color::rgba(0, 0, 0, 210),
        vg::Color::rgba(0, 0, 0, 0),
    );
    let mut sp = vg::Path::new();
    sp.rect(b.x - 6.0, b.y - 4.0, b.w + 12.0, b.h + 12.0);
    canvas.fill_path(&sp, &shadow);
}

/// Powder-coat speckle texture, deterministic so it does not shimmer between frames.
fn face_speckle(canvas: &mut Canvas, b: BoundingBox, alpha: u8) {
    let mut dots = vg::Path::new();
    let mut seed: u32 = 0x9E37_79B9;
    let count = ((b.w * b.h) / 18.0) as usize;
    for _ in 0..count {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let fx = (seed >> 8) as f32 / (1u32 << 24) as f32;
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let fy = (seed >> 8) as f32 / (1u32 << 24) as f32;
        dots.rect(
            b.x + 1.5 + fx * (b.w - 3.0),
            b.y + 1.5 + fy * (b.h - 3.0),
            0.35,
            0.35,
        );
    }
    canvas.fill_path(
        &dots,
        &vg::Paint::color(vg::Color::rgba(255, 255, 255, alpha)),
    );
}

/// Bright top-edge / dark bottom-edge bevel that sells the cast metal body.
fn bevel_stroke(canvas: &mut Canvas, b: BoundingBox, radius: f32) {
    let mut edge = vg::Path::new();
    edge.rounded_rect(b.x + 0.2, b.y + 0.2, b.w - 0.4, b.h - 0.4, radius);
    let mut edge_paint = vg::Paint::linear_gradient(
        b.x,
        b.y,
        b.x,
        b.y + b.h,
        vg::Color::rgba(255, 255, 255, 120),
        vg::Color::rgba(0, 0, 0, 165),
    );
    edge_paint.set_line_width(0.45);
    canvas.stroke_path(&edge, &edge_paint);
}

/// 9V DC barrel jack collar on the top edge of the enclosure.
fn draw_dc_jack(canvas: &mut Canvas, x: f32, y: f32, r: f32) {
    let mut collar = vg::Path::new();
    collar.circle(x, y, r);
    canvas.fill_path(
        &collar,
        &vg::Paint::linear_gradient(
            x,
            y - r,
            x,
            y + r,
            vg::Color::rgb(30, 31, 35),
            vg::Color::rgb(8, 9, 11),
        ),
    );
    let mut bore = vg::Path::new();
    bore.circle(x, y, r * 0.62);
    canvas.fill_path(&bore, &vg::Paint::color(vg::Color::rgb(5, 5, 7)));
    let mut rim = vg::Paint::color(vg::Color::rgba(255, 255, 255, 55));
    rim.set_line_width(0.35);
    canvas.stroke_path(&collar, &rim);
}

/// 1979 Ibanez TS-808/TS9: stepped cast enclosure, narrow control deck, wide lower body with a
/// white screen-printed frame and a top-centre DC jack. Design space: 70 x 125 mm.
fn draw_plate_ts(canvas: &mut Canvas, b: BoundingBox, p: &Palette) {
    let deck = BoundingBox {
        x: b.x + 2.0,
        y: b.y,
        w: b.w - 4.0,
        h: 46.0,
    };
    let body = BoundingBox {
        x: b.x,
        y: b.y + 43.5,
        w: b.w,
        h: b.h - 43.5,
    };

    enclosure_shadow(canvas, body, 5.0);

    // Narrow upper control deck.
    let mut deck_path = vg::Path::new();
    deck_path.rounded_rect_varying(deck.x, deck.y, deck.w, deck.h, 4.0, 4.0, 0.0, 0.0);
    canvas.fill_path(
        &deck_path,
        &vg::Paint::linear_gradient_stops(
            deck.x,
            deck.y,
            deck.x,
            deck.y + deck.h,
            [
                (0.0, rgb(mix(p.top, [255, 255, 255], 0.06))),
                (0.55, rgb(p.top)),
                (1.0, rgb(mix(p.top, p.bottom, 0.55))),
            ],
        ),
    );

    // Wide lower body.
    let mut body_path = vg::Path::new();
    body_path.rounded_rect_varying(body.x, body.y, body.w, body.h, 0.0, 0.0, 6.0, 6.0);
    canvas.fill_path(
        &body_path,
        &vg::Paint::linear_gradient_stops(
            body.x,
            body.y,
            body.x,
            body.y + body.h,
            [
                (0.0, rgb(mix(p.top, p.bottom, 0.25))),
                (0.55, rgb(mix(p.top, p.bottom, 0.6))),
                (1.0, rgb(p.bottom)),
            ],
        ),
    );

    face_speckle(canvas, deck, 18);
    face_speckle(canvas, body, 16);

    // Ledge shadow where the body steps out under the deck.
    let mut ledge = vg::Path::new();
    ledge.rect(deck.x, body.y - 2.5, deck.w, 2.5);
    canvas.fill_path(
        &ledge,
        &vg::Paint::linear_gradient(
            deck.x,
            body.y - 2.5,
            deck.x,
            body.y,
            vg::Color::rgba(0, 0, 0, 0),
            vg::Color::rgba(0, 0, 0, 150),
        ),
    );
    let mut step_line = vg::Path::new();
    step_line.move_to(deck.x, body.y);
    step_line.line_to(deck.x + deck.w, body.y);
    let mut sl = vg::Paint::color(vg::Color::rgba(0, 0, 0, 160));
    sl.set_line_width(0.35);
    canvas.stroke_path(&step_line, &sl);
    let mut step_hi = vg::Path::new();
    step_hi.move_to(body.x + 1.0, body.y + 0.4);
    step_hi.line_to(body.x + body.w - 1.0, body.y + 0.4);
    let mut sh = vg::Paint::color(vg::Color::rgba(255, 255, 255, 70));
    sh.set_line_width(0.35);
    canvas.stroke_path(&step_hi, &sh);

    // White screen-printed frame around the lower face.
    let mut frame = vg::Path::new();
    frame.rounded_rect(b.x + 4.0, b.y + 50.0, b.w - 8.0, 68.0, 2.0);
    let mut fp = vg::Paint::color(vg::Color::rgba(p.print[0], p.print[1], p.print[2], 225));
    fp.set_line_width(0.5);
    canvas.stroke_path(&frame, &fp);

    draw_dc_jack(canvas, b.x + b.w * 0.5, b.y + 2.2, 2.6);

    // Body bevel and deck rim.
    let mut body_edge = vg::Path::new();
    body_edge.rounded_rect_varying(
        body.x + 0.2,
        body.y + 0.2,
        body.w - 0.4,
        body.h - 0.4,
        0.0,
        0.0,
        6.0,
        6.0,
    );
    let mut be = vg::Paint::linear_gradient(
        body.x,
        body.y,
        body.x,
        body.y + body.h,
        vg::Color::rgba(255, 255, 255, 120),
        vg::Color::rgba(0, 0, 0, 165),
    );
    be.set_line_width(0.45);
    canvas.stroke_path(&body_edge, &be);

    let mut deck_edge = vg::Path::new();
    deck_edge.rounded_rect_varying(
        deck.x + 0.2,
        deck.y + 0.2,
        deck.w - 0.4,
        deck.h - 0.4,
        4.0,
        4.0,
        0.0,
        0.0,
    );
    let mut de = vg::Paint::linear_gradient(
        deck.x,
        deck.y,
        deck.x,
        deck.y + deck.h,
        vg::Color::rgba(255, 255, 255, 120),
        vg::Color::rgba(0, 0, 0, 120),
    );
    de.set_line_width(0.45);
    canvas.stroke_path(&deck_edge, &de);
}

/// Classic Boss compact: moulded body with a raised, slightly inset control deck and a
/// full-width hinged treadle recess below it. Design space: 73 x 129 mm.
fn draw_plate_boss(canvas: &mut Canvas, b: BoundingBox, p: &Palette, black_panel: bool) {
    let radius = 5.0;
    enclosure_shadow(canvas, b, radius);

    let mut body_path = vg::Path::new();
    body_path.rounded_rect(b.x, b.y, b.w, b.h, radius);
    canvas.fill_path(
        &body_path,
        &vg::Paint::linear_gradient_stops(
            b.x,
            b.y,
            b.x,
            b.y + b.h,
            [
                (0.0, rgb(mix(p.top, [255, 255, 255], 0.04))),
                (0.5, rgb(p.top)),
                (1.0, rgb(p.bottom)),
            ],
        ),
    );
    face_speckle(canvas, b, 14);

    // Raised control deck.
    let deck = BoundingBox {
        x: b.x + 2.0,
        y: b.y + 1.2,
        w: b.w - 4.0,
        h: 49.0,
    };
    let mut deck_shadow = vg::Path::new();
    deck_shadow.rounded_rect(deck.x, deck.y + 1.2, deck.w, deck.h, 4.0);
    canvas.fill_path(
        &deck_shadow,
        &vg::Paint::color(vg::Color::rgba(0, 0, 0, 70)),
    );
    let mut deck_path = vg::Path::new();
    deck_path.rounded_rect(deck.x, deck.y, deck.w, deck.h, 4.0);
    canvas.fill_path(
        &deck_path,
        &if black_panel {
            vg::Paint::linear_gradient_stops(
                deck.x,
                deck.y,
                deck.x,
                deck.y + deck.h,
                [
                    (0.0, vg::Color::rgb(32, 33, 36)),
                    (0.55, vg::Color::rgb(20, 21, 24)),
                    (1.0, vg::Color::rgb(12, 13, 15)),
                ],
            )
        } else {
            vg::Paint::linear_gradient_stops(
                deck.x,
                deck.y,
                deck.x,
                deck.y + deck.h,
                [
                    (0.0, rgb(mix(p.top, [255, 255, 255], 0.10))),
                    (0.6, rgb(mix(p.top, [255, 255, 255], 0.03))),
                    (1.0, rgb(mix(p.top, p.bottom, 0.30))),
                ],
            )
        },
    );
    let mut deck_edge = vg::Paint::linear_gradient(
        deck.x,
        deck.y,
        deck.x,
        deck.y + deck.h,
        vg::Color::rgba(255, 255, 255, 70),
        vg::Color::rgba(0, 0, 0, 70),
    );
    deck_edge.set_line_width(0.4);
    canvas.stroke_path(&deck_path, &deck_edge);

    // Molded step shadow and body highlight where the raised deck meets the lower shell.
    let mut lip = vg::Path::new();
    lip.rect(deck.x, deck.y + deck.h, deck.w, 2.5);
    canvas.fill_path(
        &lip,
        &vg::Paint::linear_gradient(
            deck.x,
            deck.y + deck.h,
            deck.x,
            deck.y + deck.h + 2.5,
            vg::Color::rgba(0, 0, 0, 120),
            vg::Color::rgba(0, 0, 0, 0),
        ),
    );
    let mut lip_hi = vg::Path::new();
    lip_hi.move_to(deck.x + 1.0, deck.y + deck.h + 0.4);
    lip_hi.line_to(deck.x + deck.w - 1.0, deck.y + deck.h + 0.4);
    let mut lh = vg::Paint::color(vg::Color::rgba(255, 255, 255, 55));
    lh.set_line_width(0.35);
    canvas.stroke_path(&lip_hi, &lh);

    // Recessed treadle well under the rubber pad.
    let mut well = vg::Path::new();
    well.rounded_rect(b.x + 3.0, b.y + 76.0, b.w - 6.0, 48.0, 3.0);
    canvas.fill_path(&well, &vg::Paint::color(vg::Color::rgba(0, 0, 0, 55)));
    let mut well_hi = vg::Paint::color(vg::Color::rgba(255, 255, 255, 30));
    well_hi.set_line_width(0.35);
    canvas.stroke_path(&well, &well_hi);

    bevel_stroke(canvas, b, radius);
}

/// 1976 Boss CE-1 console: warm charcoal body with a full-width brushed aluminium control strip.
/// Design space: 260 x 180 mm.
fn draw_plate_ce1(canvas: &mut Canvas, b: BoundingBox, p: &Palette) {
    let radius = 8.0;
    enclosure_shadow(canvas, b, radius);

    let mut body_path = vg::Path::new();
    body_path.rounded_rect(b.x, b.y, b.w, b.h, radius);
    canvas.fill_path(
        &body_path,
        &vg::Paint::linear_gradient_stops(
            b.x,
            b.y,
            b.x,
            b.y + b.h,
            [
                (0.0, rgb(mix(p.top, [255, 255, 255], 0.05))),
                (0.45, rgb(p.top)),
                (1.0, rgb(p.bottom)),
            ],
        ),
    );
    face_speckle(canvas, b, 10);

    // Brushed aluminium control panel.
    let panel = BoundingBox {
        x: b.x + 8.0,
        y: b.y + 7.0,
        w: b.w - 16.0,
        h: 40.0,
    };
    let mut panel_path = vg::Path::new();
    panel_path.rounded_rect(panel.x, panel.y, panel.w, panel.h, 1.5);
    canvas.fill_path(
        &panel_path,
        &vg::Paint::linear_gradient_stops(
            panel.x,
            panel.y,
            panel.x,
            panel.y + panel.h,
            [
                (0.0, vg::Color::rgb(222, 223, 219)),
                (0.42, vg::Color::rgb(190, 191, 187)),
                (0.62, vg::Color::rgb(210, 211, 207)),
                (1.0, vg::Color::rgb(160, 161, 157)),
            ],
        ),
    );
    let mut grain = vg::Path::new();
    let mut gx = panel.x + 1.5;
    while gx < panel.x + panel.w - 1.5 {
        grain.move_to(gx, panel.y + 1.0);
        grain.line_to(gx, panel.y + panel.h - 1.0);
        gx += 1.0;
    }
    let mut gp = vg::Paint::color(vg::Color::rgba(255, 255, 255, 22));
    gp.set_line_width(0.3);
    canvas.stroke_path(&grain, &gp);
    let mut panel_rim = vg::Paint::color(vg::Color::rgba(18, 18, 18, 160));
    panel_rim.set_line_width(0.5);
    canvas.stroke_path(&panel_path, &panel_rim);

    for (sx, sy) in [
        (panel.x + 2.5, panel.y + 2.5),
        (panel.x + panel.w - 2.5, panel.y + 2.5),
        (panel.x + 2.5, panel.y + panel.h - 2.5),
        (panel.x + panel.w - 2.5, panel.y + panel.h - 2.5),
    ] {
        draw_phillips_screw(canvas, sx, sy, 1.1);
    }

    let mut strip = vg::Path::new();
    strip.rect(b.x + 8.0, panel.y + panel.h, b.w - 16.0, 1.4);
    canvas.fill_path(&strip, &vg::Paint::color(vg::Color::rgba(0, 0, 0, 90)));

    bevel_stroke(canvas, b, radius);
}

/// MXR Hammond-style compact box: flat powder-coated face with softly rounded corners.
/// Design space: 64 x 114 mm.
fn draw_plate_mxr(canvas: &mut Canvas, b: BoundingBox, p: &Palette) {
    let radius = 5.5;
    enclosure_shadow(canvas, b, radius);

    let mut body_path = vg::Path::new();
    body_path.rounded_rect(b.x, b.y, b.w, b.h, radius);
    canvas.fill_path(
        &body_path,
        &vg::Paint::linear_gradient_stops(
            b.x,
            b.y,
            b.x,
            b.y + b.h,
            [
                (0.0, rgb(mix(p.top, [255, 255, 255], 0.05))),
                (0.5, rgb(p.top)),
                (1.0, rgb(p.bottom)),
            ],
        ),
    );
    face_speckle(canvas, b, 18);
    bevel_stroke(canvas, b, radius);
}

/// Boutique studio cabinet simulator: matte gunmetal box, woven speaker grill cloth band,
/// warm brass piping and four corner screws. Design space: 94 x 120 mm.
fn draw_plate_cab(canvas: &mut Canvas, b: BoundingBox, p: &Palette) {
    let radius = 5.0;
    enclosure_shadow(canvas, b, radius);

    let mut body_path = vg::Path::new();
    body_path.rounded_rect(b.x, b.y, b.w, b.h, radius);
    canvas.fill_path(
        &body_path,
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
    face_speckle(canvas, b, 16);

    // Woven vintage speaker grill cloth band across the bottom lip.
    let grill_y = b.y + b.h - 8.0;
    let grill_h = 6.0;
    let mut grill = vg::Path::new();
    grill.rounded_rect_varying(b.x + 4.0, grill_y, b.w - 8.0, grill_h, 1.0, 1.0, 3.0, 3.0);
    canvas.fill_path(&grill, &vg::Paint::color(vg::Color::rgb(16, 17, 21)));

    canvas.save();
    canvas.scissor(b.x + 4.0, grill_y, b.w - 8.0, grill_h);
    let mut weave = vg::Path::new();
    let mut x = b.x + 4.5;
    while x < b.x + b.w - 4.5 {
        weave.move_to(x, grill_y);
        weave.line_to(x, grill_y + grill_h);
        x += 1.1;
    }
    let mut wp = vg::Paint::color(vg::Color::rgba(216, 184, 122, 46));
    wp.set_line_width(0.35);
    canvas.stroke_path(&weave, &wp);
    canvas.restore();

    // Warm brass amp piping pinstripe above grill cloth.
    let mut brass = vg::Path::new();
    brass.move_to(b.x + 4.0, grill_y - 0.7);
    brass.line_to(b.x + b.w - 4.0, grill_y - 0.7);
    let mut bp = vg::Paint::color(vg::Color::rgba(238, 190, 92, 195));
    bp.set_line_width(0.5);
    canvas.stroke_path(&brass, &bp);

    for (sx, sy) in [
        (b.x + 3.0, b.y + 3.0),
        (b.x + b.w - 3.0, b.y + 3.0),
        (b.x + 3.0, b.y + b.h - 3.0),
        (b.x + b.w - 3.0, b.y + b.h - 3.0),
    ] {
        draw_phillips_screw(canvas, sx, sy, 1.1);
    }

    draw_dc_jack(canvas, b.x + b.w * 0.5, b.y + 1.6, 2.2);
    bevel_stroke(canvas, b, radius);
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
