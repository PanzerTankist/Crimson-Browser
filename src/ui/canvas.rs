use crate::ui::theme::{Rgba, ACCENT_BRIGHT, ACCENT_CRIMSON, ACCENT_DEEP, ACCENT_GLOW};
use std::f32::consts::PI;
use windows::Win32::Graphics::Gdi::{
    SetDIBitsToDevice, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC,
};

pub struct PixelCanvas {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u32>, // 0xAARRGGBB (BGRA in little-endian memory)
}

impl PixelCanvas {
    pub fn new(width: i32, height: i32) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        Self {
            width: w,
            height: h,
            pixels: vec![0xFF0E080C; (w * h) as usize],
        }
    }

    #[inline]
    pub fn blend_pixel(&mut self, x: i32, y: i32, color: Rgba, coverage: f32) {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return;
        }
        let a = (color.a as f32 / 255.0) * coverage.clamp(0.0, 1.0);
        if a <= 0.002 {
            return;
        }
        let idx = (y * self.width + x) as usize;
        if a >= 0.998 {
            self.pixels[idx] = color.with_alpha(255).to_bgra_u32();
            return;
        }
        let dst = self.pixels[idx];
        let db = (dst & 0xFF) as f32;
        let dg = ((dst >> 8) & 0xFF) as f32;
        let dr = ((dst >> 16) & 0xFF) as f32;

        let inv = 1.0 - a;
        let rb = (color.b as f32 * a + db * inv).clamp(0.0, 255.0) as u32;
        let rg = (color.g as f32 * a + dg * inv).clamp(0.0, 255.0) as u32;
        let rr = (color.r as f32 * a + dr * inv).clamp(0.0, 255.0) as u32;
        self.pixels[idx] = rb | (rg << 8) | (rr << 16) | 0xFF00_0000;
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Rgba) {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width);
        let y1 = (y + h).min(self.height);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        if color.a == 255 {
            let val = color.to_bgra_u32();
            for py in y0..y1 {
                let row = (py * self.width) as usize;
                self.pixels[row + x0 as usize..row + x1 as usize].fill(val);
            }
        } else {
            for py in y0..y1 {
                for px in x0..x1 {
                    self.blend_pixel(px, py, color, 1.0);
                }
            }
        }
    }

    pub fn fill_vgrad(&mut self, x: i32, y: i32, w: i32, h: i32, top: Rgba, bot: Rgba) {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width);
        let y1 = (y + h).min(self.height);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let denom = (h - 1).max(1) as f32;
        for py in y0..y1 {
            let t = ((py - y) as f32 / denom).clamp(0.0, 1.0);
            let c = lerp_rgba(top, bot, t);
            let val = c.to_bgra_u32();
            let row = (py * self.width) as usize;
            if c.a == 255 {
                self.pixels[row + x0 as usize..row + x1 as usize].fill(val);
            } else {
                for px in x0..x1 {
                    self.blend_pixel(px, py, c, 1.0);
                }
            }
        }
    }

    pub fn fill_radial_glow(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, color: Rgba) {
        let x0 = ((cx - rx).floor() as i32).max(0);
        let y0 = ((cy - ry).floor() as i32).max(0);
        let x1 = ((cx + rx).ceil() as i32).min(self.width);
        let y1 = ((cy + ry).ceil() as i32).min(self.height);
        for py in y0..y1 {
            let dy = (py as f32 + 0.5 - cy) / ry.max(1.0);
            let dy2 = dy * dy;
            if dy2 >= 1.0 {
                continue;
            }
            for px in x0..x1 {
                let dx = (px as f32 + 0.5 - cx) / rx.max(1.0);
                let d2 = dx * dx + dy2;
                if d2 < 1.0 {
                    let falloff = (1.0 - d2.sqrt()).powi(2);
                    self.blend_pixel(px, py, color, falloff);
                }
            }
        }
    }

    /// Anti-aliased SDF rounded rectangle with optional vertical gradient fill & crisp border.
    pub fn draw_rounded_rect_grad(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        fill_top: Rgba,
        fill_bot: Rgba,
        border: Option<(Rgba, f32)>,
    ) {
        let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let hx = w * 0.5 - r;
        let hy = h * 0.5 - r;

        let x0 = ((x - 2.0).floor() as i32).max(0);
        let y0 = ((y - 2.0).floor() as i32).max(0);
        let x1 = ((x + w + 2.0).ceil() as i32).min(self.width);
        let y1 = ((y + h + 2.0).ceil() as i32).min(self.height);

        for py in y0..y1 {
            let fy = py as f32 + 0.5;
            let t = ((fy - y) / h.max(1.0)).clamp(0.0, 1.0);
            let fill = lerp_rgba(fill_top, fill_bot, t);
            let qy = (fy - cy).abs() - hy;
            for px in x0..x1 {
                let fx = px as f32 + 0.5;
                let qx = (fx - cx).abs() - hx;
                let sd = (qx.max(0.0).hypot(qy.max(0.0))) + qx.max(qy).min(0.0) - r;

                let fill_cov = (0.5 - sd).clamp(0.0, 1.0);
                if fill_cov > 0.0 && fill.a > 0 {
                    self.blend_pixel(px, py, fill, fill_cov);
                }
                if let Some((bcol, bw)) = border {
                    if bcol.a > 0 {
                        let inner_cov = (0.5 - (sd + bw)).clamp(0.0, 1.0);
                        let ring_cov = (fill_cov - inner_cov).clamp(0.0, 1.0);
                        if ring_cov > 0.0 {
                            self.blend_pixel(px, py, bcol, ring_cov);
                        }
                    }
                }
            }
        }
    }

    pub fn draw_rounded_rect(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        fill: Rgba,
        border: Option<(Rgba, f32)>,
    ) {
        self.draw_rounded_rect_grad(x, y, w, h, radius, fill, fill, border);
    }

    /// Soft outer crimson glow around a rounded rectangle (e.g. focused Omnibox).
    pub fn draw_rounded_glow(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        spread: f32,
        color: Rgba,
    ) {
        let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let hx = w * 0.5 - r;
        let hy = h * 0.5 - r;

        let x0 = ((x - spread - 1.0).floor() as i32).max(0);
        let y0 = ((y - spread - 1.0).floor() as i32).max(0);
        let x1 = ((x + w + spread + 1.0).ceil() as i32).min(self.width);
        let y1 = ((y + h + spread + 1.0).ceil() as i32).min(self.height);

        for py in y0..y1 {
            let fy = py as f32 + 0.5;
            let qy = (fy - cy).abs() - hy;
            for px in x0..x1 {
                let fx = px as f32 + 0.5;
                let qx = (fx - cx).abs() - hx;
                let sd = (qx.max(0.0).hypot(qy.max(0.0))) + qx.max(qy).min(0.0) - r;
                if sd > -0.5 && sd < spread {
                    let norm = (sd.max(0.0) / spread.max(0.5)).clamp(0.0, 1.0);
                    let falloff = (1.0 - norm).powi(2);
                    self.blend_pixel(px, py, color, falloff);
                }
            }
        }
    }

    pub fn draw_circle_aa(&mut self, cx: f32, cy: f32, radius: f32, color: Rgba) {
        let x0 = ((cx - radius - 1.5).floor() as i32).max(0);
        let y0 = ((cy - radius - 1.5).floor() as i32).max(0);
        let x1 = ((cx + radius + 1.5).ceil() as i32).min(self.width);
        let y1 = ((cy + radius + 1.5).ceil() as i32).min(self.height);
        for py in y0..y1 {
            let dy = py as f32 + 0.5 - cy;
            for px in x0..x1 {
                let dx = px as f32 + 0.5 - cx;
                let sd = dx.hypot(dy) - radius;
                let cov = (0.5 - sd).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, color, cov);
                }
            }
        }
    }

    pub fn draw_circle_ring_aa(&mut self, cx: f32, cy: f32, radius: f32, thickness: f32, color: Rgba) {
        let half = thickness * 0.5;
        let bound = radius + half + 1.5;
        let x0 = ((cx - bound).floor() as i32).max(0);
        let y0 = ((cy - bound).floor() as i32).max(0);
        let x1 = ((cx + bound).ceil() as i32).min(self.width);
        let y1 = ((cy + bound).ceil() as i32).min(self.height);
        for py in y0..y1 {
            let dy = py as f32 + 0.5 - cy;
            for px in x0..x1 {
                let dx = px as f32 + 0.5 - cx;
                let sd = (dx.hypot(dy) - radius).abs() - half;
                let cov = (0.5 - sd).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, color, cov);
                }
            }
        }
    }

    pub fn draw_line_aa(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, thickness: f32, color: Rgba) {
        let half = thickness * 0.5;
        let min_x = ((x0.min(x1) - half - 1.5).floor() as i32).max(0);
        let max_x = ((x0.max(x1) + half + 1.5).ceil() as i32).min(self.width);
        let min_y = ((y0.min(y1) - half - 1.5).floor() as i32).max(0);
        let max_y = ((y0.max(y1) + half + 1.5).ceil() as i32).min(self.height);

        let vx = x1 - x0;
        let vy = y1 - y0;
        let len2 = (vx * vx + vy * vy).max(0.0001);

        for py in min_y..max_y {
            let fy = py as f32 + 0.5;
            for px in min_x..max_x {
                let fx = px as f32 + 0.5;
                let t = (((fx - x0) * vx + (fy - y0) * vy) / len2).clamp(0.0, 1.0);
                let dx = fx - (x0 + vx * t);
                let dy = fy - (y0 + vy * t);
                let sd = dx.hypot(dy) - half;
                let cov = (0.5 - sd).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, color, cov);
                }
            }
        }
    }

    pub fn draw_arc_aa(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        start_rad: f32,
        sweep_rad: f32,
        thickness: f32,
        color: Rgba,
    ) {
        let steps = 28;
        for i in 0..steps {
            let a0 = start_rad + sweep_rad * (i as f32 / steps as f32);
            let a1 = start_rad + sweep_rad * ((i + 1) as f32 / steps as f32);
            self.draw_line_aa(
                cx + radius * a0.cos(),
                cy + radius * a0.sin(),
                cx + radius * a1.cos(),
                cy + radius * a1.sin(),
                thickness,
                color,
            );
        }
    }

    pub fn fill_convex_poly_aa(&mut self, pts: &[(f32, f32)], color: Rgba) {
        if pts.len() < 3 {
            return;
        }
        let mut min_x = f32::MAX;
        let mut max_x = f32::MIN;
        let mut min_y = f32::MAX;
        let mut max_y = f32::MIN;
        for &(px, py) in pts {
            min_x = min_x.min(px);
            max_x = max_x.max(px);
            min_y = min_y.min(py);
            max_y = max_y.max(py);
        }
        let x0 = ((min_x - 1.5).floor() as i32).max(0);
        let y0 = ((min_y - 1.5).floor() as i32).max(0);
        let x1 = ((max_x + 1.5).ceil() as i32).min(self.width);
        let y1 = ((max_y + 1.5).ceil() as i32).min(self.height);

        // In screen Y-down coords, shoelace (bx-ax)*(by+ay) is NEGATIVE for clockwise winding.
        // Outward normal for CW edge (ex, ey) is (ey, -ex).
        let mut area = 0.0f32;
        for i in 0..pts.len() {
            let (ax, ay) = pts[i];
            let (bx, by) = pts[(i + 1) % pts.len()];
            area += (bx - ax) * (by + ay);
        }
        let sign = if area <= 0.0 { 1.0 } else { -1.0 };

        for py in y0..y1 {
            let fy = py as f32 + 0.5;
            for px in x0..x1 {
                let fx = px as f32 + 0.5;
                let mut max_sd = f32::MIN;
                for i in 0..pts.len() {
                    let (ax, ay) = pts[i];
                    let (bx, by) = pts[(i + 1) % pts.len()];
                    let ex = bx - ax;
                    let ey = by - ay;
                    let len = ex.hypot(ey).max(0.0001);
                    // Outward normal
                    let nx = (ey / len) * sign;
                    let ny = (-ex / len) * sign;
                    let sd = (fx - ax) * nx + (fy - ay) * ny;
                    if sd > max_sd {
                        max_sd = sd;
                    }
                }
                let cov = (0.5 - max_sd).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, color, cov);
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Custom Crisp Vector Icons
    // -----------------------------------------------------------------------

    /// Original Crimson Vortex / Phoenix-Swirl Orb emblem (inspired by kinetic circular browser logos)
    pub fn icon_crimson_gem(&mut self, cx: f32, cy: f32, r: f32) {
        // Ambient crimson aura
        self.fill_radial_glow(cx, cy, r * 1.95, r * 1.95, ACCENT_CRIMSON.with_alpha(68));
        // Deep midnight-indigo celestial core orb
        self.draw_circle_aa(cx, cy, r * 0.66, Rgba::rgb(32, 16, 56));
        self.fill_radial_glow(
            cx - r * 0.16,
            cy - r * 0.18,
            r * 0.52,
            r * 0.52,
            Rgba::new(168, 85, 247, 130),
        );
        // Sweeping outer crimson flame ribbon wrapping 255 deg around the orb
        self.draw_arc_aa(cx, cy, r * 0.86, PI * 0.18, PI * 1.48, (r * 0.34).max(1.8), ACCENT_DEEP);
        self.draw_arc_aa(cx, cy, r * 0.84, PI * 0.08, PI * 1.38, (r * 0.28).max(1.6), ACCENT_CRIMSON);
        // Bright rose-gold inner kinetic crest sweep
        self.draw_arc_aa(cx, cy, r * 0.78, -PI * 0.45, PI * 0.88, (r * 0.22).max(1.3), ACCENT_BRIGHT);
        self.draw_arc_aa(cx, cy, r * 0.72, -PI * 0.32, PI * 0.48, (r * 0.15).max(1.0), Rgba::rgb(254, 205, 211));
    }

    /// Silky 60 FPS rotating crimson comet spinner
    pub fn icon_spinner(&mut self, cx: f32, cy: f32, r: f32, angle: f32) {
        let t = (r * 0.28).max(1.5);
        // Subtle background track
        self.draw_circle_ring_aa(cx, cy, r, t * 0.8, Rgba::new(255, 200, 220, 26));
        // Gradient comet arc (12 segments from faint tail to bright rose tip)
        let segs = 12;
        let sweep = PI * 1.35;
        for i in 0..segs {
            let f0 = i as f32 / segs as f32;
            let f1 = (i + 1) as f32 / segs as f32;
            let a0 = angle + sweep * f0;
            let a1 = angle + sweep * f1;
            let col = lerp_rgba(ACCENT_DEEP.with_alpha(30), ACCENT_GLOW.with_alpha(255), f1 * f1);
            self.draw_line_aa(
                cx + r * a0.cos(),
                cy + r * a0.sin(),
                cx + r * a1.cos(),
                cy + r * a1.sin(),
                t,
                col,
            );
        }
    }

    /// Luminous crimson loading bar with traveling rose shimmer highlight
    pub fn draw_shimmer_progress(
        &mut self,
        x: i32,
        y: i32,
        total_w: i32,
        h: i32,
        progress: f32,
        shimmer_phase: f32,
        alpha: f32,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        if a <= 0.01 {
            return;
        }
        let fill_w = ((total_w as f32) * progress.clamp(0.0, 1.0)).round() as i32;
        if fill_w <= 0 {
            return;
        }
        let base_alpha = (235.0 * a) as u8;
        let shimmer_cx = (shimmer_phase.fract()) * (fill_w as f32 + 160.0) - 80.0;
        let x0 = x.max(0);
        let x1 = (x + fill_w).min(self.width);
        let y0 = y.max(0);
        let y1 = (y + h).min(self.height);
        for px in x0..x1 {
            let local_x = (px - x) as f32;
            let dist = ((local_x - shimmer_cx).abs() / 72.0).clamp(0.0, 1.0);
            let boost = (1.0 - dist).powi(2);
            let col = lerp_rgba(
                ACCENT_CRIMSON.with_alpha(base_alpha),
                Rgba::new(255, 210, 224, (255.0 * a) as u8),
                boost * 0.85,
            );
            for py in y0..y1 {
                self.blend_pixel(px, py, col, 1.0);
            }
        }
    }

    pub fn icon_chevron_left(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        let t = (s * 0.16).max(1.3);
        self.draw_line_aa(cx + s * 0.22, cy - s * 0.46, cx - s * 0.24, cy, t, color);
        self.draw_line_aa(cx - s * 0.24, cy, cx + s * 0.22, cy + s * 0.46, t, color);
    }

    pub fn icon_chevron_right(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        let t = (s * 0.16).max(1.3);
        self.draw_line_aa(cx - s * 0.22, cy - s * 0.46, cx + s * 0.24, cy, t, color);
        self.draw_line_aa(cx + s * 0.24, cy, cx - s * 0.22, cy + s * 0.46, t, color);
    }

    pub fn icon_reload(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        let r = s * 0.44;
        let t = (s * 0.14).max(1.25);
        // Clean open circle from +35 deg sweeping 290 deg clockwise to -35 deg (top-right)
        let end_a = -PI * 0.22;
        self.draw_arc_aa(cx, cy, r, PI * 0.18, PI * 1.60, t, color);
        // Crisp Lucide-style arrowhead pointing clockwise-downward at end_a
        let ax = cx + r * end_a.cos();
        let ay = cy + r * end_a.sin();
        self.draw_line_aa(ax, ay, ax - s * 0.30, ay - s * 0.02, t, color);
        self.draw_line_aa(ax, ay, ax + s * 0.01, ay - s * 0.30, t, color);
    }

    pub fn icon_plus(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        let t = (s * 0.15).max(1.3);
        self.draw_line_aa(cx - s * 0.44, cy, cx + s * 0.44, cy, t, color);
        self.draw_line_aa(cx, cy - s * 0.44, cx, cy + s * 0.44, t, color);
    }

    pub fn icon_close(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        let t = (s * 0.15).max(1.25);
        let d = s * 0.38;
        self.draw_line_aa(cx - d, cy - d, cx + d, cy + d, t, color);
        self.draw_line_aa(cx + d, cy - d, cx - d, cy + d, t, color);
    }

    pub fn icon_search(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        let t = (s * 0.15).max(1.3);
        let r = s * 0.33;
        let ox = cx - s * 0.10;
        let oy = cy - s * 0.10;
        self.draw_circle_ring_aa(ox, oy, r, t, color);
        self.draw_line_aa(
            ox + r * 0.72,
            oy + r * 0.72,
            cx + s * 0.44,
            cy + s * 0.44,
            t * 1.1,
            color,
        );
    }

    pub fn icon_lock(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        let t = (s * 0.14).max(1.2);
        // Shackle
        self.draw_arc_aa(cx, cy - s * 0.16, s * 0.24, PI, PI, t, color);
        // Body
        self.draw_rounded_rect(
            cx - s * 0.36,
            cy - s * 0.10,
            s * 0.72,
            s * 0.56,
            s * 0.14,
            color.with_alpha(45),
            Some((color, t)),
        );
    }

    pub fn icon_bookmark(&mut self, cx: f32, cy: f32, s: f32, filled: bool, color: Rgba) {
        let t = (s * 0.14).max(1.25);
        let w = s * 0.64;
        let h = s * 0.84;
        let x0 = cx - w * 0.5;
        let x1 = cx + w * 0.5;
        let y0 = cy - h * 0.5;
        let y1 = cy + h * 0.5;
        let notch = cy + h * 0.22;

        if filled {
            let left_tri = [(x0, y0), (cx, y0), (cx, notch), (x0, y1)];
            let right_tri = [(cx, y0), (x1, y0), (x1, y1), (cx, notch)];
            self.fill_convex_poly_aa(&left_tri, color);
            self.fill_convex_poly_aa(&right_tri, color);
        } else {
            self.draw_line_aa(x0, y0, x1, y0, t, color);
            self.draw_line_aa(x0, y0, x0, y1, t, color);
            self.draw_line_aa(x1, y0, x1, y1, t, color);
            self.draw_line_aa(x0, y1, cx, notch, t, color);
            self.draw_line_aa(x1, y1, cx, notch, t, color);
        }
    }

    pub fn icon_shield(&mut self, cx: f32, cy: f32, s: f32, enabled: bool, color: Rgba) {
        let t = (s * 0.14).max(1.25);
        let w = s * 0.44;
        let top = cy - s * 0.46;
        let mid = cy + s * 0.06;
        let bot = cy + s * 0.50;
        let pts = [
            (cx, top - s * 0.06),
            (cx + w, top + s * 0.10),
            (cx + w * 0.88, mid),
            (cx, bot),
            (cx - w * 0.88, mid),
            (cx - w, top + s * 0.10),
        ];
        if enabled {
            self.fill_convex_poly_aa(&pts, ACCENT_CRIMSON.with_alpha(180));
            let inner = [
                (cx, top + s * 0.06),
                (cx + w * 0.55, top + s * 0.18),
                (cx, bot - s * 0.16),
                (cx - w * 0.55, top + s * 0.18),
            ];
            self.fill_convex_poly_aa(&inner, ACCENT_GLOW.with_alpha(170));
        }
        for i in 0..pts.len() {
            let (ax, ay) = pts[i];
            let (bx, by) = pts[(i + 1) % pts.len()];
            self.draw_line_aa(ax, ay, bx, by, t, if enabled { ACCENT_BRIGHT } else { color });
        }
    }

    pub fn icon_download(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        let t = (s * 0.14).max(1.25);
        // Vertical arrow
        self.draw_line_aa(cx, cy - s * 0.44, cx, cy + s * 0.18, t, color);
        self.draw_line_aa(cx - s * 0.26, cy - s * 0.06, cx, cy + s * 0.20, t, color);
        self.draw_line_aa(cx + s * 0.26, cy - s * 0.06, cx, cy + s * 0.20, t, color);
        // Bottom tray
        self.draw_line_aa(cx - s * 0.42, cy + s * 0.24, cx - s * 0.42, cy + s * 0.44, t, color);
        self.draw_line_aa(cx - s * 0.42, cy + s * 0.44, cx + s * 0.42, cy + s * 0.44, t, color);
        self.draw_line_aa(cx + s * 0.42, cy + s * 0.24, cx + s * 0.42, cy + s * 0.44, t, color);
    }

    pub fn icon_history(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        let t = (s * 0.14).max(1.25);
        self.draw_circle_ring_aa(cx, cy, s * 0.44, t, color);
        self.draw_line_aa(cx, cy, cx, cy - s * 0.26, t, color);
        self.draw_line_aa(cx, cy, cx + s * 0.22, cy + s * 0.12, t, color);
    }

    pub fn icon_puzzle(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        let t = (s * 0.13).max(1.2);
        // Clean rounded puzzle block + top knob + right knob
        let bx = cx - s * 0.34;
        let by = cy - s * 0.24;
        let bw = s * 0.62;
        let bh = s * 0.62;
        self.draw_rounded_rect(
            bx,
            by,
            bw,
            bh,
            s * 0.13,
            color.with_alpha(38),
            Some((color, t)),
        );
        self.draw_circle_aa(cx - s * 0.03, by - s * 0.06, s * 0.14, color);
        self.draw_circle_aa(bx + bw + s * 0.06, cy + s * 0.07, s * 0.14, color);
    }

    pub fn icon_split_view(&mut self, cx: f32, cy: f32, s: f32, active: bool, color: Rgba) {
        let t = (s * 0.13).max(1.2);
        let w = s * 0.92;
        let h = s * 0.72;
        let x = cx - w * 0.5;
        let y = cy - h * 0.5;
        self.draw_rounded_rect(
            x,
            y,
            w,
            h,
            s * 0.14,
            if active { color.with_alpha(55) } else { color.with_alpha(18) },
            Some((color, t)),
        );
        self.draw_line_aa(cx, y + t * 0.5, cx, y + h - t * 0.5, t, color);
    }

    pub fn icon_camera(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        let t = (s * 0.13).max(1.2);
        let w = s * 0.92;
        let h = s * 0.64;
        let x = cx - w * 0.5;
        let y = cy - h * 0.42;
        // Camera body
        self.draw_rounded_rect(x, y, w, h, s * 0.14, color.with_alpha(24), Some((color, t)));
        // Top viewfinder bump
        self.draw_rounded_rect(
            cx - s * 0.18,
            y - s * 0.14,
            s * 0.36,
            s * 0.16,
            s * 0.06,
            color.with_alpha(45),
            Some((color, t)),
        );
        // Lens ring
        self.draw_circle_ring_aa(cx, y + h * 0.52, s * 0.19, t, color);
    }

    pub fn icon_devtools(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        let t = (s * 0.14).max(1.2);
        // <
        self.draw_line_aa(cx - s * 0.24, cy - s * 0.28, cx - s * 0.48, cy, t, color);
        self.draw_line_aa(cx - s * 0.48, cy, cx - s * 0.24, cy + s * 0.28, t, color);
        // /
        self.draw_line_aa(cx + s * 0.08, cy - s * 0.34, cx - s * 0.08, cy + s * 0.34, t, color);
        // >
        self.draw_line_aa(cx + s * 0.24, cy - s * 0.28, cx + s * 0.48, cy, t, color);
        self.draw_line_aa(cx + s * 0.48, cy, cx + s * 0.24, cy + s * 0.28, t, color);
    }

    pub fn icon_menu(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        let t = (s * 0.14).max(1.25);
        let w = s * 0.44;
        let dy = s * 0.30;
        self.draw_line_aa(cx - w, cy - dy, cx + w, cy - dy, t, color);
        self.draw_line_aa(cx - w, cy, cx + w, cy, t, color);
        self.draw_line_aa(cx - w, cy + dy, cx + w, cy + dy, t, color);
    }

    pub fn icon_win_min(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        let t = (s * 0.12).max(1.1);
        self.draw_line_aa(cx - s * 0.44, cy, cx + s * 0.44, cy, t, color);
    }

    pub fn icon_win_max(&mut self, cx: f32, cy: f32, s: f32, maximized: bool, color: Rgba) {
        let t = (s * 0.12).max(1.1);
        if maximized {
            let d = s * 0.34;
            let o = s * 0.14;
            // Back square
            self.draw_line_aa(cx - d + o, cy - d - o, cx + d + o, cy - d - o, t, color);
            self.draw_line_aa(cx + d + o, cy - d - o, cx + d + o, cy + d - o, t, color);
            // Front square
            self.draw_rounded_rect(
                cx - d - o * 0.4,
                cy - d + o * 0.6,
                d * 2.0,
                d * 2.0,
                1.5,
                Rgba::new(0, 0, 0, 0),
                Some((color, t)),
            );
        } else {
            let d = s * 0.42;
            self.draw_rounded_rect(
                cx - d,
                cy - d,
                d * 2.0,
                d * 2.0,
                1.5,
                Rgba::new(0, 0, 0, 0),
                Some((color, t)),
            );
        }
    }

    pub fn icon_win_close(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        let t = (s * 0.12).max(1.15);
        let d = s * 0.40;
        self.draw_line_aa(cx - d, cy - d, cx + d, cy + d, t, color);
        self.draw_line_aa(cx + d, cy - d, cx - d, cy + d, t, color);
    }

    pub fn icon_speaker(&mut self, cx: f32, cy: f32, s: f32, muted: bool, color: Rgba) {
        let t = (s * 0.14).max(1.2);
        // Compact speaker cone polygon
        let poly = [
            (cx - s * 0.42, cy - s * 0.16),
            (cx - s * 0.16, cy - s * 0.16),
            (cx + s * 0.10, cy - s * 0.40),
            (cx + s * 0.10, cy + s * 0.40),
            (cx - s * 0.16, cy + s * 0.16),
            (cx - s * 0.42, cy + s * 0.16),
        ];
        self.fill_convex_poly_aa(&poly, color);
        if muted {
            self.draw_line_aa(cx + s * 0.20, cy - s * 0.20, cx + s * 0.48, cy + s * 0.20, t, ACCENT_BRIGHT);
            self.draw_line_aa(cx + s * 0.48, cy - s * 0.20, cx + s * 0.20, cy + s * 0.20, t, ACCENT_BRIGHT);
        } else {
            self.draw_arc_aa(cx + s * 0.12, cy, s * 0.24, -0.75, 1.50, t, color);
            self.draw_arc_aa(cx + s * 0.12, cy, s * 0.40, -0.80, 1.60, t * 0.9, color.with_alpha(180));
        }
    }

    pub fn icon_incognito(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        let t = (s * 0.13).max(1.15);
        // Hat crown + brim
        let hat = [
            (cx - s * 0.26, cy - s * 0.42),
            (cx + s * 0.26, cy - s * 0.42),
            (cx + s * 0.34, cy - s * 0.08),
            (cx - s * 0.34, cy - s * 0.08),
        ];
        self.fill_convex_poly_aa(&hat, color);
        self.draw_line_aa(cx - s * 0.48, cy - s * 0.06, cx + s * 0.48, cy - s * 0.06, t * 1.1, color);
        // Twin glasses rings
        self.draw_circle_ring_aa(cx - s * 0.22, cy + s * 0.24, s * 0.16, t, color);
        self.draw_circle_ring_aa(cx + s * 0.22, cy + s * 0.24, s * 0.16, t, color);
        self.draw_line_aa(cx - s * 0.06, cy + s * 0.22, cx + s * 0.06, cy + s * 0.22, t, color);
    }

    pub fn icon_globe(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        let t = (s * 0.12).max(1.1);
        let r = s * 0.42;
        self.draw_circle_ring_aa(cx, cy, r, t, color);
        self.draw_line_aa(cx - r, cy, cx + r, cy, t * 0.85, color);
        self.draw_line_aa(cx, cy - r, cx, cy + r, t * 0.85, color);
    }

    pub fn icon_tab_switch(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        let t = (s * 0.13).max(1.15);
        self.draw_rounded_rect(
            cx - s * 0.42,
            cy - s * 0.32,
            s * 0.84,
            s * 0.64,
            s * 0.14,
            Rgba::new(0, 0, 0, 0),
            Some((color, t)),
        );
        self.draw_line_aa(cx - s * 0.18, cy + s * 0.02, cx + s * 0.22, cy + s * 0.02, t, color);
        self.draw_line_aa(cx + s * 0.06, cy - s * 0.14, cx + s * 0.22, cy + s * 0.02, t, color);
        self.draw_line_aa(cx + s * 0.06, cy + s * 0.18, cx + s * 0.22, cy + s * 0.02, t, color);
    }

    /// Bilinear scaled BGRA8888 (post-multiplied alpha) image blitter for site favicons & logos.
    pub fn draw_bgra_scaled(
        &mut self,
        bgra: &[u8],
        sw: u32,
        sh: u32,
        dst_x: f32,
        dst_y: f32,
        dst_w: f32,
        dst_h: f32,
    ) {
        if sw == 0 || sh == 0 || bgra.len() < (sw as usize) * (sh as usize) * 4 {
            return;
        }
        let x0 = (dst_x.floor() as i32).max(0);
        let y0 = (dst_y.floor() as i32).max(0);
        let x1 = ((dst_x + dst_w).ceil() as i32).min(self.width);
        let y1 = ((dst_y + dst_h).ceil() as i32).min(self.height);
        let swi = sw as i32;
        let shi = sh as i32;

        for py in y0..y1 {
            let v = ((py as f32 + 0.5 - dst_y) / dst_h.max(1.0)) * (shi as f32) - 0.5;
            let sy0 = (v.floor() as i32).clamp(0, shi - 1);
            let sy1 = (sy0 + 1).clamp(0, shi - 1);
            let fy = (v - v.floor()).clamp(0.0, 1.0);
            for px in x0..x1 {
                let u = ((px as f32 + 0.5 - dst_x) / dst_w.max(1.0)) * (swi as f32) - 0.5;
                let sx0 = (u.floor() as i32).clamp(0, swi - 1);
                let sx1 = (sx0 + 1).clamp(0, swi - 1);
                let fx = (u - u.floor()).clamp(0.0, 1.0);

                let sample = |sx: i32, sy: i32| -> [f32; 4] {
                    let i = ((sy as usize) * (swi as usize) + (sx as usize)) * 4;
                    [
                        bgra[i] as f32,
                        bgra[i + 1] as f32,
                        bgra[i + 2] as f32,
                        bgra[i + 3] as f32,
                    ]
                };
                let c00 = sample(sx0, sy0);
                let c10 = sample(sx1, sy0);
                let c01 = sample(sx0, sy1);
                let c11 = sample(sx1, sy1);
                let mut ch = [0.0f32; 4];
                for k in 0..4 {
                    let top = c00[k] + (c10[k] - c00[k]) * fx;
                    let bot = c01[k] + (c11[k] - c01[k]) * fx;
                    ch[k] = top + (bot - top) * fy;
                }
                if ch[3] > 2.0 {
                    self.blend_pixel(
                        px,
                        py,
                        Rgba::new(ch[2] as u8, ch[1] as u8, ch[0] as u8, ch[3] as u8),
                        1.0,
                    );
                }
            }
        }
    }

    pub unsafe fn blit_to_hdc(&self, hdc: HDC, dst_x: i32, dst_y: i32) {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: self.width,
                biHeight: -self.height, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let _ = SetDIBitsToDevice(
            hdc,
            dst_x,
            dst_y,
            self.width as u32,
            self.height as u32,
            0,
            0,
            0,
            self.height as u32,
            self.pixels.as_ptr() as *const _,
            &bmi,
            DIB_RGB_COLORS,
        );
    }
}

#[inline]
pub fn lerp_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let inv = 1.0 - t;
    Rgba {
        r: (a.r as f32 * inv + b.r as f32 * t).clamp(0.0, 255.0) as u8,
        g: (a.g as f32 * inv + b.g as f32 * t).clamp(0.0, 255.0) as u8,
        b: (a.b as f32 * inv + b.b as f32 * t).clamp(0.0, 255.0) as u8,
        a: (a.a as f32 * inv + b.a as f32 * t).clamp(0.0, 255.0) as u8,
    }
}

pub fn decode_crimson_logo_bgra() -> Option<(u32, u32, Vec<u8>)> {
    let bytes: &[u8] = include_bytes!("../../assets/crimson_logo.png");
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let raw = &buf[..info.buffer_size()];
    let mut bgra = Vec::with_capacity((info.width * info.height * 4) as usize);
    match info.color_type {
        png::ColorType::Rgba => {
            for ch in raw.chunks_exact(4) {
                bgra.extend_from_slice(&[ch[2], ch[1], ch[0], ch[3]]);
            }
        }
        png::ColorType::Rgb => {
            for ch in raw.chunks_exact(3) {
                bgra.extend_from_slice(&[ch[2], ch[1], ch[0], 255]);
            }
        }
        _ => return None,
    }
    Some((info.width, info.height, bgra))
}
