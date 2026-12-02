use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::Gdi::{
    StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC, SRCCOPY,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }
    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }
    pub const fn to_colorref(self) -> COLORREF {
        COLORREF((self.r as u32) | ((self.g as u32) << 8) | ((self.b as u32) << 16))
    }
}

pub fn lerp_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    Rgba::new(
        (a.r as f32 + (b.r as f32 - a.r as f32) * t).round() as u8,
        (a.g as f32 + (b.g as f32 - a.g as f32) * t).round() as u8,
        (a.b as f32 + (b.b as f32 - a.b as f32) * t).round() as u8,
        (a.a as f32 + (b.a as f32 - a.a as f32) * t).round() as u8,
    )
}

pub const ACCENT_CRIMSON: Rgba = Rgba::rgb(225, 29, 72);
pub const ACCENT_BRIGHT: Rgba = Rgba::rgb(244, 63, 94);
pub const ACCENT_GLOW: Rgba = Rgba::rgb(251, 113, 133);
pub const ACCENT_DEEP: Rgba = Rgba::rgb(190, 18, 60);
pub const TEXT_PRIMARY: Rgba = Rgba::rgb(250, 242, 246);
pub const TEXT_SEC: Rgba = Rgba::rgb(201, 178, 190);
pub const TEXT_MUTED: Rgba = Rgba::rgb(147, 123, 136);
pub const OK_GREEN: Rgba = Rgba::rgb(52, 211, 153);

pub struct LogoBitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl LogoBitmap {
    pub fn decode_embedded() -> Option<Self> {
        let bytes: &[u8] = include_bytes!("../../assets/crimson_logo.png");
        let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        let mut reader = decoder.read_info().ok()?;
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).ok()?;
        let raw = &buf[..info.buffer_size()];
        let rgba = match info.color_type {
            png::ColorType::Rgba => raw.to_vec(),
            png::ColorType::Rgb => {
                let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
                for ch in raw.chunks_exact(3) {
                    out.extend_from_slice(&[ch[0], ch[1], ch[2], 255]);
                }
                out
            }
            _ => return None,
        };
        Some(Self {
            width: info.width,
            height: info.height,
            rgba,
        })
    }
}

pub struct Star {
    pub x: f32,
    pub y: f32,
    pub r: f32,
    pub phase: f32,
    pub speed: f32,
}

pub fn generate_stars() -> Vec<Star> {
    let mut seed: u32 = 0xC121_504D;
    let mut next_f = || -> f32 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        ((seed >> 8) & 0x00FF_FFFF) as f32 / 16_777_216.0
    };
    (0..110)
        .map(|_| Star {
            x: next_f(),
            y: next_f() * 0.72,
            r: 0.55 + next_f() * 1.15,
            phase: next_f() * std::f32::consts::TAU,
            speed: 0.7 + next_f() * 1.6,
        })
        .collect()
}

pub struct PixelCanvas {
    pub width: i32,
    pub height: i32,
    /// BGRA pixels, top-down
    pub data: Vec<u8>,
}

impl PixelCanvas {
    pub fn new(width: i32, height: i32) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        Self {
            width: w,
            height: h,
            data: vec![0u8; (w as usize) * (h as usize) * 4],
        }
    }

    #[inline]
    pub fn blend_px(&mut self, x: i32, y: i32, c: Rgba, coverage: f32) {
        if x < 0 || y < 0 || x >= self.width || y >= self.height || coverage <= 0.002 {
            return;
        }
        let a = ((c.a as f32) * coverage.clamp(0.0, 1.0)) as u32;
        if a == 0 {
            return;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        if a >= 255 {
            self.data[idx] = c.b;
            self.data[idx + 1] = c.g;
            self.data[idx + 2] = c.r;
            self.data[idx + 3] = 255;
            return;
        }
        let inv = 255 - a;
        self.data[idx] = ((c.b as u32 * a + self.data[idx] as u32 * inv) / 255) as u8;
        self.data[idx + 1] = ((c.g as u32 * a + self.data[idx + 1] as u32 * inv) / 255) as u8;
        self.data[idx + 2] = ((c.r as u32 * a + self.data[idx + 2] as u32 * inv) / 255) as u8;
        self.data[idx + 3] = 255;
    }

    pub fn fill_vgrad(&mut self, top: Rgba, mid: Rgba, bot: Rgba) {
        let h = self.height.max(1);
        let denom = (h - 1).max(1) as f32;
        for y in 0..h {
            let t = y as f32 / denom;
            let c = if t < 0.62 {
                lerp_rgba(top, mid, t / 0.62)
            } else {
                lerp_rgba(mid, bot, (t - 0.62) / 0.38)
            };
            let row_start = (y as usize) * (self.width as usize) * 4;
            for x in 0..(self.width as usize) {
                let i = row_start + x * 4;
                self.data[i] = c.b;
                self.data[i + 1] = c.g;
                self.data[i + 2] = c.r;
                self.data[i + 3] = 255;
            }
        }
    }

    pub fn fill_radial_glow(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, color: Rgba) {
        if rx <= 1.0 || ry <= 1.0 || color.a == 0 {
            return;
        }
        let x0 = ((cx - rx).floor() as i32).max(0);
        let y0 = ((cy - ry).floor() as i32).max(0);
        let x1 = ((cx + rx).ceil() as i32).min(self.width);
        let y1 = ((cy + ry).ceil() as i32).min(self.height);
        for py in y0..y1 {
            let dy = (py as f32 + 0.5 - cy) / ry;
            let dy2 = dy * dy;
            if dy2 >= 1.0 {
                continue;
            }
            for px in x0..x1 {
                let dx = (px as f32 + 0.5 - cx) / rx;
                let d2 = dx * dx + dy2;
                if d2 < 1.0 {
                    let f = 1.0 - d2;
                    let falloff = f * f;
                    self.blend_px(px, py, color, falloff);
                }
            }
        }
    }

    /// Renders the live Crimson Aurora backdrop (stars, aurora glow, parallax obsidian peaks).
    pub fn draw_aurora_backdrop(&mut self, t: f32, stars: &[Star]) {
        self.fill_vgrad(
            Rgba::rgb(7, 4, 11),
            Rgba::rgb(26, 9, 22),
            Rgba::rgb(10, 5, 9),
        );

        let w = self.width as f32;
        let h = self.height as f32;

        // Animated twin aurora glows drifting gently across the upper sky
        let g1x = w * (0.28 + 0.10 * (t * 0.45).sin());
        let g1y = h * (0.18 + 0.04 * (t * 0.65).cos());
        self.fill_radial_glow(g1x, g1y, w * 0.55, h * 0.36, ACCENT_CRIMSON.with_alpha(46));

        let g2x = w * (0.76 + 0.08 * (t * 0.38 + 1.4).cos());
        let g2y = h * (0.30 + 0.05 * (t * 0.52).sin());
        self.fill_radial_glow(g2x, g2y, w * 0.48, h * 0.34, Rgba::new(190, 24, 93, 38));

        // Horizon crimson glow behind obsidian mountain silhouettes
        self.fill_radial_glow(w * 0.5, h * 0.78, w * 0.62, h * 0.28, ACCENT_BRIGHT.with_alpha(38));

        // Twinkling stars
        for s in stars {
            let tw = 0.32 + 0.68 * (t * s.speed + s.phase).sin().mul_add(0.5, 0.5);
            self.draw_circle_aa(
                s.x * w,
                s.y * h,
                s.r,
                Rgba::new(255, 228, 238, (tw * 185.0) as u8),
            );
        }

        // Layered procedural obsidian mountains with delicate crimson rim-light
        self.draw_mountain_ridge(1.3, 0.14, 0.80, Rgba::rgb(32, 12, 24), Rgba::rgb(14, 6, 11), 42);
        self.draw_mountain_ridge(3.7, 0.11, 0.88, Rgba::rgb(20, 8, 15), Rgba::rgb(9, 4, 7), 62);
    }

    fn draw_mountain_ridge(
        &mut self,
        seed: f32,
        amp: f32,
        base: f32,
        top_c: Rgba,
        bot_c: Rgba,
        rim_alpha: u8,
    ) {
        let w = self.width;
        let h = self.height as f32;
        for x in 0..w {
            let u = x as f32 / (w.max(1) as f32);
            let ridge = base
                - (u * 4.4 + seed).sin() * amp * 0.42
                - (u * 9.3 + seed * 1.8).sin() * amp * 0.25
                - (u * 6.1 - seed).cos().abs() * amp * 0.35;
            let ry = ridge * h;
            let y0 = (ry.floor() as i32).max(0);
            // Anti-aliased rim pixel
            let frac = 1.0 - (ry - ry.floor());
            self.blend_px(x, y0, ACCENT_GLOW.with_alpha(rim_alpha), frac);
            self.blend_px(x, y0 + 1, ACCENT_GLOW.with_alpha(rim_alpha / 2), 0.75);
            let span = (self.height - y0).max(1) as f32;
            for y in (y0 + 1)..self.height {
                let t = ((y - y0) as f32 / span).clamp(0.0, 1.0);
                let c = lerp_rgba(top_c, bot_c, t);
                let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
                self.data[idx] = c.b;
                self.data[idx + 1] = c.g;
                self.data[idx + 2] = c.r;
                self.data[idx + 3] = 255;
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
        if w <= 0.5 || h <= 0.5 {
            return;
        }
        let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let hx = w * 0.5 - r;
        let hy = h * 0.5 - r;

        let x0 = ((x - 1.5).floor() as i32).max(0);
        let y0 = ((y - 1.5).floor() as i32).max(0);
        let x1 = ((x + w + 1.5).ceil() as i32).min(self.width);
        let y1 = ((y + h + 1.5).ceil() as i32).min(self.height);

        for py in y0..y1 {
            let dy = (py as f32 + 0.5 - cy).abs() - hy;
            let qy = dy.max(0.0);
            for px in x0..x1 {
                let dx = (px as f32 + 0.5 - cx).abs() - hx;
                let qx = dx.max(0.0);
                let outside = (qx * qx + qy * qy).sqrt();
                let inside = dx.max(dy).min(0.0);
                let sdf = outside + inside - r;

                let fill_cov = (0.5 - sdf).clamp(0.0, 1.0);
                if fill_cov > 0.0 && fill.a > 0 {
                    self.blend_px(px, py, fill, fill_cov);
                }
                if let Some((bc, bw)) = border {
                    if bc.a > 0 {
                        let inner = (sdf + bw + 0.5).clamp(0.0, 1.0);
                        let outer = (0.5 - sdf).clamp(0.0, 1.0);
                        let bcov = inner.min(outer);
                        if bcov > 0.0 {
                            self.blend_px(px, py, bc, bcov);
                        }
                    }
                }
            }
        }
    }

    pub fn draw_rounded_hgrad(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        left_c: Rgba,
        right_c: Rgba,
        border: Option<(Rgba, f32)>,
    ) {
        if w <= 0.5 || h <= 0.5 {
            return;
        }
        let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let hx = w * 0.5 - r;
        let hy = h * 0.5 - r;

        let x0 = ((x - 1.5).floor() as i32).max(0);
        let y0 = ((y - 1.5).floor() as i32).max(0);
        let x1 = ((x + w + 1.5).ceil() as i32).min(self.width);
        let y1 = ((y + h + 1.5).ceil() as i32).min(self.height);

        for py in y0..y1 {
            let dy = (py as f32 + 0.5 - cy).abs() - hy;
            let qy = dy.max(0.0);
            for px in x0..x1 {
                let dx = (px as f32 + 0.5 - cx).abs() - hx;
                let qx = dx.max(0.0);
                let sdf = (qx * qx + qy * qy).sqrt() + dx.max(dy).min(0.0) - r;
                let cov = (0.5 - sdf).clamp(0.0, 1.0);
                if cov > 0.0 {
                    let t = ((px as f32 - x) / w.max(1.0)).clamp(0.0, 1.0);
                    let c = lerp_rgba(left_c, right_c, t);
                    self.blend_px(px, py, c, cov);
                }
                if let Some((bc, bw)) = border {
                    let bcov = (sdf + bw + 0.5).clamp(0.0, 1.0).min((0.5 - sdf).clamp(0.0, 1.0));
                    if bcov > 0.0 {
                        self.blend_px(px, py, bc, bcov);
                    }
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
                let d = (dx * dx + dy * dy).sqrt() - radius;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(px, py, color, cov);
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
        let len2 = vx * vx + vy * vy;

        for py in min_y..max_y {
            let fy = py as f32 + 0.5;
            for px in min_x..max_x {
                let fx = px as f32 + 0.5;
                let dist = if len2 < 1e-5 {
                    ((fx - x0).powi(2) + (fy - y0).powi(2)).sqrt()
                } else {
                    let t = (((fx - x0) * vx + (fy - y0) * vy) / len2).clamp(0.0, 1.0);
                    let cx = x0 + vx * t;
                    let cy = y0 + vy * t;
                    ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt()
                };
                let cov = (half + 0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(px, py, color, cov);
                }
            }
        }
    }

    /// Bilinear scaled RGBA image draw for the Crimson Vortex logo.
    pub fn draw_rgba_scaled(&mut self, img: &LogoBitmap, dst_x: f32, dst_y: f32, dst_w: f32, dst_h: f32) {
        let x0 = (dst_x.floor() as i32).max(0);
        let y0 = (dst_y.floor() as i32).max(0);
        let x1 = ((dst_x + dst_w).ceil() as i32).min(self.width);
        let y1 = ((dst_y + dst_h).ceil() as i32).min(self.height);
        let sw = img.width as i32;
        let sh = img.height as i32;

        for py in y0..y1 {
            let v = ((py as f32 + 0.5 - dst_y) / dst_h.max(1.0)) * (sh as f32) - 0.5;
            let sy0 = (v.floor() as i32).clamp(0, sh - 1);
            let sy1 = (sy0 + 1).clamp(0, sh - 1);
            let fy = (v - v.floor()).clamp(0.0, 1.0);

            for px in x0..x1 {
                let u = ((px as f32 + 0.5 - dst_x) / dst_w.max(1.0)) * (sw as f32) - 0.5;
                let sx0 = (u.floor() as i32).clamp(0, sw - 1);
                let sx1 = (sx0 + 1).clamp(0, sw - 1);
                let fx = (u - u.floor()).clamp(0.0, 1.0);

                let sample = |sx: i32, sy: i32| -> [f32; 4] {
                    let i = ((sy as usize) * (sw as usize) + (sx as usize)) * 4;
                    [
                        img.rgba[i] as f32,
                        img.rgba[i + 1] as f32,
                        img.rgba[i + 2] as f32,
                        img.rgba[i + 3] as f32,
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
                if ch[3] > 1.0 {
                    self.blend_px(
                        px,
                        py,
                        Rgba::new(ch[0] as u8, ch[1] as u8, ch[2] as u8, ch[3] as u8),
                        1.0,
                    );
                }
            }
        }
    }

    pub fn draw_toggle(&mut self, x: f32, y: f32, w: f32, h: f32, anim: f32) {
        let t = anim.clamp(0.0, 1.0);
        let bg = lerp_rgba(Rgba::new(255, 255, 255, 34), ACCENT_CRIMSON, t);
        let brd = lerp_rgba(Rgba::new(255, 200, 218, 40), ACCENT_GLOW.with_alpha(180), t);
        self.draw_rounded_rect(x, y, w, h, h * 0.5, bg, Some((brd, 1.0)));

        let r = h * 0.36;
        let kx = x + h * 0.5 + (w - h) * t;
        let ky = y + h * 0.5;
        self.draw_circle_aa(kx, ky, r + 1.5, Rgba::new(0, 0, 0, 50));
        self.draw_circle_aa(kx, ky, r, Rgba::rgb(255, 250, 252));
    }

    pub fn draw_shimmer_progress(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        progress: f32,
        shimmer: f32,
    ) {
        let r = h * 0.5;
        self.draw_rounded_rect(x, y, w, h, r, Rgba::new(255, 255, 255, 20), None);
        let fw = (w * progress.clamp(0.02, 1.0)).max(h);
        self.draw_rounded_hgrad(x, y, fw, h, r, ACCENT_DEEP, ACCENT_GLOW, None);

        // Moving luminous shimmer highlight
        let sx = x + (fw + 48.0) * shimmer - 24.0;
        let x0 = ((sx - 30.0).floor() as i32).max(x as i32);
        let x1 = ((sx + 30.0).ceil() as i32).min((x + fw) as i32).min(self.width);
        let y0 = (y.floor() as i32).max(0);
        let y1 = ((y + h).ceil() as i32).min(self.height);
        for px in x0..x1 {
            let d = ((px as f32 - sx) / 28.0).abs();
            if d < 1.0 {
                let s = (1.0 - d) * (1.0 - d);
                for py in y0..y1 {
                    self.blend_px(px, py, Rgba::new(255, 240, 246, (s * 140.0) as u8), 1.0);
                }
            }
        }
    }

    pub fn draw_spinner(&mut self, cx: f32, cy: f32, radius: f32, phase: f32) {
        let steps = 28;
        let arc = 4.2f32;
        for i in 0..steps {
            let frac = i as f32 / (steps - 1) as f32;
            let a = phase - (1.0 - frac) * arc;
            let px = cx + a.cos() * radius;
            let py = cy + a.sin() * radius;
            let col = lerp_rgba(ACCENT_CRIMSON, ACCENT_GLOW, frac);
            let alpha = (frac * frac * 245.0) as u8;
            self.draw_circle_aa(px, py, 1.2 + frac * 1.4, col.with_alpha(alpha));
        }
    }

    pub fn icon_close(&mut self, cx: f32, cy: f32, s: f32, c: Rgba) {
        let h = s * 0.42;
        self.draw_line_aa(cx - h, cy - h, cx + h, cy + h, 1.6, c);
        self.draw_line_aa(cx + h, cy - h, cx - h, cy + h, 1.6, c);
    }

    pub fn icon_minimize(&mut self, cx: f32, cy: f32, s: f32, c: Rgba) {
        let h = s * 0.44;
        self.draw_line_aa(cx - h, cy + 1.0, cx + h, cy + 1.0, 1.6, c);
    }

    pub fn icon_check(&mut self, cx: f32, cy: f32, s: f32, c: Rgba) {
        self.draw_line_aa(cx - s * 0.36, cy + s * 0.02, cx - s * 0.08, cy + s * 0.30, 2.4, c);
        self.draw_line_aa(cx - s * 0.08, cy + s * 0.30, cx + s * 0.38, cy - s * 0.28, 2.4, c);
    }

    pub fn icon_desktop(&mut self, cx: f32, cy: f32, s: f32, c: Rgba) {
        let w = s * 0.86;
        let h = s * 0.58;
        self.draw_rounded_rect(cx - w * 0.5, cy - h * 0.5 - s * 0.08, w, h, 2.5, Rgba::new(0, 0, 0, 0), Some((c, 1.5)));
        self.draw_line_aa(cx, cy + h * 0.5 - s * 0.08, cx, cy + s * 0.42, 1.5, c);
        self.draw_line_aa(cx - s * 0.24, cy + s * 0.42, cx + s * 0.24, cy + s * 0.42, 1.5, c);
    }

    pub fn icon_start_grid(&mut self, cx: f32, cy: f32, s: f32, c: Rgba) {
        let b = s * 0.32;
        let g = s * 0.08;
        for dy in [-1.0f32, 1.0] {
            for dx in [-1.0f32, 1.0] {
                let rx = cx + dx * (b * 0.5 + g * 0.5) - b * 0.5;
                let ry = cy + dy * (b * 0.5 + g * 0.5) - b * 0.5;
                self.draw_rounded_rect(rx, ry, b, b, 1.8, c, None);
            }
        }
    }

    pub fn icon_play(&mut self, cx: f32, cy: f32, s: f32, c: Rgba) {
        let h = s * 0.36;
        self.draw_line_aa(cx - h * 0.7, cy - h, cx + h * 0.9, cy, 1.7, c);
        self.draw_line_aa(cx + h * 0.9, cy, cx - h * 0.7, cy + h, 1.7, c);
        self.draw_line_aa(cx - h * 0.7, cy + h, cx - h * 0.7, cy - h, 1.7, c);
    }

    pub fn blit_to_hdc(&self, hdc: HDC) {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: self.width,
                biHeight: -self.height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            StretchDIBits(
                hdc,
                0,
                0,
                self.width,
                self.height,
                0,
                0,
                self.width,
                self.height,
                Some(self.data.as_ptr() as *const _),
                &bmi,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
    }
}
