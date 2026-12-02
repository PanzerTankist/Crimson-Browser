use crate::config::URL_DOWNLOADS;
use crate::storage::{BrowserStore, DownloadRecord, DownloadState, UiCommand};
use crate::ui::canvas::PixelCanvas;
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
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const TIMER_ISLAND_ANIM: usize = 77;

thread_local! {
    static ISLAND: RefCell<Option<DownloadsIslandState>> = const { RefCell::new(None) };
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum IslandHit {
    None,
    Close,
    Clear,
    OpenAll,
    OpenFile(usize),
    RevealFolder(usize),
}

struct IslandRegion {
    rect: RECT,
    hit: IslandHit,
}

struct DownloadsIslandState {
    hwnd: HWND,
    owner: HWND,
    store: Arc<BrowserStore>,
    dpi: u32,
    width: i32,
    height: i32,
    anchor_right: i32,
    anchor_top: i32,
    visible: bool,
    /// Animation progress 0.0 (hidden) -> 1.0 (fully visible)
    anim_open: f32,
    anim_target: f32,
    spin_phase: f32,
    shimmer_phase: f32,
    timer_running: bool,
    hover: IslandHit,
    regions: Vec<IslandRegion>,
    tracking: bool,
    font_title: HFONT,
    font_item: HFONT,
    font_sub: HFONT,
}

pub struct DownloadsIsland;

impl DownloadsIsland {
    pub fn init(owner: HWND, store: Arc<BrowserStore>) {
        unsafe {
            let Ok(hmod) = GetModuleHandleW(None) else {
                return;
            };
            let hinstance: HINSTANCE = hmod.into();
            let class_name = w!("CrimsonDownloadsIsland");

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
                lpfnWndProc: Some(island_wnd_proc),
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
                w!("Загрузки — Crimson"),
                WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0,
                0,
                380,
                160,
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
            let (font_title, font_item, font_sub) = create_island_fonts(dpi);

            ISLAND.with(|cell| {
                *cell.borrow_mut() = Some(DownloadsIslandState {
                    hwnd,
                    owner,
                    store,
                    dpi,
                    width: 380,
                    height: 160,
                    anchor_right: 600,
                    anchor_top: 82,
                    visible: false,
                    anim_open: 0.0,
                    anim_target: 0.0,
                    spin_phase: 0.0,
                    shimmer_phase: 0.0,
                    timer_running: false,
                    hover: IslandHit::None,
                    regions: Vec::new(),
                    tracking: false,
                    font_title,
                    font_item,
                    font_sub,
                });
            });
        }
    }

    pub fn toggle(anchor_right_client: i32, anchor_top_client: i32) {
        ISLAND.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(st) = guard.as_mut() {
                    if st.visible && st.anim_target > 0.5 {
                        st.begin_hide();
                    } else {
                        st.show_anchored(anchor_right_client, anchor_top_client);
                    }
                }
            }
        });
    }

    pub fn show(anchor_right_client: i32, anchor_top_client: i32) {
        ISLAND.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(st) = guard.as_mut() {
                    st.show_anchored(anchor_right_client, anchor_top_client);
                }
            }
        });
    }

    pub fn hide() {
        ISLAND.with(|cell| {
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
        ISLAND.with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|g| g.as_ref().map(|s| s.visible && s.anim_target > 0.5))
                .unwrap_or(false)
        })
    }

    pub fn reposition_and_refresh(anchor_right_client: i32, anchor_top_client: i32) {
        ISLAND.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(st) = guard.as_mut() {
                    st.anchor_right = anchor_right_client;
                    st.anchor_top = anchor_top_client;
                    if st.visible {
                        st.apply_position_and_alpha();
                        if st.store.active_downloads_count() > 0 {
                            st.ensure_timer();
                        }
                        st.invalidate();
                    }
                }
            }
        });
    }

    pub fn destroy() {
        ISLAND.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(st) = guard.take() {
                    unsafe {
                        let _ = KillTimer(Some(st.hwnd), TIMER_ISLAND_ANIM);
                        let _ = DestroyWindow(st.hwnd);
                        let _ = DeleteObject(st.font_title.into());
                        let _ = DeleteObject(st.font_item.into());
                        let _ = DeleteObject(st.font_sub.into());
                    }
                }
            }
        });
    }
}

impl DownloadsIslandState {
    fn scale(&self, px: i32) -> i32 {
        (px * self.dpi as i32 + 48) / 96
    }

    fn desired_size(&self) -> (i32, i32) {
        let count = self.store.list_downloads().len().min(5);
        if count == 0 {
            (self.scale(356), self.scale(152))
        } else {
            let header = self.scale(48);
            let rows = count as i32 * self.scale(66);
            let footer = self.scale(44);
            (self.scale(396), header + rows + footer + self.scale(8))
        }
    }

    fn ensure_timer(&mut self) {
        if !self.timer_running {
            unsafe {
                let _ = SetTimer(Some(self.hwnd), TIMER_ISLAND_ANIM, 16, None);
            }
            self.timer_running = true;
        }
    }

    fn stop_timer(&mut self) {
        if self.timer_running {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_ISLAND_ANIM);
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

            // Smooth cubic ease-out slide (-14px -> 0px) + smooth opacity fade
            let eased = 1.0 - (1.0 - self.anim_open.clamp(0.0, 1.0)).powi(3);
            let slide_y = ((1.0 - eased) * -(self.scale(14) as f32)).round() as i32;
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

    fn show_anchored(&mut self, anchor_right_client: i32, anchor_top_client: i32) {
        self.anchor_right = anchor_right_client;
        self.anchor_top = anchor_top_client;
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
        self.hover = IslandHit::None;
        self.ensure_timer();
    }

    fn tick_animation(&mut self) {
        let mut active = false;
        let diff = self.anim_target - self.anim_open;
        if diff.abs() > 0.006 {
            let speed = if self.anim_target > 0.5 { 0.24 } else { 0.28 };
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

        if self.visible && self.store.active_downloads_count() > 0 {
            self.spin_phase = (self.spin_phase + 0.14) % (std::f32::consts::TAU);
            self.shimmer_phase = (self.shimmer_phase + 0.022) % 1.0;
            active = true;
            self.invalidate();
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

    fn layout_regions(&mut self, items: &[DownloadRecord]) {
        self.regions.clear();
        let w = self.width;
        let h = self.height;
        let pad = self.scale(14);
        let header_h = self.scale(46);

        let close_sz = self.scale(24);
        let close_r = RECT {
            left: w - pad - close_sz,
            top: (header_h - close_sz) / 2,
            right: w - pad,
            bottom: (header_h + close_sz) / 2,
        };
        self.regions.push(IslandRegion {
            rect: close_r,
            hit: IslandHit::Close,
        });

        if !items.is_empty() {
            let clear_w = self.scale(68);
            let clear_r = RECT {
                left: close_r.left - clear_w - self.scale(8),
                top: (header_h - close_sz) / 2,
                right: close_r.left - self.scale(8),
                bottom: (header_h + close_sz) / 2,
            };
            self.regions.push(IslandRegion {
                rect: clear_r,
                hit: IslandHit::Clear,
            });
        }

        if items.is_empty() {
            let btn_w = self.scale(210);
            let btn_h = self.scale(30);
            let btn_r = RECT {
                left: (w - btn_w) / 2,
                top: h - self.scale(44),
                right: (w + btn_w) / 2,
                bottom: h - self.scale(44) + btn_h,
            };
            self.regions.push(IslandRegion {
                rect: btn_r,
                hit: IslandHit::OpenAll,
            });
            return;
        }

        let row_h = self.scale(58);
        let row_gap = self.scale(8);
        let mut y = header_h + self.scale(4);
        for (i, d) in items.iter().enumerate() {
            let card_r = RECT {
                left: pad,
                top: y,
                right: w - pad,
                bottom: y + row_h,
            };
            if d.state == DownloadState::Complete {
                let b_h = self.scale(24);
                let b_y = card_r.top + (row_h - b_h) / 2;
                let folder_w = self.scale(54);
                let open_w = self.scale(66);
                let folder_r = RECT {
                    left: card_r.right - self.scale(10) - folder_w,
                    top: b_y,
                    right: card_r.right - self.scale(10),
                    bottom: b_y + b_h,
                };
                let open_r = RECT {
                    left: folder_r.left - self.scale(6) - open_w,
                    top: b_y,
                    right: folder_r.left - self.scale(6),
                    bottom: b_y + b_h,
                };
                self.regions.push(IslandRegion {
                    rect: folder_r,
                    hit: IslandHit::RevealFolder(i),
                });
                self.regions.push(IslandRegion {
                    rect: open_r,
                    hit: IslandHit::OpenFile(i),
                });
            }
            y += row_h + row_gap;
        }

        let foot_h = self.scale(30);
        let foot_r = RECT {
            left: pad,
            top: h - self.scale(38),
            right: w - pad,
            bottom: h - self.scale(38) + foot_h,
        };
        self.regions.push(IslandRegion {
            rect: foot_r,
            hit: IslandHit::OpenAll,
        });
    }

    fn hit_test(&self, x: i32, y: i32) -> IslandHit {
        for r in &self.regions {
            if x >= r.rect.left && x < r.rect.right && y >= r.rect.top && y < r.rect.bottom {
                return r.hit.clone();
            }
        }
        IslandHit::None
    }

    fn on_click(&mut self, x: i32, y: i32) {
        let items: Vec<DownloadRecord> = self.store.list_downloads().into_iter().take(5).collect();
        match self.hit_test(x, y) {
            IslandHit::Close => self.begin_hide(),
            IslandHit::Clear => {
                self.store.clear_downloads();
                self.apply_position_and_alpha();
                self.invalidate();
            }
            IslandHit::OpenAll => {
                self.begin_hide();
                self.store
                    .push_ui_command(UiCommand::OpenTab(URL_DOWNLOADS.to_string()));
            }
            IslandHit::OpenFile(i) => {
                if let Some(d) = items.get(i) {
                    if std::path::Path::new(&d.full_path).exists() {
                        let _ = std::process::Command::new("cmd")
                            .args(["/C", "start", "", &d.full_path])
                            .spawn();
                    }
                    self.begin_hide();
                }
            }
            IslandHit::RevealFolder(i) => {
                if let Some(d) = items.get(i) {
                    let _ = std::process::Command::new("explorer.exe")
                        .arg(format!("/select,{}", d.full_path))
                        .spawn();
                    self.begin_hide();
                }
            }
            IslandHit::None => {}
        }
    }

    fn paint(&mut self) {
        let items: Vec<DownloadRecord> = self.store.list_downloads().into_iter().take(5).collect();
        self.layout_regions(&items);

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

            let mut c = PixelCanvas::new(w, h);
            c.fill_vgrad(0, 0, w, h, Rgba::rgb(26, 13, 21), Rgba::rgb(14, 7, 12));
            c.fill_radial_glow(
                w as f32 * 0.25,
                0.0,
                w as f32 * 0.65,
                self.scale(108) as f32,
                ACCENT_CRIMSON.with_alpha(40),
            );

            let pad = self.scale(14);
            let header_h = self.scale(46);

            c.fill_rect(pad, header_h - 1, w - pad * 2, 1, BORDER_HAIRLINE);
            c.draw_circle_aa(
                (pad + self.scale(12)) as f32,
                (header_h / 2) as f32,
                self.scale(12) as f32,
                ACCENT_CRIMSON.with_alpha(48),
            );
            c.icon_download(
                (pad + self.scale(12)) as f32,
                (header_h / 2) as f32,
                self.scale(12) as f32,
                ACCENT_GLOW,
            );

            if items.is_empty() {
                let cx = w as f32 * 0.5;
                let cy = header_h as f32 + self.scale(26) as f32;
                c.draw_circle_aa(cx, cy, self.scale(15) as f32, ACCENT_CRIMSON.with_alpha(30));
                c.icon_download(cx, cy, self.scale(13) as f32, TEXT_MUTED);
            } else {
                let row_h = self.scale(58);
                let row_gap = self.scale(8);
                let mut y = header_h + self.scale(4);
                for d in &items {
                    c.draw_rounded_rect(
                        pad as f32,
                        y as f32,
                        (w - pad * 2) as f32,
                        row_h as f32,
                        self.scale(11) as f32,
                        Rgba::new(255, 200, 220, 12),
                        Some((Rgba::new(255, 200, 220, 22), 1.0)),
                    );

                    let ox = (pad + self.scale(18)) as f32;
                    let oy = (y + row_h / 2) as f32;
                    match d.state {
                        DownloadState::InProgress => {
                            c.icon_spinner(ox, oy, self.scale(7) as f32, self.spin_phase);
                        }
                        DownloadState::Complete => {
                            c.draw_circle_aa(ox, oy, self.scale(6) as f32, SEC_HTTPS.with_alpha(55));
                            c.draw_circle_aa(ox, oy, self.scale(3) as f32, SEC_HTTPS);
                        }
                        _ => {
                            c.draw_circle_aa(ox, oy, self.scale(5) as f32, SEC_WARN.with_alpha(180));
                        }
                    }

                    if d.state == DownloadState::InProgress {
                        let bx = pad + self.scale(34);
                        let by = y + row_h - self.scale(12);
                        let bw = w - pad * 2 - self.scale(46);
                        let bh = self.scale(4).max(3);
                        c.draw_rounded_rect(
                            bx as f32,
                            by as f32,
                            bw as f32,
                            bh as f32,
                            2.0,
                            Rgba::new(255, 255, 255, 22),
                            None,
                        );
                        c.draw_shimmer_progress(
                            bx,
                            by,
                            bw,
                            bh,
                            (d.percent.clamp(4, 100) as f32) / 100.0,
                            self.shimmer_phase,
                            1.0,
                        );
                    }

                    y += row_h + row_gap;
                }
            }

            for region in &self.regions {
                let r = region.rect;
                let rw = (r.right - r.left) as f32;
                let rh = (r.bottom - r.top) as f32;
                let cx = (r.left + r.right) as f32 * 0.5;
                let cy = (r.top + r.bottom) as f32 * 0.5;
                let is_hover = self.hover == region.hit;

                match region.hit {
                    IslandHit::Close => {
                        if is_hover {
                            c.draw_rounded_rect(r.left as f32, r.top as f32, rw, rh, self.scale(6) as f32, ACCENT_CRIMSON, None);
                        }
                        c.icon_close(cx, cy, self.scale(9) as f32, if is_hover { TEXT_PRIMARY } else { TEXT_MUTED });
                    }
                    IslandHit::Clear => {
                        if is_hover {
                            c.draw_rounded_rect(r.left as f32, r.top as f32, rw, rh, self.scale(6) as f32, BG_BTN_HOVER, None);
                        }
                    }
                    IslandHit::OpenFile(_) => {
                        c.draw_rounded_rect(
                            r.left as f32,
                            r.top as f32,
                            rw,
                            rh,
                            self.scale(7) as f32,
                            if is_hover { ACCENT_BRIGHT } else { ACCENT_CRIMSON },
                            None,
                        );
                    }
                    IslandHit::RevealFolder(_) => {
                        c.draw_rounded_rect(
                            r.left as f32,
                            r.top as f32,
                            rw,
                            rh,
                            self.scale(7) as f32,
                            if is_hover { BG_BTN_HOVER } else { Rgba::new(255, 255, 255, 16) },
                            Some((BORDER_OMNIBOX, 1.0)),
                        );
                    }
                    IslandHit::OpenAll => {
                        c.draw_rounded_rect(
                            r.left as f32,
                            r.top as f32,
                            rw,
                            rh,
                            self.scale(8) as f32,
                            if is_hover { BG_SHIELD_ON } else { Rgba::new(255, 200, 220, 14) },
                            Some((if is_hover { ACCENT_BRIGHT } else { BORDER_HAIRLINE }, 1.0)),
                        );
                    }
                    IslandHit::None => {}
                }
            }

            c.blit_to_hdc(mem_dc, 0, 0);

            let en = self.store.get_settings().is_english();
            let _ = SetBkMode(mem_dc, TRANSPARENT);
            SelectObject(mem_dc, self.font_title.into());
            SetTextColor(mem_dc, TEXT_PRIMARY.to_colorref());
            draw_text(
                mem_dc,
                if en { "Downloads" } else { "Загрузки" },
                RECT {
                    left: pad + self.scale(32),
                    top: 0,
                    right: w - self.scale(110),
                    bottom: header_h,
                },
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );

            if items.is_empty() {
                SelectObject(mem_dc, self.font_sub.into());
                SetTextColor(mem_dc, TEXT_SECONDARY.to_colorref());
                draw_text(
                    mem_dc,
                    if en { "No active downloads" } else { "Нет активных загрузок" },
                    RECT {
                        left: pad,
                        top: header_h + self.scale(44),
                        right: w - pad,
                        bottom: header_h + self.scale(64),
                    },
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
            } else {
                let row_h = self.scale(58);
                let row_gap = self.scale(8);
                let mut y = header_h + self.scale(4);
                for d in &items {
                    let text_right = if d.state == DownloadState::Complete {
                        w - pad - self.scale(140)
                    } else {
                        w - pad - self.scale(14)
                    };
                    SelectObject(mem_dc, self.font_item.into());
                    SetTextColor(mem_dc, TEXT_PRIMARY.to_colorref());
                    draw_text(
                        mem_dc,
                        &d.filename,
                        RECT {
                            left: pad + self.scale(34),
                            top: y + self.scale(8),
                            right: text_right,
                            bottom: y + self.scale(26),
                        },
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );

                    SelectObject(mem_dc, self.font_sub.into());
                    SetTextColor(mem_dc, TEXT_MUTED.to_colorref());
                    let sub = match d.state {
                        DownloadState::InProgress => format!(
                            "{}% • {} / {} • {}/{}",
                            d.percent.max(0),
                            fmt_bytes(d.received_bytes),
                            fmt_bytes(d.total_bytes),
                            fmt_bytes(d.speed_bps),
                            if en { "s" } else { "с" }
                        ),
                        DownloadState::Complete => format!(
                            "{} • {}",
                            if en { "Done" } else { "Готово" },
                            fmt_bytes(d.total_bytes)
                        ),
                        DownloadState::Canceled => {
                            if en { "Canceled" } else { "Отменено" }.to_string()
                        }
                        DownloadState::Interrupted => {
                            if en { "Interrupted" } else { "Прервано" }.to_string()
                        }
                    };
                    draw_text(
                        mem_dc,
                        &sub,
                        RECT {
                            left: pad + self.scale(34),
                            top: y + self.scale(27),
                            right: text_right,
                            bottom: y + self.scale(44),
                        },
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                    y += row_h + row_gap;
                }
            }

            SelectObject(mem_dc, self.font_sub.into());
            for region in &self.regions {
                match region.hit {
                    IslandHit::Clear => {
                        SetTextColor(
                            mem_dc,
                            if self.hover == IslandHit::Clear {
                                TEXT_PRIMARY.to_colorref()
                            } else {
                                TEXT_MUTED.to_colorref()
                            },
                        );
                        draw_text(
                            mem_dc,
                            if en { "Clear" } else { "Очистить" },
                            region.rect,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                        );
                    }
                    IslandHit::OpenFile(_) => {
                        SetTextColor(mem_dc, TEXT_PRIMARY.to_colorref());
                        draw_text(
                            mem_dc,
                            if en { "Open" } else { "Открыть" },
                            region.rect,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                        );
                    }
                    IslandHit::RevealFolder(_) => {
                        SetTextColor(mem_dc, TEXT_SECONDARY.to_colorref());
                        draw_text(
                            mem_dc,
                            if en { "Folder" } else { "Папка" },
                            region.rect,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                        );
                    }
                    IslandHit::OpenAll => {
                        SetTextColor(mem_dc, ACCENT_GLOW.to_colorref());
                        let lbl = if items.is_empty() {
                            if en { "Open downloads manager" } else { "Открыть журнал загрузок" }
                        } else if en {
                            "All downloads  →"
                        } else {
                            "Все загрузки  →"
                        };
                        draw_text(mem_dc, lbl, region.rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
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

unsafe extern "system" fn island_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER => {
            if wparam.0 == TIMER_ISLAND_ANIM {
                ISLAND.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(st) = guard.as_mut() {
                            st.tick_animation();
                        }
                    }
                });
                return LRESULT(0);
            }
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            ISLAND.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        st.paint();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            ISLAND.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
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
                        let hit = st.hit_test(x, y);
                        if hit != st.hover {
                            st.hover = hit;
                            st.invalidate();
                        }
                    }
                }
            });
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            ISLAND.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        st.tracking = false;
                        if st.hover != IslandHit::None {
                            st.hover = IslandHit::None;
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
            ISLAND.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        st.on_click(x, y);
                    }
                }
            });
            return LRESULT(0);
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                let mut hand = false;
                ISLAND.with(|cell| {
                    if let Ok(guard) = cell.try_borrow() {
                        if let Some(st) = guard.as_ref() {
                            hand = st.hover != IslandHit::None;
                        }
                    }
                });
                if hand {
                    if let Ok(cur) = LoadCursorW(None, IDC_HAND) {
                        SetCursor(Some(cur));
                        return LRESULT(1);
                    }
                }
            }
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                DownloadsIsland::hide();
                return LRESULT(0);
            }
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn create_island_fonts(dpi: u32) -> (HFONT, HFONT, HFONT) {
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
    )
}

unsafe fn draw_text(hdc: HDC, text: &str, mut rect: RECT, flags: DRAW_TEXT_FORMAT) {
    let mut wide: Vec<u16> = OsStr::new(text).encode_wide().collect();
    if !wide.is_empty() {
        let _ = DrawTextW(hdc, &mut wide, &mut rect, flags | DT_NOPREFIX);
    }
}

fn fmt_bytes(b: i64) -> String {
    if b <= 0 {
        return "—".to_string();
    }
    let units = ["Б", "КБ", "МБ", "ГБ"];
    let mut val = b as f64;
    let mut i = 0;
    while val >= 1024.0 && i < units.len() - 1 {
        val /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{:.0} {}", val, units[i])
    } else {
        format!("{:.1} {}", val, units[i])
    }
}
