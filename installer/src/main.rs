#![windows_subsystem = "windows"]

mod canvas;
mod install;

use canvas::*;
use install::*;
use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const TIMER_ANIM: usize = 101;
const BASE_W: i32 = 720;
const BASE_H: i32 = 548;

thread_local! {
    static APP: RefCell<Option<InstallerApp>> = const { RefCell::new(None) };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Welcome,
    Options,
    Installing,
    Complete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    None,
    WinMin,
    WinClose,
    LangRu,
    LangEn,
    StyleWin,
    StyleMac,
    ToggleDesktop,
    ToggleStartMenu,
    ToggleLaunch,
    BrowseDir,
    BtnBack,
    BtnPrimary,
    BtnFinishOnly,
}

struct HitRegion {
    rect: RECT,
    hit: Hit,
}

struct InstallerApp {
    hwnd: HWND,
    dpi: u32,
    width: i32,
    height: i32,
    started_at: Instant,
    step: Step,
    lang: Lang,
    controls_style: WindowControlsStyle,
    install_dir: PathBuf,
    desktop_shortcut: bool,
    start_menu_shortcut: bool,
    launch_after: bool,
    // Smooth animations
    anim_desktop: f32,
    anim_start: f32,
    anim_launch: f32,
    step_fade: f32,
    display_prog: f32,
    shimmer_phase: f32,
    spin_phase: f32,
    // Interactive state
    hover: Hit,
    regions: Vec<HitRegion>,
    tracking: bool,
    // Background install progress
    progress: Arc<Mutex<InstallProgress>>,
    install_error: Option<String>,
    // Cached assets & fonts
    logo: Option<LogoBitmap>,
    stars: Vec<Star>,
    font_title: HFONT,
    font_sub: HFONT,
    font_body: HFONT,
    font_bold: HFONT,
    font_small: HFONT,
    font_big_pct: HFONT,
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    if std::env::args().any(|a| a.eq_ignore_ascii_case("--uninstall")) {
        run_uninstall();
        return;
    }

    if let Err(e) = run_gui() {
        let msg = to_wide(&format!("Crimson Browser Setup error:\n{e}"));
        unsafe {
            MessageBoxW(None, PCWSTR(msg.as_ptr()), w!("Crimson Browser Setup"), MB_OK | MB_ICONERROR);
        }
    }
}

fn run_gui() -> Result<(), String> {
    unsafe {
        let hinstance: HINSTANCE = GetModuleHandleW(None)
            .map_err(|e| format!("GetModuleHandleW: {e}"))?
            .into();

        let class_name = w!("CrimsonBrowserSetupWindow");
        let icon = LoadImageW(
            Some(hinstance),
            PCWSTR(1 as *const u16),
            IMAGE_ICON,
            0,
            0,
            LR_DEFAULTSIZE,
        )
        .ok()
        .map(|h| HICON(h.0))
        .unwrap_or_default();

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            hIcon: icon,
            hIconSm: icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH(std::ptr::null_mut()),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassExW(&wc);

        // Determine monitor DPI and center the window cleanly
        let mut work = RECT::default();
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut work as *mut RECT as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("Crimson Browser Setup"),
            WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            0,
            0,
            BASE_W,
            BASE_H,
            None,
            None,
            Some(hinstance),
            None,
        )
        .map_err(|e| format!("CreateWindowExW: {e}"))?;

        let dpi = GetDpiForWindow(hwnd).max(96);
        let w = (BASE_W * dpi as i32 + 48) / 96;
        let h = (BASE_H * dpi as i32 + 48) / 96;
        let x = work.left + ((work.right - work.left) - w) / 2;
        let y = work.top + ((work.bottom - work.top) - h) / 2;
        let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);

        // Windows 11 dark mode, rounded corners & glowing crimson border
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
        let border: u32 = Rgba::rgb(138, 30, 66).to_colorref().0;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );

        let (font_title, font_sub, font_body, font_bold, font_small, font_big_pct) =
            create_fonts(dpi);

        let app = InstallerApp {
            hwnd,
            dpi,
            width: w,
            height: h,
            started_at: Instant::now(),
            step: Step::Welcome,
            lang: Lang::Ru,
            controls_style: WindowControlsStyle::Windows,
            install_dir: default_install_dir(),
            desktop_shortcut: true,
            start_menu_shortcut: true,
            launch_after: true,
            anim_desktop: 1.0,
            anim_start: 1.0,
            anim_launch: 1.0,
            step_fade: 0.0,
            display_prog: 0.0,
            shimmer_phase: 0.0,
            spin_phase: 0.0,
            hover: Hit::None,
            regions: Vec::new(),
            tracking: false,
            progress: Arc::new(Mutex::new(InstallProgress::default())),
            install_error: None,
            logo: LogoBitmap::decode_embedded(),
            stars: generate_stars(),
            font_title,
            font_sub,
            font_body,
            font_bold,
            font_small,
            font_big_pct,
        };

        APP.with(|cell| {
            *cell.borrow_mut() = Some(app);
        });

        let _ = SetTimer(Some(hwnd), TIMER_ANIM, 16, None);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = UpdateWindow(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        Ok(())
    }
}

impl InstallerApp {
    fn s(&self, px: i32) -> i32 {
        (px * self.dpi as i32 + 48) / 96
    }

    fn sf(&self, px: f32) -> f32 {
        px * (self.dpi as f32 / 96.0)
    }

    fn card_rect(&self) -> RECT {
        let m = self.s(26);
        RECT {
            left: m,
            top: m,
            right: self.width - m,
            bottom: self.height - m,
        }
    }

    fn set_step(&mut self, next: Step) {
        self.step = next;
        self.step_fade = 0.0;
        self.hover = Hit::None;
        self.layout();
    }

    fn start_install(&mut self) {
        self.install_error = None;
        self.display_prog = 0.02;
        if let Ok(mut g) = self.progress.lock() {
            *g = InstallProgress::default();
        }
        self.set_step(Step::Installing);

        let cfg = InstallConfig {
            lang: self.lang,
            controls_style: self.controls_style,
            install_dir: self.install_dir.clone(),
            desktop_shortcut: self.desktop_shortcut,
            start_menu_shortcut: self.start_menu_shortcut,
        };
        let prog = self.progress.clone();
        std::thread::spawn(move || {
            run_installation(cfg, prog);
        });
    }

    fn tick(&mut self) {
        self.step_fade = (self.step_fade + (1.0 - self.step_fade) * 0.18).min(1.0);
        let td = if self.desktop_shortcut { 1.0 } else { 0.0 };
        let ts = if self.start_menu_shortcut { 1.0 } else { 0.0 };
        let tl = if self.launch_after { 1.0 } else { 0.0 };
        self.anim_desktop += (td - self.anim_desktop) * 0.28;
        self.anim_start += (ts - self.anim_start) * 0.28;
        self.anim_launch += (tl - self.anim_launch) * 0.28;

        if self.step == Step::Installing {
            self.spin_phase = (self.spin_phase + 0.11) % std::f32::consts::TAU;
            self.shimmer_phase = (self.shimmer_phase + 0.018) % 1.0;

            let snap = self.progress.lock().ok().map(|g| g.clone());
            if let Some(p) = snap {
                self.display_prog += (p.percent - self.display_prog) * 0.18;
                if p.done {
                    self.display_prog = 1.0;
                    self.install_error = p.error;
                    self.set_step(Step::Complete);
                }
            }
        }

        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn layout(&mut self) {
        self.regions.clear();
        let card = self.card_rect();
        let pad_x = self.s(36);
        let inner_l = card.left + pad_x;
        let inner_r = card.right - pad_x;
        let inner_w = inner_r - inner_l;

        // Window controls (top-right in Windows mode, top-left macOS traffic lights in macOS mode)
        if self.controls_style == WindowControlsStyle::MacOs {
            let hit_sz = self.s(20);
            let wc_y = card.top + self.s(20);
            let x0 = card.left + self.s(22);
            let step_x = self.s(22);
            if self.step != Step::Installing {
                self.regions.push(HitRegion {
                    rect: RECT {
                        left: x0,
                        top: wc_y,
                        right: x0 + hit_sz,
                        bottom: wc_y + hit_sz,
                    },
                    hit: Hit::WinClose,
                });
            }
            self.regions.push(HitRegion {
                rect: RECT {
                    left: x0 + step_x,
                    top: wc_y,
                    right: x0 + step_x + hit_sz,
                    bottom: wc_y + hit_sz,
                },
                hit: Hit::WinMin,
            });
        } else {
            let wc_sz = self.s(28);
            let wc_y = card.top + self.s(16);
            let close_r = RECT {
                left: card.right - self.s(18) - wc_sz,
                top: wc_y,
                right: card.right - self.s(18),
                bottom: wc_y + wc_sz,
            };
            let min_r = RECT {
                left: close_r.left - self.s(6) - wc_sz,
                top: wc_y,
                right: close_r.left - self.s(6),
                bottom: wc_y + wc_sz,
            };
            if self.step != Step::Installing {
                self.regions.push(HitRegion {
                    rect: close_r,
                    hit: Hit::WinClose,
                });
            }
            self.regions.push(HitRegion {
                rect: min_r,
                hit: Hit::WinMin,
            });
        }

        let footer_y = card.bottom - self.s(68);
        let btn_h = self.s(40);

        match self.step {
            Step::Welcome => {
                // Two sleek side-by-side segmented selectors: Language (left) & Window Buttons (right)
                let col_gap = self.s(14);
                let seg_w = (inner_w - col_gap) / 2;
                let seg_h = self.s(42);
                let seg_y = card.top + self.s(252);
                let left_x = inner_l;
                let right_x = inner_l + seg_w + col_gap;
                let half = (seg_w - self.s(12)) / 2;

                // Language RU | EN
                self.regions.push(HitRegion {
                    rect: RECT {
                        left: left_x + self.s(4),
                        top: seg_y + self.s(4),
                        right: left_x + self.s(4) + half,
                        bottom: seg_y + seg_h - self.s(4),
                    },
                    hit: Hit::LangRu,
                });
                self.regions.push(HitRegion {
                    rect: RECT {
                        left: left_x + self.s(8) + half,
                        top: seg_y + self.s(4),
                        right: left_x + seg_w - self.s(4),
                        bottom: seg_y + seg_h - self.s(4),
                    },
                    hit: Hit::LangEn,
                });

                // Window Buttons Windows | macOS
                self.regions.push(HitRegion {
                    rect: RECT {
                        left: right_x + self.s(4),
                        top: seg_y + self.s(4),
                        right: right_x + self.s(4) + half,
                        bottom: seg_y + seg_h - self.s(4),
                    },
                    hit: Hit::StyleWin,
                });
                self.regions.push(HitRegion {
                    rect: RECT {
                        left: right_x + self.s(8) + half,
                        top: seg_y + self.s(4),
                        right: right_x + seg_w - self.s(4),
                        bottom: seg_y + seg_h - self.s(4),
                    },
                    hit: Hit::StyleMac,
                });

                // Primary CTA button (bottom-right)
                let cta_w = self.s(196);
                self.regions.push(HitRegion {
                    rect: RECT {
                        left: inner_r - cta_w,
                        top: footer_y,
                        right: inner_r,
                        bottom: footer_y + btn_h,
                    },
                    hit: Hit::BtnPrimary,
                });
            }
            Step::Options => {
                let row_h = self.s(56);
                let gap = self.s(10);
                let mut y = card.top + self.s(122);

                for hit in [Hit::ToggleDesktop, Hit::ToggleStartMenu, Hit::ToggleLaunch] {
                    self.regions.push(HitRegion {
                        rect: RECT {
                            left: inner_l,
                            top: y,
                            right: inner_r,
                            bottom: y + row_h,
                        },
                        hit,
                    });
                    y += row_h + gap;
                }

                // Install Directory Browse button
                let dir_y = y + self.s(18);
                let dir_h = self.s(42);
                let browse_w = self.s(104);
                self.regions.push(HitRegion {
                    rect: RECT {
                        left: inner_r - browse_w - self.s(5),
                        top: dir_y + self.s(5),
                        right: inner_r - self.s(5),
                        bottom: dir_y + dir_h - self.s(5),
                    },
                    hit: Hit::BrowseDir,
                });

                // Back & Install buttons
                let back_w = self.s(112);
                self.regions.push(HitRegion {
                    rect: RECT {
                        left: inner_l,
                        top: footer_y,
                        right: inner_l + back_w,
                        bottom: footer_y + btn_h,
                    },
                    hit: Hit::BtnBack,
                });
                let inst_w = self.s(216);
                self.regions.push(HitRegion {
                    rect: RECT {
                        left: inner_r - inst_w,
                        top: footer_y,
                        right: inner_r,
                        bottom: footer_y + btn_h,
                    },
                    hit: Hit::BtnPrimary,
                });
            }
            Step::Installing => {}
            Step::Complete => {
                if self.install_error.is_none() && self.launch_after {
                    let close_w = self.s(126);
                    self.regions.push(HitRegion {
                        rect: RECT {
                            left: inner_l,
                            top: footer_y,
                            right: inner_l + close_w,
                            bottom: footer_y + btn_h,
                        },
                        hit: Hit::BtnFinishOnly,
                    });
                }
                let cta_w = if self.install_error.is_some() {
                    self.s(170)
                } else if self.launch_after {
                    self.s(254)
                } else {
                    self.s(180)
                };
                self.regions.push(HitRegion {
                    rect: RECT {
                        left: if self.install_error.is_some() || !self.launch_after {
                            inner_l + (inner_w - cta_w) / 2
                        } else {
                            inner_r - cta_w
                        },
                        top: footer_y,
                        right: if self.install_error.is_some() || !self.launch_after {
                            inner_l + (inner_w + cta_w) / 2
                        } else {
                            inner_r
                        },
                        bottom: footer_y + btn_h,
                    },
                    hit: Hit::BtnPrimary,
                });
            }
        }
    }

    fn hit_test(&self, x: i32, y: i32) -> Hit {
        for r in &self.regions {
            if x >= r.rect.left && x < r.rect.right && y >= r.rect.top && y < r.rect.bottom {
                return r.hit;
            }
        }
        Hit::None
    }

    fn on_click(&mut self, x: i32, y: i32) {
        match self.hit_test(x, y) {
            Hit::WinMin => unsafe {
                let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
            },
            Hit::WinClose | Hit::BtnFinishOnly => unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            Hit::LangRu => {
                self.lang = Lang::Ru;
            }
            Hit::LangEn => {
                self.lang = Lang::En;
            }
            Hit::StyleWin => {
                self.controls_style = WindowControlsStyle::Windows;
                self.layout();
            }
            Hit::StyleMac => {
                self.controls_style = WindowControlsStyle::MacOs;
                self.layout();
            }
            Hit::ToggleDesktop => {
                self.desktop_shortcut = !self.desktop_shortcut;
            }
            Hit::ToggleStartMenu => {
                self.start_menu_shortcut = !self.start_menu_shortcut;
            }
            Hit::ToggleLaunch => {
                self.launch_after = !self.launch_after;
            }
            Hit::BrowseDir => {
                let title = self
                    .lang
                    .pick("Выберите папку установки Crimson Browser", "Choose Crimson Browser install folder");
                if let Some(chosen) = browse_for_folder(self.hwnd, title) {
                    // Append CrimsonBrowser if user picked a generic directory like D:\Apps
                    let final_dir = if chosen
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.to_lowercase().contains("crimson"))
                        .unwrap_or(false)
                    {
                        chosen
                    } else {
                        chosen.join("CrimsonBrowser")
                    };
                    self.install_dir = final_dir;
                }
            }
            Hit::BtnBack => {
                if self.step == Step::Options {
                    self.set_step(Step::Welcome);
                }
            }
            Hit::BtnPrimary => match self.step {
                Step::Welcome => self.set_step(Step::Options),
                Step::Options => self.start_install(),
                Step::Installing => {}
                Step::Complete => {
                    if self.install_error.is_none() && self.launch_after {
                        let exe = self.install_dir.join("crimson-browser.exe");
                        if exe.exists() {
                            let _ = std::process::Command::new(&exe)
                                .current_dir(&self.install_dir)
                                .spawn();
                        }
                    }
                    unsafe {
                        let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
            },
            Hit::None => {}
        }
    }

    fn paint(&mut self) {
        self.layout();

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

            let t = self.started_at.elapsed().as_secs_f32();
            let mut c = PixelCanvas::new(w, h);
            c.draw_aurora_backdrop(t, &self.stars);

            // Frosted Crimson Glass Card
            let card = self.card_rect();
            let cw = (card.right - card.left) as f32;
            let ch = (card.bottom - card.top) as f32;
            c.draw_rounded_rect(
                card.left as f32,
                card.top as f32,
                cw,
                ch,
                self.sf(22.0),
                Rgba::new(15, 8, 13, 196),
                Some((Rgba::new(255, 196, 216, 38), 1.0)),
            );

            // Step progress pills (top-left in Windows mode, top-right in macOS mode so traffic lights sit top-left!)
            let step_idx = match self.step {
                Step::Welcome => 0,
                Step::Options => 1,
                Step::Installing => 2,
                Step::Complete => 3,
            };
            let is_mac = self.controls_style == WindowControlsStyle::MacOs;
            let total_pills_w = self.sf(38.0 + 18.0 * 3.0 + 7.0 * 3.0);
            let mut dx = if is_mac {
                card.right as f32 - self.sf(28.0) - total_pills_w
            } else {
                card.left as f32 + self.sf(36.0)
            };
            let dy = card.top as f32 + self.sf(27.0);
            for i in 0..4 {
                let pw = if i == step_idx { self.sf(38.0) } else { self.sf(18.0) };
                let ph = self.sf(6.0);
                if i == step_idx {
                    c.draw_rounded_hgrad(dx, dy, pw, ph, ph * 0.5, ACCENT_BRIGHT, ACCENT_GLOW, None);
                } else if i < step_idx {
                    c.draw_rounded_rect(dx, dy, pw, ph, ph * 0.5, ACCENT_BRIGHT.with_alpha(125), None);
                } else {
                    c.draw_rounded_rect(dx, dy, pw, ph, ph * 0.5, Rgba::new(255, 200, 218, 42), None);
                }
                dx += pw + self.sf(7.0);
            }

            // Footer divider line
            let pad_x = self.s(36);
            let inner_l = card.left + pad_x;
            let inner_r = card.right - pad_x;
            let inner_w = inner_r - inner_l;
            let div_y = card.bottom - self.s(84);
            if self.step != Step::Installing {
                c.draw_rounded_rect(
                    inner_l as f32,
                    div_y as f32,
                    inner_w as f32,
                    1.0,
                    0.0,
                    Rgba::new(255, 200, 218, 24),
                    None,
                );
            }

            // Window caption buttons (Windows top-right OR authentic macOS traffic lights top-left!)
            let mac_group_hov = matches!(self.hover, Hit::WinClose | Hit::WinMin);
            if is_mac {
                // Draw subtle disabled 3rd traffic light (fixed-size installer window, authentic macOS)
                let gx = card.left as f32 + self.sf(22.0 + 44.0 + 10.0);
                let gy = card.top as f32 + self.sf(30.0);
                c.draw_circle_aa(gx, gy, self.sf(6.5), Rgba::new(255, 210, 224, 34));
                if self.step == Step::Installing {
                    let rx = card.left as f32 + self.sf(22.0 + 10.0);
                    c.draw_circle_aa(rx, gy, self.sf(6.5), Rgba::new(255, 210, 224, 34));
                }
            }
            for reg in &self.regions {
                let r = reg.rect;
                let rw = (r.right - r.left) as f32;
                let rh = (r.bottom - r.top) as f32;
                let cx = (r.left + r.right) as f32 * 0.5;
                let cy = (r.top + r.bottom) as f32 * 0.5;
                let hov = self.hover == reg.hit;
                match reg.hit {
                    Hit::WinMin => {
                        if is_mac {
                            let rad = self.sf(6.5);
                            if hov {
                                c.draw_circle_aa(cx, cy, rad + 2.5, Rgba::new(254, 188, 46, 58));
                            }
                            c.draw_circle_aa(cx, cy, rad, Rgba::rgb(254, 188, 46));
                            if mac_group_hov {
                                let d = rad * 0.46;
                                c.draw_line_aa(cx - d, cy, cx + d, cy, 1.5, Rgba::rgb(112, 70, 8));
                            }
                        } else {
                            if hov {
                                c.draw_rounded_rect(r.left as f32, r.top as f32, rw, rh, self.sf(8.0), Rgba::new(255, 255, 255, 22), None);
                            }
                            c.icon_minimize(cx, cy, self.sf(11.0), if hov { TEXT_PRIMARY } else { TEXT_MUTED });
                        }
                    }
                    Hit::WinClose => {
                        if is_mac {
                            let rad = self.sf(6.5);
                            if hov {
                                c.draw_circle_aa(cx, cy, rad + 2.5, Rgba::new(255, 95, 87, 68));
                            }
                            c.draw_circle_aa(cx, cy, rad, Rgba::rgb(255, 95, 87));
                            if mac_group_hov {
                                let d = rad * 0.36;
                                let gc = Rgba::rgb(78, 16, 14);
                                c.draw_line_aa(cx - d, cy - d, cx + d, cy + d, 1.5, gc);
                                c.draw_line_aa(cx + d, cy - d, cx - d, cy + d, 1.5, gc);
                            }
                        } else {
                            if hov {
                                c.draw_rounded_rect(r.left as f32, r.top as f32, rw, rh, self.sf(8.0), ACCENT_CRIMSON, None);
                            }
                            c.icon_close(cx, cy, self.sf(10.0), if hov { TEXT_PRIMARY } else { TEXT_MUTED });
                        }
                    }
                    _ => {}
                }
            }

            // Per-step custom vector/bitmap shapes
            match self.step {
                Step::Welcome => {
                    let float_y = (t * 1.9).sin() * self.sf(4.0);
                    let logo_sz = self.sf(84.0);
                    let lx = (self.width as f32 - logo_sz) * 0.5;
                    let ly = card.top as f32 + self.sf(50.0) + float_y;
                    c.fill_radial_glow(
                        lx + logo_sz * 0.5,
                        ly + logo_sz * 0.5,
                        self.sf(70.0),
                        self.sf(58.0),
                        ACCENT_CRIMSON.with_alpha(64),
                    );
                    if let Some(ref img) = self.logo {
                        c.draw_rgba_scaled(img, lx, ly, logo_sz, logo_sz);
                    }

                    // Side-by-side segmented containers: Language (left) & Window Buttons (right)
                    let col_gap = self.sf(14.0);
                    let seg_w = (inner_w as f32 - col_gap) * 0.5;
                    let seg_h = self.sf(42.0);
                    let seg_y = card.top as f32 + self.sf(252.0);
                    for seg_x in [inner_l as f32, inner_l as f32 + seg_w + col_gap] {
                        c.draw_rounded_rect(
                            seg_x,
                            seg_y,
                            seg_w,
                            seg_h,
                            self.sf(13.0),
                            Rgba::new(255, 255, 255, 11),
                            Some((Rgba::new(255, 200, 218, 34), 1.0)),
                        );
                    }

                    for reg in &self.regions {
                        let r = reg.rect;
                        let rw = (r.right - r.left) as f32;
                        let rh = (r.bottom - r.top) as f32;
                        let hov = self.hover == reg.hit;
                        match reg.hit {
                            Hit::LangRu | Hit::LangEn | Hit::StyleWin | Hit::StyleMac => {
                                let selected = (reg.hit == Hit::LangRu && self.lang == Lang::Ru)
                                    || (reg.hit == Hit::LangEn && self.lang == Lang::En)
                                    || (reg.hit == Hit::StyleWin
                                        && self.controls_style == WindowControlsStyle::Windows)
                                    || (reg.hit == Hit::StyleMac
                                        && self.controls_style == WindowControlsStyle::MacOs);
                                if selected {
                                    c.draw_rounded_hgrad(
                                        r.left as f32,
                                        r.top as f32,
                                        rw,
                                        rh,
                                        self.sf(9.5),
                                        ACCENT_BRIGHT.with_alpha(96),
                                        ACCENT_DEEP.with_alpha(128),
                                        Some((ACCENT_BRIGHT.with_alpha(190), 1.0)),
                                    );
                                } else if hov {
                                    c.draw_rounded_rect(
                                        r.left as f32,
                                        r.top as f32,
                                        rw,
                                        rh,
                                        self.sf(9.5),
                                        Rgba::new(255, 255, 255, 16),
                                        None,
                                    );
                                }
                                // Miniature 3-dot macOS traffic light preview inside macOS button
                                if reg.hit == Hit::StyleMac {
                                    let dy = (r.top + r.bottom) as f32 * 0.5;
                                    let dx = r.left as f32 + self.sf(17.0);
                                    let sp = self.sf(9.0);
                                    let dr = self.sf(3.0);
                                    c.draw_circle_aa(dx, dy, dr, Rgba::rgb(255, 95, 87));
                                    c.draw_circle_aa(dx + sp, dy, dr, Rgba::rgb(254, 188, 46));
                                    c.draw_circle_aa(dx + sp * 2.0, dy, dr, Rgba::rgb(40, 200, 64));
                                }
                            }
                            Hit::BtnPrimary => {
                                c.draw_rounded_hgrad(
                                    r.left as f32,
                                    r.top as f32,
                                    rw,
                                    rh,
                                    self.sf(12.0),
                                    if hov { ACCENT_GLOW } else { ACCENT_BRIGHT },
                                    if hov { ACCENT_CRIMSON } else { ACCENT_DEEP },
                                    Some((ACCENT_GLOW.with_alpha(120), 1.0)),
                                );
                            }
                            _ => {}
                        }
                    }

                    // 3 Mini Feature Glass Cards
                    let f_gap = self.sf(10.0);
                    let f_w = (inner_w as f32 - f_gap * 2.0) / 3.0;
                    let f_h = self.sf(58.0);
                    let f_y = card.top as f32 + self.sf(320.0);
                    for i in 0..3 {
                        let fx = inner_l as f32 + i as f32 * (f_w + f_gap);
                        c.draw_rounded_rect(
                            fx,
                            f_y,
                            f_w,
                            f_h,
                            self.sf(13.0),
                            Rgba::new(255, 255, 255, 10),
                            Some((Rgba::new(255, 200, 218, 24), 1.0)),
                        );
                    }
                }
                Step::Options => {
                    for reg in &self.regions {
                        let r = reg.rect;
                        let rw = (r.right - r.left) as f32;
                        let rh = (r.bottom - r.top) as f32;
                        let hov = self.hover == reg.hit;
                        match reg.hit {
                            Hit::ToggleDesktop | Hit::ToggleStartMenu | Hit::ToggleLaunch => {
                                let (on, anim) = match reg.hit {
                                    Hit::ToggleDesktop => (self.desktop_shortcut, self.anim_desktop),
                                    Hit::ToggleStartMenu => (self.start_menu_shortcut, self.anim_start),
                                    _ => (self.launch_after, self.anim_launch),
                                };
                                let fill = if hov {
                                    Rgba::new(255, 200, 220, 20)
                                } else {
                                    Rgba::new(255, 255, 255, 10)
                                };
                                let brd = if on {
                                    ACCENT_BRIGHT.with_alpha(if hov { 150 } else { 85 })
                                } else {
                                    Rgba::new(255, 200, 218, 26)
                                };
                                c.draw_rounded_rect(
                                    r.left as f32,
                                    r.top as f32,
                                    rw,
                                    rh,
                                    self.sf(14.0),
                                    fill,
                                    Some((brd, 1.0)),
                                );

                                // Left icon pill
                                let icx = r.left as f32 + self.sf(28.0);
                                let icy = (r.top + r.bottom) as f32 * 0.5;
                                c.draw_circle_aa(
                                    icx,
                                    icy,
                                    self.sf(16.0),
                                    if on { ACCENT_CRIMSON.with_alpha(46) } else { Rgba::new(255, 255, 255, 14) },
                                );
                                let ic = if on { ACCENT_GLOW } else { TEXT_MUTED };
                                match reg.hit {
                                    Hit::ToggleDesktop => c.icon_desktop(icx, icy, self.sf(16.0), ic),
                                    Hit::ToggleStartMenu => c.icon_start_grid(icx, icy, self.sf(15.0), ic),
                                    _ => c.icon_play(icx, icy, self.sf(15.0), ic),
                                }

                                // Animated sliding toggle switch on the right
                                let tw = self.sf(44.0);
                                let th = self.sf(24.0);
                                let tx = r.right as f32 - self.sf(16.0) - tw;
                                let ty = icy - th * 0.5;
                                c.draw_toggle(tx, ty, tw, th, anim);
                            }
                            Hit::BrowseDir => {
                                // Draw the enclosing folder path input field first
                                let dir_r = RECT {
                                    left: inner_l,
                                    top: r.top - self.s(5),
                                    right: inner_r,
                                    bottom: r.bottom + self.s(5),
                                };
                                c.draw_rounded_rect(
                                    dir_r.left as f32,
                                    dir_r.top as f32,
                                    (dir_r.right - dir_r.left) as f32,
                                    (dir_r.bottom - dir_r.top) as f32,
                                    self.sf(12.0),
                                    Rgba::new(12, 6, 10, 175),
                                    Some((Rgba::new(255, 200, 218, 34), 1.0)),
                                );
                                c.draw_rounded_rect(
                                    r.left as f32,
                                    r.top as f32,
                                    rw,
                                    rh,
                                    self.sf(8.0),
                                    if hov { ACCENT_CRIMSON.with_alpha(75) } else { Rgba::new(255, 255, 255, 18) },
                                    Some((if hov { ACCENT_BRIGHT } else { Rgba::new(255, 200, 218, 34) }, 1.0)),
                                );
                            }
                            Hit::BtnBack => {
                                c.draw_rounded_rect(
                                    r.left as f32,
                                    r.top as f32,
                                    rw,
                                    rh,
                                    self.sf(11.0),
                                    if hov { Rgba::new(255, 255, 255, 28) } else { Rgba::new(255, 255, 255, 14) },
                                    Some((Rgba::new(255, 200, 218, 34), 1.0)),
                                );
                            }
                            Hit::BtnPrimary => {
                                c.draw_rounded_hgrad(
                                    r.left as f32,
                                    r.top as f32,
                                    rw,
                                    rh,
                                    self.sf(12.0),
                                    if hov { ACCENT_GLOW } else { ACCENT_BRIGHT },
                                    if hov { ACCENT_CRIMSON } else { ACCENT_DEEP },
                                    Some((ACCENT_GLOW.with_alpha(120), 1.0)),
                                );
                            }
                            _ => {}
                        }
                    }
                }
                Step::Installing => {
                    let cx = self.width as f32 * 0.5;
                    let cy = card.top as f32 + self.sf(146.0);
                    c.fill_radial_glow(cx, cy, self.sf(90.0), self.sf(74.0), ACCENT_CRIMSON.with_alpha(64));
                    c.draw_spinner(cx, cy, self.sf(54.0), self.spin_phase);
                    let logo_sz = self.sf(76.0);
                    if let Some(ref img) = self.logo {
                        c.draw_rgba_scaled(img, cx - logo_sz * 0.5, cy - logo_sz * 0.5, logo_sz, logo_sz);
                    }

                    // Shimmering progress bar
                    let bar_w = inner_w as f32 - self.sf(40.0);
                    let bar_x = (self.width as f32 - bar_w) * 0.5;
                    let bar_y = card.top as f32 + self.sf(324.0);
                    c.draw_shimmer_progress(
                        bar_x,
                        bar_y,
                        bar_w,
                        self.sf(10.0),
                        self.display_prog,
                        self.shimmer_phase,
                    );
                }
                Step::Complete => {
                    let cx = self.width as f32 * 0.5;
                    let cy = card.top as f32 + self.sf(116.0);
                    let ok = self.install_error.is_none();
                    c.fill_radial_glow(
                        cx,
                        cy,
                        self.sf(84.0),
                        self.sf(68.0),
                        if ok { OK_GREEN.with_alpha(52) } else { ACCENT_CRIMSON.with_alpha(72) },
                    );
                    if let Some(ref img) = self.logo {
                        let logo_sz = self.sf(76.0);
                        c.draw_rgba_scaled(img, cx - logo_sz * 0.5, cy - logo_sz * 0.5, logo_sz, logo_sz);
                    }
                    // Success badge tucked at bottom-right of logo
                    let bx = cx + self.sf(28.0);
                    let by = cy + self.sf(26.0);
                    c.draw_circle_aa(bx, by, self.sf(16.0), if ok { OK_GREEN } else { ACCENT_CRIMSON });
                    if ok {
                        c.icon_check(bx, by, self.sf(15.0), Rgba::rgb(9, 24, 18));
                    } else {
                        c.icon_close(bx, by, self.sf(13.0), TEXT_PRIMARY);
                    }

                    // Summary glass box
                    let box_y = card.top as f32 + self.sf(246.0);
                    let box_h = self.sf(110.0);
                    c.draw_rounded_rect(
                        inner_l as f32,
                        box_y,
                        inner_w as f32,
                        box_h,
                        self.sf(14.0),
                        Rgba::new(255, 255, 255, 10),
                        Some((Rgba::new(255, 200, 218, 28), 1.0)),
                    );

                    for reg in &self.regions {
                        let r = reg.rect;
                        let rw = (r.right - r.left) as f32;
                        let rh = (r.bottom - r.top) as f32;
                        let hov = self.hover == reg.hit;
                        match reg.hit {
                            Hit::BtnFinishOnly => {
                                c.draw_rounded_rect(
                                    r.left as f32,
                                    r.top as f32,
                                    rw,
                                    rh,
                                    self.sf(11.0),
                                    if hov { Rgba::new(255, 255, 255, 28) } else { Rgba::new(255, 255, 255, 14) },
                                    Some((Rgba::new(255, 200, 218, 34), 1.0)),
                                );
                            }
                            Hit::BtnPrimary => {
                                c.draw_rounded_hgrad(
                                    r.left as f32,
                                    r.top as f32,
                                    rw,
                                    rh,
                                    self.sf(12.0),
                                    if hov { ACCENT_GLOW } else { ACCENT_BRIGHT },
                                    if hov { ACCENT_CRIMSON } else { ACCENT_DEEP },
                                    Some((ACCENT_GLOW.with_alpha(120), 1.0)),
                                );
                            }
                            _ => {}
                        }
                    }
                }
            }

            c.blit_to_hdc(mem_dc);

            // ---------------- ClearType Text Overlay ----------------
            let _ = SetBkMode(mem_dc, TRANSPARENT);
            let l = self.lang;

            match self.step {
                Step::Welcome => {
                    SelectObject(mem_dc, self.font_title.into());
                    SetTextColor(mem_dc, TEXT_PRIMARY.to_colorref());
                    draw_text(
                        mem_dc,
                        l.pick("Установщик Crimson Browser", "Crimson Browser Setup"),
                        RECT {
                            left: inner_l,
                            top: card.top + self.s(144),
                            right: inner_r,
                            bottom: card.top + self.s(186),
                        },
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );

                    SelectObject(mem_dc, self.font_sub.into());
                    SetTextColor(mem_dc, TEXT_SEC.to_colorref());
                    draw_text(
                        mem_dc,
                        l.pick(
                            "Быстрый нативный браузер на Rust и Chromium 158 без WebView2",
                            "Fast native browser built in Rust & Chromium 158 — zero WebView2",
                        ),
                        RECT {
                            left: inner_l,
                            top: card.top + self.s(184),
                            right: inner_r,
                            bottom: card.top + self.s(216),
                        },
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );

                    let col_gap = self.s(14);
                    let seg_w = (inner_w - col_gap) / 2;
                    SelectObject(mem_dc, self.font_small.into());
                    SetTextColor(mem_dc, TEXT_MUTED.to_colorref());
                    draw_text(
                        mem_dc,
                        l.pick("ЯЗЫК / LANGUAGE", "LANGUAGE / ЯЗЫК"),
                        RECT {
                            left: inner_l,
                            top: card.top + self.s(228),
                            right: inner_l + seg_w,
                            bottom: card.top + self.s(248),
                        },
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );
                    draw_text(
                        mem_dc,
                        l.pick("КНОПКИ ОКНА / WINDOW BUTTONS", "WINDOW CONTROL BUTTONS"),
                        RECT {
                            left: inner_l + seg_w + col_gap,
                            top: card.top + self.s(228),
                            right: inner_r,
                            bottom: card.top + self.s(248),
                        },
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );

                    for reg in &self.regions {
                        match reg.hit {
                            Hit::LangRu => {
                                SelectObject(mem_dc, self.font_bold.into());
                                SetTextColor(
                                    mem_dc,
                                    if self.lang == Lang::Ru {
                                        TEXT_PRIMARY.to_colorref()
                                    } else {
                                        TEXT_SEC.to_colorref()
                                    },
                                );
                                draw_text(mem_dc, "RU  Русский", reg.rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                            }
                            Hit::LangEn => {
                                SelectObject(mem_dc, self.font_bold.into());
                                SetTextColor(
                                    mem_dc,
                                    if self.lang == Lang::En {
                                        TEXT_PRIMARY.to_colorref()
                                    } else {
                                        TEXT_SEC.to_colorref()
                                    },
                                );
                                draw_text(mem_dc, "EN  English", reg.rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                            }
                            Hit::StyleWin => {
                                SelectObject(mem_dc, self.font_bold.into());
                                SetTextColor(
                                    mem_dc,
                                    if self.controls_style == WindowControlsStyle::Windows {
                                        TEXT_PRIMARY.to_colorref()
                                    } else {
                                        TEXT_SEC.to_colorref()
                                    },
                                );
                                draw_text(mem_dc, "Windows", reg.rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                            }
                            Hit::StyleMac => {
                                SelectObject(mem_dc, self.font_bold.into());
                                SetTextColor(
                                    mem_dc,
                                    if self.controls_style == WindowControlsStyle::MacOs {
                                        TEXT_PRIMARY.to_colorref()
                                    } else {
                                        TEXT_SEC.to_colorref()
                                    },
                                );
                                let mr = RECT {
                                    left: reg.rect.left + self.s(36),
                                    top: reg.rect.top,
                                    right: reg.rect.right - self.s(6),
                                    bottom: reg.rect.bottom,
                                };
                                draw_text(mem_dc, "macOS", mr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                            }
                            Hit::BtnPrimary => {
                                SelectObject(mem_dc, self.font_bold.into());
                                SetTextColor(mem_dc, TEXT_PRIMARY.to_colorref());
                                draw_text(
                                    mem_dc,
                                    l.pick("Продолжить  →", "Continue  →"),
                                    reg.rect,
                                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                                );
                            }
                            _ => {}
                        }
                    }

                    // 3 Feature cards text
                    let f_gap = self.s(10);
                    let f_w = (inner_w - f_gap * 2) / 3;
                    let f_y = card.top + self.s(320);
                    let feats = [
                        ("Chromium 158", l.pick("Полный GPU-движок", "Full GPU Engine")),
                        ("Crimson Shield", l.pick("Защита от рекламы", "Built-in Ad Blocker")),
                        ("Rust Native", l.pick("Без WebView2", "Zero WebView2")),
                    ];
                    for (i, (title, sub)) in feats.iter().enumerate() {
                        let fx = inner_l + i as i32 * (f_w + f_gap);
                        SelectObject(mem_dc, self.font_bold.into());
                        SetTextColor(mem_dc, TEXT_PRIMARY.to_colorref());
                        draw_text(
                            mem_dc,
                            title,
                            RECT {
                                left: fx + self.s(6),
                                top: f_y + self.s(10),
                                right: fx + f_w - self.s(6),
                                bottom: f_y + self.s(30),
                            },
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                        );
                        SelectObject(mem_dc, self.font_small.into());
                        SetTextColor(mem_dc, TEXT_MUTED.to_colorref());
                        draw_text(
                            mem_dc,
                            sub,
                            RECT {
                                left: fx + self.s(6),
                                top: f_y + self.s(31),
                                right: fx + f_w - self.s(6),
                                bottom: f_y + self.s(49),
                            },
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                        );
                    }

                    // Footer step label
                    SelectObject(mem_dc, self.font_small.into());
                    SetTextColor(mem_dc, TEXT_MUTED.to_colorref());
                    draw_text(
                        mem_dc,
                        l.pick("Шаг 1 из 3  •  v1.0.0", "Step 1 of 3  •  v1.0.0"),
                        RECT {
                            left: inner_l,
                            top: card.bottom - self.s(68),
                            right: inner_l + self.s(220),
                            bottom: card.bottom - self.s(28),
                        },
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                    );
                }
                Step::Options => {
                    SelectObject(mem_dc, self.font_title.into());
                    SetTextColor(mem_dc, TEXT_PRIMARY.to_colorref());
                    draw_text(
                        mem_dc,
                        l.pick("Параметры установки", "Installation Options"),
                        RECT {
                            left: inner_l,
                            top: card.top + self.s(54),
                            right: inner_r,
                            bottom: card.top + self.s(92),
                        },
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                    );
                    SelectObject(mem_dc, self.font_small.into());
                    SetTextColor(mem_dc, TEXT_SEC.to_colorref());
                    draw_text(
                        mem_dc,
                        l.pick(
                            "Выберите нужные ярлыки и папку для установки Crimson Browser",
                            "Choose shortcuts and installation directory for Crimson Browser",
                        ),
                        RECT {
                            left: inner_l,
                            top: card.top + self.s(90),
                            right: inner_r,
                            bottom: card.top + self.s(112),
                        },
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                    );

                    for reg in &self.regions {
                        let r = reg.rect;
                        match reg.hit {
                            Hit::ToggleDesktop | Hit::ToggleStartMenu | Hit::ToggleLaunch => {
                                let (title, sub) = match reg.hit {
                                    Hit::ToggleDesktop => (
                                        l.pick("Создать ярлык на рабочем столе", "Create Desktop shortcut"),
                                        l.pick("Быстрый запуск Crimson Browser прямо с рабочего стола", "Quickly launch Crimson Browser from your Desktop"),
                                    ),
                                    Hit::ToggleStartMenu => (
                                        l.pick("Добавить в меню «Пуск»", "Add to Start Menu"),
                                        l.pick("Закрепить ярлык в списке программ Windows", "Add Crimson Browser to your Windows Start Menu"),
                                    ),
                                    _ => (
                                        l.pick("Запустить браузер после установки", "Launch Crimson Browser after install"),
                                        l.pick("Сразу открыть экран приветствия на выбранном языке", "Open the welcome screen immediately in your chosen language"),
                                    ),
                                };
                                SelectObject(mem_dc, self.font_bold.into());
                                SetTextColor(mem_dc, TEXT_PRIMARY.to_colorref());
                                draw_text(
                                    mem_dc,
                                    title,
                                    RECT {
                                        left: r.left + self.s(54),
                                        top: r.top + self.s(9),
                                        right: r.right - self.s(74),
                                        bottom: r.top + self.s(29),
                                    },
                                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                                );
                                SelectObject(mem_dc, self.font_small.into());
                                SetTextColor(mem_dc, TEXT_MUTED.to_colorref());
                                draw_text(
                                    mem_dc,
                                    sub,
                                    RECT {
                                        left: r.left + self.s(54),
                                        top: r.top + self.s(29),
                                        right: r.right - self.s(74),
                                        bottom: r.bottom - self.s(8),
                                    },
                                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                                );
                            }
                            Hit::BrowseDir => {
                                SelectObject(mem_dc, self.font_small.into());
                                SetTextColor(mem_dc, TEXT_MUTED.to_colorref());
                                draw_text(
                                    mem_dc,
                                    l.pick("ПАПКА УСТАНОВКИ", "INSTALL LOCATION"),
                                    RECT {
                                        left: inner_l + self.s(2),
                                        top: r.top - self.s(26),
                                        right: inner_r,
                                        bottom: r.top - self.s(7),
                                    },
                                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                                );

                                SelectObject(mem_dc, self.font_body.into());
                                SetTextColor(mem_dc, TEXT_SEC.to_colorref());
                                let path_str = self.install_dir.to_string_lossy();
                                draw_text(
                                    mem_dc,
                                    &path_str,
                                    RECT {
                                        left: inner_l + self.s(14),
                                        top: r.top - self.s(5),
                                        right: r.left - self.s(10),
                                        bottom: r.bottom + self.s(5),
                                    },
                                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_PATH_ELLIPSIS,
                                );

                                SelectObject(mem_dc, self.font_bold.into());
                                SetTextColor(mem_dc, TEXT_PRIMARY.to_colorref());
                                draw_text(
                                    mem_dc,
                                    l.pick("Обзор...", "Browse..."),
                                    r,
                                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                                );
                            }
                            Hit::BtnBack => {
                                SelectObject(mem_dc, self.font_bold.into());
                                SetTextColor(mem_dc, TEXT_SEC.to_colorref());
                                draw_text(mem_dc, l.pick("←  Назад", "←  Back"), r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                            }
                            Hit::BtnPrimary => {
                                SelectObject(mem_dc, self.font_bold.into());
                                SetTextColor(mem_dc, TEXT_PRIMARY.to_colorref());
                                draw_text(
                                    mem_dc,
                                    l.pick("Установить Crimson  →", "Install Crimson  →"),
                                    r,
                                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                                );
                            }
                            _ => {}
                        }
                    }
                }
                Step::Installing => {
                    let pct = (self.display_prog * 100.0).round().clamp(0.0, 100.0) as i32;
                    let status = self
                        .progress
                        .lock()
                        .ok()
                        .map(|g| g.status.clone())
                        .unwrap_or_default();

                    SelectObject(mem_dc, self.font_title.into());
                    SetTextColor(mem_dc, TEXT_PRIMARY.to_colorref());
                    draw_text(
                        mem_dc,
                        l.pick("Установка Crimson Browser...", "Installing Crimson Browser..."),
                        RECT {
                            left: inner_l,
                            top: card.top + self.s(226),
                            right: inner_r,
                            bottom: card.top + self.s(264),
                        },
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );

                    SelectObject(mem_dc, self.font_big_pct.into());
                    SetTextColor(mem_dc, ACCENT_GLOW.to_colorref());
                    draw_text(
                        mem_dc,
                        &format!("{pct}%"),
                        RECT {
                            left: inner_l,
                            top: card.top + self.s(270),
                            right: inner_r,
                            bottom: card.top + self.s(314),
                        },
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );

                    SelectObject(mem_dc, self.font_small.into());
                    SetTextColor(mem_dc, TEXT_SEC.to_colorref());
                    draw_text(
                        mem_dc,
                        &status,
                        RECT {
                            left: inner_l + self.s(20),
                            top: card.top + self.s(348),
                            right: inner_r - self.s(20),
                            bottom: card.top + self.s(374),
                        },
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                }
                Step::Complete => {
                    let ok = self.install_error.is_none();
                    SelectObject(mem_dc, self.font_title.into());
                    SetTextColor(mem_dc, TEXT_PRIMARY.to_colorref());
                    draw_text(
                        mem_dc,
                        if ok {
                            l.pick("Crimson Browser установлен!", "Crimson Browser is Ready!")
                        } else {
                            l.pick("Ошибка установки", "Installation Failed")
                        },
                        RECT {
                            left: inner_l,
                            top: card.top + self.s(174),
                            right: inner_r,
                            bottom: card.top + self.s(214),
                        },
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );

                    SelectObject(mem_dc, self.font_sub.into());
                    SetTextColor(mem_dc, TEXT_SEC.to_colorref());
                    draw_text(
                        mem_dc,
                        if ok {
                            l.pick(
                                "Всё готово к работе. Приятного сёрфинга!",
                                "Everything is set up and ready to launch.",
                            )
                        } else {
                            l.pick(
                                "Не удалось завершить распаковку файлов.",
                                "Could not finish extracting browser files.",
                            )
                        },
                        RECT {
                            left: inner_l,
                            top: card.top + self.s(210),
                            right: inner_r,
                            bottom: card.top + self.s(236),
                        },
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );

                    let box_y = card.top + self.s(246);
                    if let Some(ref err) = self.install_error {
                        SelectObject(mem_dc, self.font_body.into());
                        SetTextColor(mem_dc, ACCENT_GLOW.to_colorref());
                        draw_text(
                            mem_dc,
                            err,
                            RECT {
                                left: inner_l + self.s(18),
                                top: box_y + self.s(14),
                                right: inner_r - self.s(18),
                                bottom: box_y + self.s(96),
                            },
                            DT_LEFT | DT_WORDBREAK,
                        );
                    } else {
                        let line1 = format!(
                            "{}  {}",
                            l.pick("Папка:", "Folder:"),
                            self.install_dir.display()
                        );
                        let line2 = if self.desktop_shortcut {
                            l.pick("•  Ярлык на рабочем столе создан", "•  Desktop shortcut created")
                        } else {
                            l.pick("•  Без ярлыка на рабочем столе", "•  Desktop shortcut skipped")
                        };
                        let line3 = format!(
                            "•  {} {}   •   {} {}",
                            l.pick("Язык:", "Language:"),
                            if self.lang == Lang::En { "English" } else { "Русский" },
                            l.pick("Кнопки:", "Buttons:"),
                            if self.controls_style == WindowControlsStyle::MacOs { "macOS" } else { "Windows" }
                        );

                        SelectObject(mem_dc, self.font_body.into());
                        SetTextColor(mem_dc, TEXT_PRIMARY.to_colorref());
                        draw_text(
                            mem_dc,
                            &line1,
                            RECT {
                                left: inner_l + self.s(18),
                                top: box_y + self.s(14),
                                right: inner_r - self.s(18),
                                bottom: box_y + self.s(40),
                            },
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_PATH_ELLIPSIS,
                        );
                        SelectObject(mem_dc, self.font_small.into());
                        SetTextColor(mem_dc, TEXT_SEC.to_colorref());
                        draw_text(
                            mem_dc,
                            line2,
                            RECT {
                                left: inner_l + self.s(18),
                                top: box_y + self.s(44),
                                right: inner_r - self.s(18),
                                bottom: box_y + self.s(68),
                            },
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                        );
                        draw_text(
                            mem_dc,
                            &line3,
                            RECT {
                                left: inner_l + self.s(18),
                                top: box_y + self.s(70),
                                right: inner_r - self.s(18),
                                bottom: box_y + self.s(94),
                            },
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                        );
                    }

                    for reg in &self.regions {
                        match reg.hit {
                            Hit::BtnFinishOnly => {
                                SelectObject(mem_dc, self.font_bold.into());
                                SetTextColor(mem_dc, TEXT_SEC.to_colorref());
                                draw_text(
                                    mem_dc,
                                    l.pick("Закрыть", "Close"),
                                    reg.rect,
                                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                                );
                            }
                            Hit::BtnPrimary => {
                                SelectObject(mem_dc, self.font_bold.into());
                                SetTextColor(mem_dc, TEXT_PRIMARY.to_colorref());
                                let label = if !ok {
                                    l.pick("Закрыть", "Close")
                                } else if self.launch_after {
                                    l.pick("Запустить Crimson Browser  →", "Launch Crimson Browser  →")
                                } else {
                                    l.pick("Готово", "Finish")
                                };
                                draw_text(mem_dc, label, reg.rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                            }
                            _ => {}
                        }
                    }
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

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_NCHITTEST => {
            let mut pt = POINT {
                x: (lparam.0 & 0xFFFF) as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            let _ = ScreenToClient(hwnd, &mut pt);
            let mut drag = false;
            APP.with(|cell| {
                if let Ok(g) = cell.try_borrow() {
                    if let Some(app) = g.as_ref() {
                        drag = app.hit_test(pt.x, pt.y) == Hit::None;
                    }
                }
            });
            return LRESULT(if drag { HTCAPTION } else { HTCLIENT } as isize);
        }
        WM_PAINT => {
            APP.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(app) = g.as_mut() {
                        app.paint();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_TIMER => {
            if wparam.0 == TIMER_ANIM {
                APP.with(|cell| {
                    if let Ok(mut g) = cell.try_borrow_mut() {
                        if let Some(app) = g.as_mut() {
                            app.tick();
                        }
                    }
                });
                return LRESULT(0);
            }
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            APP.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(app) = g.as_mut() {
                        if !app.tracking {
                            let mut tme = TRACKMOUSEEVENT {
                                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                                dwFlags: TME_LEAVE,
                                hwndTrack: hwnd,
                                dwHoverTime: 0,
                            };
                            let _ = TrackMouseEvent(&mut tme);
                            app.tracking = true;
                        }
                        app.hover = app.hit_test(x, y);
                    }
                }
            });
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            APP.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(app) = g.as_mut() {
                        app.tracking = false;
                        app.hover = Hit::None;
                    }
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            APP.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(app) = g.as_mut() {
                        app.on_click(x, y);
                    }
                }
            });
            return LRESULT(0);
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                let mut hand = false;
                APP.with(|cell| {
                    if let Ok(g) = cell.try_borrow() {
                        if let Some(app) = g.as_ref() {
                            hand = app.hover != Hit::None;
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
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                let mut can_close = false;
                APP.with(|cell| {
                    if let Ok(g) = cell.try_borrow() {
                        if let Some(app) = g.as_ref() {
                            can_close = app.step != Step::Installing;
                        }
                    }
                });
                if can_close {
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                return LRESULT(0);
            } else if vk == VK_RETURN.0 {
                APP.with(|cell| {
                    if let Ok(mut g) = cell.try_borrow_mut() {
                        if let Some(app) = g.as_mut() {
                            if let Some(r) = app.regions.iter().find(|r| r.hit == Hit::BtnPrimary) {
                                let cx = (r.rect.left + r.rect.right) / 2;
                                let cy = (r.rect.top + r.rect.bottom) / 2;
                                app.on_click(cx, cy);
                            }
                        }
                    }
                });
                return LRESULT(0);
            }
        }
        WM_DESTROY => {
            let _ = KillTimer(Some(hwnd), TIMER_ANIM);
            APP.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(app) = g.take() {
                        let _ = DeleteObject(app.font_title.into());
                        let _ = DeleteObject(app.font_sub.into());
                        let _ = DeleteObject(app.font_body.into());
                        let _ = DeleteObject(app.font_bold.into());
                        let _ = DeleteObject(app.font_small.into());
                        let _ = DeleteObject(app.font_big_pct.into());
                    }
                }
            });
            PostQuitMessage(0);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn create_fonts(dpi: u32) -> (HFONT, HFONT, HFONT, HFONT, HFONT, HFONT) {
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
        make(18, FW_BOLD.0 as i32),
        make(10, FW_NORMAL.0 as i32),
        make(9, FW_NORMAL.0 as i32),
        make(10, FW_SEMIBOLD.0 as i32),
        make(8, FW_NORMAL.0 as i32),
        make(22, FW_BOLD.0 as i32),
    )
}

unsafe fn draw_text(hdc: HDC, text: &str, mut rect: RECT, flags: DRAW_TEXT_FORMAT) {
    let mut wide: Vec<u16> = OsStr::new(text).encode_wide().collect();
    if wide.is_empty() {
        return;
    }
    let _ = DrawTextW(hdc, &mut wide, &mut rect, flags | DT_NOPREFIX);
}
