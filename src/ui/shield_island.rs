use crate::adblock::extract_web_host;
use crate::cef_engine::{BrowserEvent, EventBus};
use crate::config::URL_SETTINGS;
use crate::storage::{BrowserStore, UiCommand};
use crate::ui::canvas::{lerp_rgba, PixelCanvas};
use crate::ui::theme::*;
use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::Arc;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;

const TIMER_SHIELD_ANIM: usize = 95;

thread_local! {
    static SHIELD_ISLAND: RefCell<Option<ShieldIslandState>> = const { RefCell::new(None) };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShieldHit {
    None,
    Close,
    ToggleSite,
    ToggleGlobal,
    OpenSettings,
}

struct ShieldRegion {
    rect: RECT,
    hit: ShieldHit,
}

struct ShieldIslandState {
    hwnd: HWND,
    owner: HWND,
    store: Arc<BrowserStore>,
    bus: Arc<EventBus>,
    dpi: u32,
    width: i32,
    height: i32,
    anchor_right: i32,
    anchor_top: i32,
    current_host: Option<String>,
    blocked_on_tab: u64,
    visible: bool,
    anim_open: f32,
    anim_target: f32,
    anim_site: f32,
    anim_global: f32,
    timer_running: bool,
    hover: ShieldHit,
    regions: Vec<ShieldRegion>,
    tracking: bool,
    font_title: HFONT,
    font_bold: HFONT,
    font_sub: HFONT,
    font_stat: HFONT,
}

pub struct ShieldIsland;

impl ShieldIsland {
    pub fn init(owner: HWND, store: Arc<BrowserStore>, bus: Arc<EventBus>) {
        unsafe {
            let Ok(hmod) = GetModuleHandleW(None) else {
                return;
            };
            let hinstance: HINSTANCE = hmod.into();
            let class_name = w!("CrimsonShieldIsland");

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
                lpfnWndProc: Some(shield_wnd_proc),
                hInstance: hinstance,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hbrBackground: HBRUSH(std::ptr::null_mut()),
                lpszClassName: class_name,
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let Ok(hwnd) = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                class_name,
                w!("Crimson Shield"),
                WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0,
                0,
                340,
                310,
                Some(owner),
                None,
                Some(hinstance),
                None,
            ) else {
                return;
            };

            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);

            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark as *const i32 as *const _,
                std::mem::size_of::<i32>() as u32,
            );
            let corner = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner as *const _ as *const _,
                std::mem::size_of_val(&corner) as u32,
            );
            let border: u32 = Rgba::rgb(148, 34, 70).to_colorref().0;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &border as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );

            let dpi = GetDpiForWindow(owner).max(96);
            let (font_title, font_bold, font_sub, font_stat) = create_shield_fonts(dpi);
            let g_on = store.adblocker.is_enabled();

            SHIELD_ISLAND.with(|cell| {
                *cell.borrow_mut() = Some(ShieldIslandState {
                    hwnd,
                    owner,
                    store,
                    bus,
                    dpi,
                    width: 344,
                    height: 310,
                    anchor_right: 600,
                    anchor_top: 82,
                    current_host: None,
                    blocked_on_tab: 0,
                    visible: false,
                    anim_open: 0.0,
                    anim_target: 0.0,
                    anim_site: 1.0,
                    anim_global: if g_on { 1.0 } else { 0.0 },
                    timer_running: false,
                    hover: ShieldHit::None,
                    regions: Vec::new(),
                    tracking: false,
                    font_title,
                    font_bold,
                    font_sub,
                    font_stat,
                });
            });
        }
    }

    pub fn toggle(anchor_right_client: i32, anchor_top_client: i32, page_url: &str, blocked_on_tab: u64) {
        SHIELD_ISLAND.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(st) = guard.as_mut() {
                    if st.visible && st.anim_target > 0.5 {
                        st.begin_hide();
                    } else {
                        st.show_for(anchor_right_client, anchor_top_client, page_url, blocked_on_tab);
                    }
                }
            }
        });
    }

    pub fn refresh_stats(anchor_right_client: i32, anchor_top_client: i32, page_url: &str, blocked_on_tab: u64) {
        SHIELD_ISLAND.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(st) = guard.as_mut() {
                    st.anchor_right = anchor_right_client;
                    st.anchor_top = anchor_top_client;
                    st.current_host = extract_web_host(page_url);
                    st.blocked_on_tab = blocked_on_tab;
                    if st.visible {
                        st.apply_position_and_alpha();
                        st.invalidate();
                    }
                }
            }
        });
    }

    pub fn hide() {
        SHIELD_ISLAND.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(st) = guard.as_mut() {
                    if st.visible {
                        st.begin_hide();
                    }
                }
            }
        });
    }

    pub fn is_visible() -> bool {
        SHIELD_ISLAND.with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|g| g.as_ref().map(|s| s.visible && s.anim_target > 0.5))
                .unwrap_or(false)
        })
    }

    pub fn destroy() {
        SHIELD_ISLAND.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(st) = guard.take() {
                    unsafe {
                        let _ = KillTimer(Some(st.hwnd), TIMER_SHIELD_ANIM);
                        let _ = DestroyWindow(st.hwnd);
                        let _ = DeleteObject(st.font_title.into());
                        let _ = DeleteObject(st.font_bold.into());
                        let _ = DeleteObject(st.font_sub.into());
                        let _ = DeleteObject(st.font_stat.into());
                    }
                }
            }
        });
    }
}

impl ShieldIslandState {
    fn scale(&self, px: i32) -> i32 {
        (px * self.dpi as i32 + 48) / 96
    }

    fn site_shield_active(&self) -> bool {
        match self.current_host.as_deref() {
            Some(h) => !self.store.adblocker.is_site_whitelisted(h),
            None => true,
        }
    }

    fn effective_active(&self) -> bool {
        self.store.adblocker.is_enabled() && self.site_shield_active()
    }

    fn desired_size(&self) -> (i32, i32) {
        let h = if self.current_host.is_some() { 324 } else { 256 };
        (self.scale(352), self.scale(h))
    }

    fn ensure_timer(&mut self) {
        if !self.timer_running {
            unsafe {
                let _ = SetTimer(Some(self.hwnd), TIMER_SHIELD_ANIM, 16, None);
            }
            self.timer_running = true;
        }
    }

    fn stop_timer(&mut self) {
        if self.timer_running {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_SHIELD_ANIM);
            }
            self.timer_running = false;
        }
    }

    fn apply_position_and_alpha(&mut self) {
        unsafe {
            self.dpi = GetDpiForWindow(self.owner).max(96);
            let (w, h) = self.desired_size();
            self.width = w;
            self.height = h;

            let eased = 1.0 - (1.0 - self.anim_open.clamp(0.0, 1.0)).powi(3);
            let slide_y = ((1.0 - eased) * -(self.scale(12) as f32)).round() as i32;
            let alpha = (eased * 248.0).clamp(0.0, 255.0) as u8;

            let mut pt = POINT {
                x: self.anchor_right,
                y: self.anchor_top,
            };
            let _ = ClientToScreen(self.owner, &mut pt);
            let x = pt.x - w;
            let y = pt.y + self.scale(8) + slide_y;

            let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOP),
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | if self.visible { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW },
            );
        }
    }

    fn show_for(&mut self, anchor_right: i32, anchor_top: i32, page_url: &str, blocked_on_tab: u64) {
        self.anchor_right = anchor_right;
        self.anchor_top = anchor_top;
        self.current_host = extract_web_host(page_url);
        self.blocked_on_tab = blocked_on_tab;
        self.anim_site = if self.site_shield_active() { 1.0 } else { 0.0 };
        self.anim_global = if self.store.adblocker.is_enabled() { 1.0 } else { 0.0 };
        self.visible = true;
        self.anim_target = 1.0;
        self.apply_position_and_alpha();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.ensure_timer();
        self.invalidate();
    }

    fn begin_hide(&mut self) {
        self.anim_target = 0.0;
        self.hover = ShieldHit::None;
        self.ensure_timer();
    }

    fn tick_animation(&mut self) {
        let mut active = false;
        let diff = self.anim_target - self.anim_open;
        if diff.abs() > 0.006 {
            let speed = if self.anim_target > 0.5 { 0.25 } else { 0.30 };
            self.anim_open += diff * speed;
            active = true;
            self.apply_position_and_alpha();
        } else if self.anim_open != self.anim_target {
            self.anim_open = self.anim_target;
            if self.anim_target <= 0.01 {
                self.visible = false;
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
                self.stop_timer();
                return;
            } else {
                self.apply_position_and_alpha();
            }
        }

        let ts = if self.site_shield_active() { 1.0 } else { 0.0 };
        let tg = if self.store.adblocker.is_enabled() { 1.0 } else { 0.0 };
        if (ts - self.anim_site).abs() > 0.008 {
            self.anim_site += (ts - self.anim_site) * 0.28;
            active = true;
            self.invalidate();
        } else {
            self.anim_site = ts;
        }
        if (tg - self.anim_global).abs() > 0.008 {
            self.anim_global += (tg - self.anim_global) * 0.28;
            active = true;
            self.invalidate();
        } else {
            self.anim_global = tg;
        }

        if !active {
            self.stop_timer();
        }
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn layout_regions(&mut self) {
        self.regions.clear();
        let w = self.width;
        let h = self.height;
        let pad = self.scale(14);
        let header_h = self.scale(50);

        let close_sz = self.scale(24);
        self.regions.push(ShieldRegion {
            rect: RECT {
                left: w - pad - close_sz,
                top: (header_h - close_sz) / 2,
                right: w - pad,
                bottom: (header_h + close_sz) / 2,
            },
            hit: ShieldHit::Close,
        });

        let mut y = header_h + self.scale(10);

        if self.current_host.is_some() {
            let site_h = self.scale(58);
            self.regions.push(ShieldRegion {
                rect: RECT {
                    left: pad,
                    top: y,
                    right: w - pad,
                    bottom: y + site_h,
                },
                hit: ShieldHit::ToggleSite,
            });
            y += site_h + self.scale(10);
        }

        // Skip over dual stats row height (72px + 10px gap)
        y += self.scale(72) + self.scale(10);

        let glob_h = self.scale(50);
        self.regions.push(ShieldRegion {
            rect: RECT {
                left: pad,
                top: y,
                right: w - pad,
                bottom: y + glob_h,
            },
            hit: ShieldHit::ToggleGlobal,
        });

        let foot_h = self.scale(32);
        self.regions.push(ShieldRegion {
            rect: RECT {
                left: pad,
                top: h - pad - foot_h,
                right: w - pad,
                bottom: h - pad,
            },
            hit: ShieldHit::OpenSettings,
        });
    }

    fn hit_test(&self, x: i32, y: i32) -> ShieldHit {
        for r in &self.regions {
            if x >= r.rect.left && x < r.rect.right && y >= r.rect.top && y < r.rect.bottom {
                return r.hit;
            }
        }
        ShieldHit::None
    }

    fn on_click(&mut self, x: i32, y: i32) {
        match self.hit_test(x, y) {
            ShieldHit::Close => self.begin_hide(),
            ShieldHit::ToggleSite => {
                if let Some(host) = self.current_host.clone() {
                    self.store.toggle_site_shield(&host);
                    self.bus.send(BrowserEvent::ReloadActiveTab);
                    self.ensure_timer();
                    self.invalidate();
                }
            }
            ShieldHit::ToggleGlobal => {
                self.store.toggle_adblock();
                if self.current_host.is_some() {
                    self.bus.send(BrowserEvent::ReloadActiveTab);
                }
                self.ensure_timer();
                self.invalidate();
            }
            ShieldHit::OpenSettings => {
                self.begin_hide();
                self.store
                    .push_ui_command(UiCommand::OpenTab(URL_SETTINGS.to_string()));
            }
            ShieldHit::None => {}
        }
    }

    fn paint(&mut self) {
        self.layout_regions();

        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(self.hwnd, &mut ps);
            if hdc.is_invalid() {
                return;
            }

            let w = self.width.max(1);
            let h = self.height.max(1);
            let mem_dc = CreateCompatibleDC(Some(hdc));
            let mem_bmp = CreateCompatibleBitmap(hdc, w, h);
            let old_bmp = SelectObject(mem_dc, mem_bmp.into());

            let active = self.effective_active();
            let en = self.store.get_settings().is_english();
            let pad = self.scale(14);
            let header_h = self.scale(50);

            let mut c = PixelCanvas::new(w, h);
            c.fill_vgrad(0, 0, w, h, Rgba::rgb(26, 13, 21), Rgba::rgb(13, 7, 11));
            c.fill_radial_glow(
                w as f32 * 0.25,
                0.0,
                w as f32 * 0.72,
                self.scale(116) as f32,
                if active {
                    ACCENT_CRIMSON.with_alpha(44)
                } else {
                    Rgba::new(148, 120, 136, 26)
                },
            );

            // Header hairline + Shield emblem
            c.fill_rect(pad, header_h - 1, w - pad * 2, 1, BORDER_HAIRLINE);
            let scx = (pad + self.scale(15)) as f32;
            let scy = (header_h / 2) as f32;
            c.draw_circle_aa(
                scx,
                scy,
                self.scale(14) as f32,
                if active {
                    ACCENT_CRIMSON.with_alpha(52)
                } else {
                    Rgba::new(255, 255, 255, 16)
                },
            );
            c.icon_shield(scx, scy, self.scale(14) as f32, active, TEXT_MUTED);

            // Status pill in header
            let badge_w = self.scale(68);
            let badge_h = self.scale(20);
            let badge_r = RECT {
                left: w - pad - self.scale(32) - badge_w,
                top: (header_h - badge_h) / 2,
                right: w - pad - self.scale(32),
                bottom: (header_h + badge_h) / 2,
            };
            c.draw_rounded_rect(
                badge_r.left as f32,
                badge_r.top as f32,
                badge_w as f32,
                badge_h as f32,
                self.scale(10) as f32,
                if active {
                    ACCENT_CRIMSON.with_alpha(52)
                } else {
                    Rgba::new(251, 191, 36, 36)
                },
                Some((
                    if active {
                        ACCENT_BRIGHT.with_alpha(130)
                    } else {
                        SEC_WARN.with_alpha(120)
                    },
                    1.0,
                )),
            );

            // Stats row Y position
            let stats_y = header_h
                + self.scale(10)
                + if self.current_host.is_some() {
                    self.scale(58) + self.scale(10)
                } else {
                    0
                };
            let gap = self.scale(10);
            let card_w = (w - pad * 2 - gap) / 2;
            let card_h = self.scale(72);
            let stat_left_r = RECT {
                left: pad,
                top: stats_y,
                right: pad + card_w,
                bottom: stats_y + card_h,
            };
            let stat_right_r = RECT {
                left: pad + card_w + gap,
                top: stats_y,
                right: w - pad,
                bottom: stats_y + card_h,
            };
            for (idx, sr) in [stat_left_r, stat_right_r].iter().enumerate() {
                c.draw_rounded_rect(
                    sr.left as f32,
                    sr.top as f32,
                    (sr.right - sr.left) as f32,
                    (sr.bottom - sr.top) as f32,
                    self.scale(12) as f32,
                    if idx == 0 && active {
                        Rgba::new(225, 29, 72, 22)
                    } else {
                        Rgba::new(255, 200, 220, 11)
                    },
                    Some((
                        if idx == 0 && active {
                            ACCENT_CRIMSON.with_alpha(95)
                        } else {
                            Rgba::new(255, 200, 220, 24)
                        },
                        1.0,
                    )),
                );
            }

            // Interactive regions
            for reg in &self.regions {
                let r = reg.rect;
                let rw = (r.right - r.left) as f32;
                let rh = (r.bottom - r.top) as f32;
                let cx = (r.left + r.right) as f32 * 0.5;
                let cy = (r.top + r.bottom) as f32 * 0.5;
                let is_hover = self.hover == reg.hit;

                match reg.hit {
                    ShieldHit::Close => {
                        if is_hover {
                            c.draw_rounded_rect(
                                r.left as f32,
                                r.top as f32,
                                rw,
                                rh,
                                self.scale(6) as f32,
                                ACCENT_CRIMSON,
                                None,
                            );
                        }
                        c.icon_close(
                            cx,
                            cy,
                            self.scale(9) as f32,
                            if is_hover { TEXT_PRIMARY } else { TEXT_MUTED },
                        );
                    }
                    ShieldHit::ToggleSite | ShieldHit::ToggleGlobal => {
                        let anim = if reg.hit == ShieldHit::ToggleSite {
                            self.anim_site
                        } else {
                            self.anim_global
                        };
                        c.draw_rounded_rect(
                            r.left as f32,
                            r.top as f32,
                            rw,
                            rh,
                            self.scale(12) as f32,
                            if is_hover {
                                Rgba::new(255, 200, 220, 20)
                            } else {
                                Rgba::new(255, 200, 220, 11)
                            },
                            Some((
                                if is_hover {
                                    ACCENT_BRIGHT.with_alpha(120)
                                } else {
                                    Rgba::new(255, 200, 220, 24)
                                },
                                1.0,
                            )),
                        );
                        // Animated crimson sliding toggle switch
                        let tw = self.scale(40) as f32;
                        let th = self.scale(22) as f32;
                        let tx = r.right as f32 - self.scale(12) as f32 - tw;
                        let ty = cy - th * 0.5;
                        let t = anim.clamp(0.0, 1.0);
                        let tbg = lerp_rgba(Rgba::new(255, 255, 255, 34), ACCENT_CRIMSON, t);
                        let tbrd = lerp_rgba(Rgba::new(255, 200, 218, 42), ACCENT_GLOW.with_alpha(180), t);
                        c.draw_rounded_rect(tx, ty, tw, th, th * 0.5, tbg, Some((tbrd, 1.0)));
                        let kr = th * 0.36;
                        let kx = tx + th * 0.5 + (tw - th) * t;
                        c.draw_circle_aa(kx, cy, kr, Rgba::rgb(255, 250, 252));
                    }
                    ShieldHit::OpenSettings => {
                        c.draw_rounded_rect(
                            r.left as f32,
                            r.top as f32,
                            rw,
                            rh,
                            self.scale(9) as f32,
                            if is_hover {
                                BG_SHIELD_ON
                            } else {
                                Rgba::new(255, 200, 220, 14)
                            },
                            Some((
                                if is_hover { ACCENT_BRIGHT } else { BORDER_HAIRLINE },
                                1.0,
                            )),
                        );
                    }
                    ShieldHit::None => {}
                }
            }

            c.blit_to_hdc(mem_dc, 0, 0);

            // --- ClearType Text Overlay ---
            let _ = SetBkMode(mem_dc, TRANSPARENT);
            SelectObject(mem_dc, self.font_title.into());
            SetTextColor(mem_dc, TEXT_PRIMARY.to_colorref());
            draw_text(
                mem_dc,
                "Crimson Shield",
                RECT {
                    left: pad + self.scale(36),
                    top: 0,
                    right: badge_r.left - self.scale(6),
                    bottom: header_h,
                },
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );

            SelectObject(mem_dc, self.font_sub.into());
            SetTextColor(
                mem_dc,
                if active {
                    ACCENT_GLOW.to_colorref()
                } else {
                    SEC_WARN.to_colorref()
                },
            );
            let status_lbl = if active {
                if en { "Active" } else { "Активен" }
            } else if en {
                "Paused"
            } else {
                "Пауза"
            };
            draw_text(mem_dc, status_lbl, badge_r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            // Stat tile numbers & labels
            let tab_num = self.blocked_on_tab.to_string();
            let tot_num = self.store.adblocker.total_blocked().to_string();
            SelectObject(mem_dc, self.font_stat.into());
            SetTextColor(
                mem_dc,
                if active {
                    ACCENT_GLOW.to_colorref()
                } else {
                    TEXT_MUTED.to_colorref()
                },
            );
            draw_text(
                mem_dc,
                &tab_num,
                RECT {
                    left: stat_left_r.left + self.scale(10),
                    top: stat_left_r.top + self.scale(10),
                    right: stat_left_r.right - self.scale(10),
                    bottom: stat_left_r.top + self.scale(42),
                },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );

            SetTextColor(mem_dc, TEXT_PRIMARY.to_colorref());
            draw_text(
                mem_dc,
                &tot_num,
                RECT {
                    left: stat_right_r.left + self.scale(10),
                    top: stat_right_r.top + self.scale(10),
                    right: stat_right_r.right - self.scale(10),
                    bottom: stat_right_r.top + self.scale(42),
                },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );

            SelectObject(mem_dc, self.font_sub.into());
            SetTextColor(mem_dc, TEXT_MUTED.to_colorref());
            draw_text(
                mem_dc,
                if en { "Blocked on this page" } else { "На этой странице" },
                RECT {
                    left: stat_left_r.left + self.scale(6),
                    top: stat_left_r.top + self.scale(44),
                    right: stat_left_r.right - self.scale(6),
                    bottom: stat_left_r.bottom - self.scale(8),
                },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            draw_text(
                mem_dc,
                if en { "Total blocked" } else { "Всего заблокировано" },
                RECT {
                    left: stat_right_r.left + self.scale(6),
                    top: stat_right_r.top + self.scale(44),
                    right: stat_right_r.right - self.scale(6),
                    bottom: stat_right_r.bottom - self.scale(8),
                },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );

            // Toggle row & footer labels
            for reg in &self.regions {
                let r = reg.rect;
                match reg.hit {
                    ShieldHit::ToggleSite => {
                        let host_str = self.current_host.as_deref().unwrap_or("");
                        let site_on = self.site_shield_active();
                        SelectObject(mem_dc, self.font_bold.into());
                        SetTextColor(mem_dc, TEXT_PRIMARY.to_colorref());
                        draw_text(
                            mem_dc,
                            host_str,
                            RECT {
                                left: r.left + self.scale(12),
                                top: r.top + self.scale(8),
                                right: r.right - self.scale(62),
                                bottom: r.top + self.scale(28),
                            },
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                        );
                        SelectObject(mem_dc, self.font_sub.into());
                        SetTextColor(
                            mem_dc,
                            if site_on {
                                TEXT_SECONDARY.to_colorref()
                            } else {
                                SEC_WARN.to_colorref()
                            },
                        );
                        let sub = if site_on {
                            if en { "Shields UP for this site" } else { "Защита включена для сайта" }
                        } else if en {
                            "Shields OFF for this site"
                        } else {
                            "Щит отключён для этого сайта"
                        };
                        draw_text(
                            mem_dc,
                            sub,
                            RECT {
                                left: r.left + self.scale(12),
                                top: r.top + self.scale(29),
                                right: r.right - self.scale(62),
                                bottom: r.bottom - self.scale(8),
                            },
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                        );
                    }
                    ShieldHit::ToggleGlobal => {
                        let rules = self.store.adblocker.rule_count();
                        SelectObject(mem_dc, self.font_bold.into());
                        SetTextColor(mem_dc, TEXT_PRIMARY.to_colorref());
                        draw_text(
                            mem_dc,
                            if en { "Global Protection" } else { "Глобальная защита" },
                            RECT {
                                left: r.left + self.scale(12),
                                top: r.top + self.scale(6),
                                right: r.right - self.scale(62),
                                bottom: r.top + self.scale(25),
                            },
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                        );
                        SelectObject(mem_dc, self.font_sub.into());
                        SetTextColor(mem_dc, TEXT_MUTED.to_colorref());
                        let sub = if en {
                            format!("{rules} ad & tracker filters")
                        } else {
                            format!("{rules} правил фильтрации")
                        };
                        draw_text(
                            mem_dc,
                            &sub,
                            RECT {
                                left: r.left + self.scale(12),
                                top: r.top + self.scale(25),
                                right: r.right - self.scale(62),
                                bottom: r.bottom - self.scale(6),
                            },
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                        );
                    }
                    ShieldHit::OpenSettings => {
                        SelectObject(mem_dc, self.font_sub.into());
                        SetTextColor(mem_dc, ACCENT_GLOW.to_colorref());
                        draw_text(
                            mem_dc,
                            if en { "Filter settings  →" } else { "Настройки фильтров  →" },
                            r,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                        );
                    }
                    _ => {}
                }
            }

            let _ = BitBlt(hdc, 0, 0, w, h, Some(mem_dc), 0, 0, SRCCOPY);
            SelectObject(mem_dc, old_bmp);
            let _ = DeleteObject(mem_bmp.into());
            let _ = DeleteDC(mem_dc);
            let _ = EndPaint(self.hwnd, &ps);
        }
    }
}

unsafe extern "system" fn shield_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_PAINT => {
            SHIELD_ISLAND.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(st) = g.as_mut() {
                        st.paint();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_TIMER => {
            if wparam.0 == TIMER_SHIELD_ANIM {
                SHIELD_ISLAND.with(|cell| {
                    if let Ok(mut g) = cell.try_borrow_mut() {
                        if let Some(st) = g.as_mut() {
                            st.tick_animation();
                        }
                    }
                });
                return LRESULT(0);
            }
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            SHIELD_ISLAND.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(st) = g.as_mut() {
                        if !st.tracking {
                            let mut tme = TRACKMOUSEEVENT {
                                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                                dwFlags: TME_LEAVE,
                                hwndTrack: hwnd,
                                dwHoverTime: 0,
                            };
                            let _ = TrackMouseEvent(&mut tme);
                            st.tracking = true;
                        }
                        let next = st.hit_test(x, y);
                        if next != st.hover {
                            st.hover = next;
                            st.invalidate();
                        }
                    }
                }
            });
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            SHIELD_ISLAND.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(st) = g.as_mut() {
                        st.tracking = false;
                        if st.hover != ShieldHit::None {
                            st.hover = ShieldHit::None;
                            st.invalidate();
                        }
                    }
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            SHIELD_ISLAND.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(st) = g.as_mut() {
                        st.on_click(x, y);
                    }
                }
            });
            return LRESULT(0);
        }
        WM_SETCURSOR => {
            let mut hand = false;
            SHIELD_ISLAND.with(|cell| {
                if let Ok(g) = cell.try_borrow() {
                    if let Some(st) = g.as_ref() {
                        hand = st.hover != ShieldHit::None;
                    }
                }
            });
            if hand {
                if let Ok(c) = LoadCursorW(None, IDC_HAND) {
                    SetCursor(Some(c));
                    return LRESULT(1);
                }
            }
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn create_shield_fonts(dpi: u32) -> (HFONT, HFONT, HFONT, HFONT) {
    let make = |pt: i32, weight: i32| -> HFONT {
        let height = -((pt * dpi as i32 + 36) / 72);
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            FONT_CHARSET(DEFAULT_CHARSET.0 as u8),
            FONT_OUTPUT_PRECISION(OUT_DEFAULT_PRECIS.0 as u8),
            FONT_CLIP_PRECISION(CLIP_DEFAULT_PRECIS.0 as u8),
            CLEARTYPE_QUALITY,
            (FF_DONTCARE.0 | DEFAULT_PITCH.0) as u32,
            w!("Segoe UI"),
        )
    };
    (
        make(10, FW_SEMIBOLD.0 as i32),
        make(9, FW_SEMIBOLD.0 as i32),
        make(8, FW_NORMAL.0 as i32),
        make(18, FW_BOLD.0 as i32),
    )
}

unsafe fn draw_text(hdc: HDC, text: &str, mut rect: RECT, flags: DRAW_TEXT_FORMAT) {
    let mut wide: Vec<u16> = OsStr::new(text).encode_wide().collect();
    if wide.is_empty() {
        return;
    }
    let _ = DrawTextW(hdc, &mut wide, &mut rect, flags | DT_NOPREFIX);
}
