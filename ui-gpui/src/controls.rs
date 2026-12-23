//! Custom GPU-drawn audio studio controls:
//! - Rotary dial knobs with swept arc gauges and indicator needles
//! - Bold, readable 3-zone studio footer meters with scale ticks & peak-hold
//! - Thick vertical mixer fader/meter lanes with machined caps & live inner meter bars

use gpui::{
    Bounds, Hsla, LineCap, LineJoin, PathBuilder, PathStyle, Pixels, StrokeOptions, Window, canvas,
    fill, point, prelude::*, rgba, size,
};

use crate::scale::{dp, px};
use crate::theme::{Palette, ThemeMode};

/// Draws a 270-degree GPU rotary knob (from 135° to 405°), lit between `from`
/// (where it does nothing) and its value.
pub fn render_rotary_knob(
    norm: f32,
    from: f32,
    accent: Hsla,
    palette: Palette,
) -> impl IntoElement {
    let norm = norm.clamp(0.0, 1.0);
    canvas(
        |bounds, _, _| bounds,
        move |bounds, _, window: &mut Window, _| {
            let w = dp(bounds.size.width);
            let h = dp(bounds.size.height);
            let diameter = w.min(h);
            if diameter < 12.0 {
                return;
            }
            let cx = dp(bounds.origin.x) + w * 0.5;
            let cy = dp(bounds.origin.y) + h * 0.5;
            let arc_r = diameter * 0.44;
            // A large knob shows its value in the middle, so its needle is
            // only a mark at the edge.
            let large = diameter >= 130.0;
            let body_r = diameter * if large { 0.355 } else { 0.31 };

            let start_deg = 135.0f32;
            let sweep_deg = 270.0f32;

            let track_color = palette.rail;
            // Strokes grow with the knob, so a large one does not look thin.
            let stroke = px((diameter * 0.055).max(3.2));
            paint_arc(
                window,
                cx,
                cy,
                arc_r,
                start_deg,
                start_deg + sweep_deg,
                stroke,
                track_color,
            );

            let val_deg = start_deg + sweep_deg * norm;
            if from > 0.0 {
                let mid_deg = start_deg + sweep_deg * from;
                let (a0, a1) = if val_deg >= mid_deg {
                    (mid_deg, val_deg)
                } else {
                    (val_deg, mid_deg)
                };
                if (a1 - a0).abs() > 1.0 {
                    paint_arc(window, cx, cy, arc_r, a0, a1, stroke, accent);
                }
            } else if norm > 0.005 {
                paint_arc(window, cx, cy, arc_r, start_deg, val_deg, stroke, accent);
            }

            let dial_bg = palette.dial;
            let light = palette.mode == ThemeMode::Light;
            let dial_rim = palette
                .text_primary
                .opacity(if light { 0.09 } else { 0.04 });
            let rim_r = px(body_r + 1.2);
            window.paint_quad(
                fill(
                    Bounds::new(
                        point(px(cx) - rim_r, px(cy) - rim_r),
                        size(rim_r * 2.0, rim_r * 2.0),
                    ),
                    dial_rim,
                )
                .corner_radii(rim_r),
            );
            let br = px(body_r);
            window.paint_quad(
                fill(
                    Bounds::new(point(px(cx) - br, px(cy) - br), size(br * 2.0, br * 2.0)),
                    dial_bg,
                )
                .corner_radii(br),
            );

            let rad = val_deg.to_radians();
            let inner = body_r * if large { 0.80 } else { 0.25 };
            let outer = body_r * if large { 0.94 } else { 0.84 };
            let mut needle = round_stroke(px(if large { 4.5 } else { 2.4 }));
            needle.move_to(point(
                px(cx + rad.cos() * inner),
                px(cy + rad.sin() * inner),
            ));
            needle.line_to(point(
                px(cx + rad.cos() * outer),
                px(cy + rad.sin() * outer),
            ));
            if let Ok(path) = needle.build() {
                window.paint_path(path, accent);
            }
        },
    )
    .size_full()
}

/// Draws a flat knob: a disk with a line, in a ring of dots that are lit
/// between `from` and its value.
pub fn render_encoder(norm: f32, from: f32, color: Hsla, palette: Palette) -> impl IntoElement {
    const DOTS: i32 = 24;
    let norm = norm.clamp(0.0, 1.0);
    canvas(
        |bounds, _, _| bounds,
        move |bounds, _, window: &mut Window, _| {
            let center = bounds.center();
            let radius = dp(bounds.size.width.min(bounds.size.height)) * 0.5;
            let on_ring = |share: f32, away: f32| {
                let angle = (135.0 + 270.0 * share).to_radians();
                let (x, y) = (angle.cos() * away, angle.sin() * away);
                point(center.x + px(x), center.y + px(y))
            };
            let disk = |at: gpui::Point<Pixels>, r: f32, color: Hsla| {
                let r = px(r);
                let around = Bounds::new(point(at.x - r, at.y - r), size(r * 2.0, r * 2.0));
                fill(around, color).corner_radii(r)
            };
            let half = 0.5 / DOTS as f32;
            for dot in 0..=DOTS {
                let share = dot as f32 / DOTS as f32;
                let lit = share > from.min(norm) - half && share < from.max(norm) + half;
                let ink = if lit { color } else { palette.rail };
                let size = if lit { 1.6 } else { 1.3 };
                window.paint_quad(disk(on_ring(share, radius - 2.0), size, ink));
            }
            let body = radius * 0.74;
            window.paint_quad(disk(center, body, color));
            let mut line = round_stroke(px((radius * 0.09).max(2.0)));
            line.move_to(on_ring(norm, body * 0.35));
            line.line_to(on_ring(norm, body * 0.82));
            if let Ok(path) = line.build() {
                window.paint_path(path, palette.ink_on(color));
            }
        },
    )
    .size_full()
}

/// The thin ring around an effect's icon: how much of the effect is heard.
/// `shown` (0 to 1) grows it out of the icon.
pub fn render_mix_ring(amount: f32, shown: f32, color: Hsla, palette: Palette) -> impl IntoElement {
    canvas(
        |bounds, _, _| bounds,
        move |bounds, _, window: &mut Window, _| {
            let center = bounds.center();
            let (cx, cy) = (dp(center.x), dp(center.y));
            let r = dp(bounds.size.width) * 0.5 - 2.0 - 7.0 * (1.0 - shown);
            paint_arc(
                window,
                cx,
                cy,
                r,
                135.0,
                405.0,
                px(3.0),
                palette.rail.opacity(shown),
            );
            let amount = amount.min(1.0) * shown;
            if amount > 0.004 {
                paint_arc(
                    window,
                    cx,
                    cy,
                    r,
                    135.0,
                    135.0 + 270.0 * amount,
                    px(3.0),
                    color.opacity(shown),
                );
            }
        },
    )
    .size_full()
}

/// A line with round ends.
fn round_stroke(width: Pixels) -> PathBuilder {
    let mut path = PathBuilder::stroke(width);
    path.style = PathStyle::Stroke(StrokeOptions {
        line_width: f32::from(width),
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    });
    path
}

#[allow(clippy::too_many_arguments)]
fn paint_arc(
    window: &mut Window,
    cx: f32,
    cy: f32,
    r: f32,
    start_deg: f32,
    end_deg: f32,
    width: Pixels,
    color: Hsla,
) {
    let steps = (((end_deg - start_deg).abs() / 6.0).ceil() as usize).clamp(4, 64);
    let mut pb = round_stroke(width);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let rad = (start_deg + (end_deg - start_deg) * t).to_radians();
        let pt = point(px(cx + rad.cos() * r), px(cy + rad.sin() * r));
        if i == 0 {
            pb.move_to(pt);
        } else {
            pb.line_to(pt);
        }
    }
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

/// Bold studio horizontal footer meter (`10-12px` tall) with subtle scale ticks,
/// 3-zone color gradient (chartreuse -> amber -> coral), and bright peak-hold bar.
pub fn render_studio_meter(level: f32, peak_hold: f32, palette: Palette) -> impl IntoElement {
    let level = level.clamp(0.0, 1.0);
    let peak_hold = peak_hold.clamp(0.0, 1.0);
    canvas(
        |bounds, _, _| bounds,
        move |bounds, _, window: &mut Window, _| {
            let w = dp(bounds.size.width);
            let h = dp(bounds.size.height);
            if w < 8.0 || h < 4.0 {
                return;
            }
            let r = px(h * 0.45);
            // Deep recessed channel track
            window.paint_quad(fill(bounds, palette.rail).corner_radii(r));

            // Subtle scale ticks at -48, -36, -24, -12, -6 dB
            let tick_bg = palette.text_primary.opacity(0.08);
            for frac in [0.20f32, 0.40, 0.60, 0.80, 0.90] {
                let tx = bounds.origin.x + px(w * frac);
                window.paint_quad(fill(
                    Bounds::new(
                        point(tx, bounds.origin.y + px(2.0)),
                        size(px(1.0), px(h - 4.0)),
                    ),
                    tick_bg,
                ));
            }

            // 3-zone bold active fill
            let zones: [(f32, f32, Hsla); 3] = [
                (0.0, 0.72, palette.accent),
                (0.72, 0.90, palette.amber),
                (0.90, 1.0, palette.red),
            ];
            // The loudest zone lies underneath, so each one grows out of the last.
            for (z0, z1, col) in zones.into_iter().rev() {
                if level <= z0 || level < 0.004 {
                    continue;
                }
                let end = bounds.size.width * level.min(z1);
                window.paint_quad(
                    fill(
                        Bounds::new(bounds.origin, size(end, bounds.size.height)),
                        col,
                    )
                    .corner_radii(r.min(end * 0.5)),
                );
            }

            // Crisp 3.5px peak-hold marker
            if peak_hold > 0.015 {
                let tick_x = bounds.origin.x + px((w * peak_hold).min(w - 3.5));
                let tick_color: Hsla = if peak_hold > 0.90 {
                    palette.red
                } else if peak_hold > 0.72 {
                    palette.amber
                } else {
                    palette.accent
                };
                window.paint_quad(
                    fill(
                        Bounds::new(
                            point(tick_x, bounds.origin.y),
                            size(px(3.5), bounds.size.height),
                        ),
                        tick_color,
                    )
                    .corner_radii(px(1.5)),
                );
            }
        },
    )
    .size_full()
}

/// Bold vertical mixer fader + live volume meter rail (`12px` wide channel + `32px` tactile cap).
/// `level` is the fader position (`0.0..=1.0`), `signal` is live post-fader meter activity (`0.0..=1.0`).
pub fn render_vertical_fader(
    level: f32,
    from: f32,
    signal: f32,
    color: Hsla,
    palette: Palette,
    on_bounds: impl Fn(Bounds<Pixels>) + 'static,
) -> impl IntoElement {
    let level = level.clamp(0.0, 1.0);
    let signal = signal.clamp(0.0, 1.0);
    canvas(
        move |bounds, _, _| {
            on_bounds(bounds);
            bounds
        },
        move |bounds, _, window: &mut Window, _| {
            let w = dp(bounds.size.width);
            let h = dp(bounds.size.height);
            if w < 14.0 || h < 28.0 {
                return;
            }
            let cx = dp(bounds.origin.x) + w * 0.5;
            let top = dp(bounds.origin.y) + 9.0;
            let bottom = dp(bounds.origin.y) + h - 9.0;
            let rail_h = (bottom - top).max(1.0);
            let thumb_y = bottom - rail_h * level;

            // Thick 12px rounded channel well
            let rail_w = 12.0f32;
            let rail_x = cx - rail_w * 0.5;
            window.paint_quad(
                fill(
                    Bounds::new(point(px(rail_x), px(top)), size(px(rail_w), px(rail_h))),
                    palette.rail,
                )
                .corner_radii(px(6.0)),
            );

            // Subtle scale ticks inside the channel at 25%, 50%, 75%
            let tick = palette.text_primary.opacity(0.08);
            for frac in [0.25f32, 0.50, 0.75] {
                let ty = bottom - rail_h * frac;
                window.paint_quad(fill(
                    Bounds::new(
                        point(px(rail_x + 2.0), px(ty)),
                        size(px(rail_w - 4.0), px(1.0)),
                    ),
                    tick,
                ));
            }

            // Soft tinted fader-level fill up to the thumb
            let start_y = bottom - rail_h * from;
            if (level - from).abs() > 0.005 {
                let fill_h = (start_y - thumb_y).abs().max(2.0);
                let mut soft = color;
                soft.a = if palette.mode == ThemeMode::Light {
                    0.34
                } else {
                    0.30
                };
                window.paint_quad(
                    fill(
                        Bounds::new(
                            point(px(rail_x), px(thumb_y.min(start_y))),
                            size(px(rail_w), px(fill_h)),
                        ),
                        soft,
                    )
                    .corner_radii(px(6.0)),
                );
            }

            // Bright live inner signal meter bar inside the thick rail
            let active_sig = signal.min(level);
            if active_sig > 0.01 {
                let sig_h = (rail_h * active_sig).max(4.0);
                let sig_y = bottom - sig_h;
                let inset = 2.0f32;
                window.paint_quad(
                    fill(
                        Bounds::new(
                            point(px(rail_x + inset), px(sig_y)),
                            size(px(rail_w - inset * 2.0), px(sig_h)),
                        ),
                        color,
                    )
                    .corner_radii(px(4.0)),
                );
            }

            // Wide machined fader cap + glowing center indicator
            let cap_w = 32.0f32;
            let cap_h = 15.0f32;
            let cap_bg = palette.cap;
            let cap_shadow: Hsla = rgba(0x00000055).into();
            window.paint_quad(
                fill(
                    Bounds::new(
                        point(px(cx - cap_w * 0.5), px(thumb_y - cap_h * 0.5 + 2.0)),
                        size(px(cap_w), px(cap_h)),
                    ),
                    cap_shadow,
                )
                .corner_radii(px(5.0)),
            );
            window.paint_quad(
                fill(
                    Bounds::new(
                        point(px(cx - cap_w * 0.5), px(thumb_y - cap_h * 0.5)),
                        size(px(cap_w), px(cap_h)),
                    ),
                    cap_bg,
                )
                .corner_radii(px(5.0)),
            );
            window.paint_quad(
                fill(
                    Bounds::new(
                        point(px(cx - (cap_w - 10.0) * 0.5), px(thumb_y - 1.25)),
                        size(px(cap_w - 10.0), px(2.5)),
                    ),
                    color,
                )
                .corner_radii(px(1.25)),
            );
        },
    )
    .size_full()
}

/// Thick vertical master stereo meter bar (`16px` wide) for the Mixer MASTER strip.
pub fn render_master_meter(
    level: f32,
    peak_hold: f32,
    color: Hsla,
    palette: Palette,
) -> impl IntoElement {
    let level = level.clamp(0.0, 1.0);
    let peak_hold = peak_hold.clamp(0.0, 1.0);
    canvas(
        |bounds, _, _| bounds,
        move |bounds, _, window: &mut Window, _| {
            let w = dp(bounds.size.width);
            let h = dp(bounds.size.height);
            if w < 6.0 || h < 16.0 {
                return;
            }
            let r = px(w * 0.42);
            window.paint_quad(fill(bounds, palette.rail).corner_radii(r));

            let bottom = dp(bounds.origin.y) + h;
            if level > 0.008 {
                let fh = (h * level).max(3.0);
                window.paint_quad(
                    fill(
                        Bounds::new(
                            point(bounds.origin.x, px(bottom - fh)),
                            size(bounds.size.width, px(fh)),
                        ),
                        color,
                    )
                    .corner_radii(r),
                );
            }
            if peak_hold > 0.015 {
                let py = (bottom - h * peak_hold).max(dp(bounds.origin.y));
                window.paint_quad(
                    fill(
                        Bounds::new(
                            point(bounds.origin.x, px(py)),
                            size(bounds.size.width, px(3.5)),
                        ),
                        color,
                    )
                    .corner_radii(px(1.5)),
                );
            }
        },
    )
    .size_full()
}

/// Converts a linear peak `0.0..=1.0` to perceptual meter position: 0 is -60 dB, 1 is 0 dB and
/// louder goes on above it.
pub fn peak_to_meter(peak: f32) -> f32 {
    if peak <= 1e-4 {
        return 0.0;
    }
    let db = 20.0 * peak.log10();
    ((db + 60.0) / 60.0).clamp(0.0, 1.4)
}

/// How far a slider's thumb centre stays from each end.
pub const SLIDER_INSET: f32 = 9.0;

/// A horizontal slider: rail, fill (between `from` and the value) and thumb.
pub fn render_slider(norm: f32, from: f32, color: Hsla, palette: Palette) -> impl IntoElement {
    let norm = norm.clamp(0.0, 1.0);
    canvas(
        |_, _, _| (),
        move |bounds, _, window: &mut Window, _| {
            let left = dp(bounds.origin.x) + SLIDER_INSET;
            let run = (dp(bounds.size.width) - 2.0 * SLIDER_INSET).max(1.0);
            let middle = dp(bounds.origin.y) + dp(bounds.size.height) * 0.5;
            let mut bar = |from: f32, to: f32, height: f32, color: Hsla| {
                window.paint_quad(
                    fill(
                        Bounds::new(
                            point(px(from), px(middle - height * 0.5)),
                            size(px((to - from).max(0.0)), px(height)),
                        ),
                        color,
                    )
                    .corner_radii(px(height * 0.5)),
                );
            };
            let thumb = left + run * norm;
            let start = left + run * from;
            bar(left, left + run, 6.0, palette.rail);
            bar(start.min(thumb), start.max(thumb), 6.0, color);
            bar(thumb - 8.0, thumb + 8.0, 16.0, color);
            bar(thumb - 3.0, thumb + 3.0, 6.0, palette.on_accent);
        },
    )
    .size_full()
}

/// A bar that grows from the right: how much an effect turns the sound down.
pub fn render_reduction(amount: f32, palette: Palette) -> impl IntoElement {
    let amount = amount.clamp(0.0, 1.0);
    canvas(
        |_, _, _| (),
        move |bounds, _, window: &mut Window, _| {
            let radius = bounds.size.height * 0.5;
            window.paint_quad(fill(bounds, palette.rail).corner_radii(radius));
            if amount > 0.004 {
                let width = bounds.size.width * amount;
                let origin = point(bounds.origin.x + bounds.size.width - width, bounds.origin.y);
                window.paint_quad(
                    fill(
                        Bounds::new(origin, size(width, bounds.size.height)),
                        palette.amber,
                    )
                    .corner_radii(radius.min(width * 0.5)),
                );
            }
        },
    )
    .size_full()
}

/// A level bar that moves like a needle: it swells with the sound and sinks
/// slowly, so quick changes in the signal never make it flicker.
#[derive(Debug, Clone, Copy, Default)]
pub struct Meter {
    pub level: f32,
    pub hold: f32,
    /// The loudest moment lately, renewed a few times a second to be readable.
    shown: f32,
    envelope: f32,
    held_for: f32,
    falling: f32,
    top: f32,
    top_for: f32,
    shown_for: f32,
}

impl Meter {
    /// Moves toward `target` (a meter position) after `dt` seconds.
    pub fn advance(&mut self, target: f32, dt: f32) {
        let toward = |time: f32| 1.0 - (-dt / time).exp();
        if target > self.envelope {
            self.envelope = target;
        } else {
            self.envelope += (target - self.envelope) * toward(0.38);
        }
        self.level += (self.envelope - self.level)
            * toward(if self.envelope > self.level {
                0.07
            } else {
                0.10
            });
        if self.level < 0.002 && target <= 0.0 {
            self.level = 0.0;
        }

        if self.level >= self.hold {
            self.hold = self.level;
            (self.held_for, self.falling) = (0.0, 0.0);
        } else {
            self.held_for += dt;
            if self.held_for > 1.2 {
                self.falling += dt * 0.9;
                self.hold = (self.hold - self.falling * dt).max(self.level);
            }
        }

        self.top_for += dt;
        if target >= self.top || self.top_for > 1.0 {
            (self.top, self.top_for) = (self.envelope, 0.0);
        }
        self.shown_for += dt;
        if self.shown_for > 0.3 {
            (self.shown, self.shown_for) = (self.top, 0.0);
        }
    }

    pub fn is_resting(&self) -> bool {
        self.hold <= 0.0
    }

    /// The level to print in dB, or `None` when there is no sound.
    pub fn db(&self) -> Option<f32> {
        (self.shown > 0.01).then_some(self.shown * 60.0 - 60.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meters_swell_and_sink_smoothly() {
        let mut meter = Meter::default();
        for _ in 0..15 {
            meter.advance(1.0, 0.016);
        }
        assert!(meter.level > 0.9);
        for _ in 0..15 {
            meter.advance(0.0, 0.016);
        }
        assert!(meter.level > 0.4 && meter.hold > 0.9);
        for _ in 0..300 {
            meter.advance(0.0, 0.016);
        }
        assert!(meter.is_resting() && meter.db().is_none());
    }

    #[test]
    fn meters_stay_calm_when_the_signal_jumps() {
        let mut meter = Meter::default();
        let (mut last, mut largest, mut numbers) = (0.0, 0.0f32, 0);
        let mut db = None;
        for frame in 0..600 {
            // A new peak every 40 ms, far louder and softer by turns.
            meter.advance(if frame / 3 % 2 == 0 { 0.85 } else { 0.35 }, 0.016);
            if frame > 60 {
                largest = largest.max((meter.level - last).abs());
                numbers += usize::from(meter.db() != db);
            }
            (last, db) = (meter.level, meter.db());
        }
        assert!(largest < 0.02, "moved {largest} in one frame");
        assert!(numbers <= 1, "the number changed {numbers} times");
    }
}
