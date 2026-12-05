use crate::adblock::extract_web_host;
use crate::cef_engine::{
    create_tab_browser, inject_cookies_into_cef, open_devtools_window, trigger_image_action,
    write_image_to_clipboard, BrowserEvent, BrowserShortcut, EventBus, ImageActionMode,
};
use crate::config::{
    internal_page_title, resolve_omnibox_input, APP_NAME, URL_BOOKMARKS, URL_EXTENSIONS,
    URL_HISTORY, URL_NEWTAB, URL_SETTINGS, URL_WELCOME,
};
use crate::storage::{BrowserStore, UiCommand};
use crate::ui::canvas::{decode_crimson_logo_bgra, lerp_rgba, PixelCanvas};
use crate::ui::context_menu::{
    build_tab_menu_items, build_toolbar_menu_items, ContextMenuAction, CrimsonContextMenu,
};
use crate::ui::downloads_island::DownloadsIsland;
use crate::ui::omnibox_popup::{build_suggestions, OmniboxPopup, SuggestionKind};
use crate::ui::shield_island::ShieldIsland;
use crate::ui::theme::*;
use crate::ui::{WM_CRIMSON_COMMAND, WM_CRIMSON_EVENT};
use cef::{
    CefString, ImplBrowser, ImplBrowserHost, ImplFrame, Rect as CefRect, ZoomCommand,
};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Arc;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_BORDER_COLOR,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Controls::{EM_SETSEL, MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE,
    TRACKMOUSEEVENT, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const ID_OMNIBOX: usize = 1001;
const ID_FINDBOX: usize = 1002;
const CF_UNICODETEXT_VAL: u32 = 13;
const TIMER_CHROME_ANIM: usize = 42;

static OMNIBOX_BRUSH_RAW: AtomicIsize = AtomicIsize::new(0);
static FINDBOX_BRUSH_RAW: AtomicIsize = AtomicIsize::new(0);
static OMNIBOX_ORIG_PROC: AtomicIsize = AtomicIsize::new(0);
static FINDBOX_ORIG_PROC: AtomicIsize = AtomicIsize::new(0);
static MAIN_HWND_RAW: AtomicIsize = AtomicIsize::new(0);
static SUPPRESS_OMNI_CHANGE: AtomicBool = AtomicBool::new(false);

thread_local! {
    static SHELL: RefCell<Option<BrowserShell>> = const { RefCell::new(None) };
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum HitTarget {
    None,
    WinMin,
    WinMax,
    WinClose,
    Tab(usize),
    TabMute(usize),
    TabClose(usize),
    NewTab,
    Back,
    Forward,
    ReloadStop,
    Omnibox,
    BookmarkStar,
    AdBlock,
    ZoomBadge,
    IncognitoBtn,
    SplitViewBtn,
    ScreenshotBtn,
    ExtensionsBtn,
    Downloads,
    HistoryPage,
    DevTools,
    MenuSettings,
    BookmarkBarItem(usize),
    SplitDivider,
    FindPrev,
    FindNext,
    FindClose,
}

#[derive(Clone)]
struct HitRegion {
    rect: RECT,
    target: HitTarget,
}

struct Tab {
    id: u64,
    title: String,
    url: String,
    is_loading: bool,
    progress: f64,
    display_progress: f32,
    progress_alpha: f32,
    open_anim: f32,
    can_go_back: bool,
    can_go_forward: bool,
    pinned: bool,
    is_muted: bool,
    favicon: Option<(u32, u32, Vec<u8>)>,
    blocked_on_tab: u64,
    zoom_percent: i32,
    browser: Option<cef::Browser>,
}

impl Tab {
    fn new(id: u64, url: String, start_expanded: bool, en: bool) -> Self {
        let title = internal_page_title(&url, en)
            .map(|s| s.replace(" — Crimson", ""))
            .unwrap_or_else(|| {
                if en {
                    "New Tab".to_string()
                } else {
                    "Новая вкладка".to_string()
                }
            });
        Self {
            id,
            title,
            url,
            is_loading: true,
            progress: 0.14,
            display_progress: 0.08,
            progress_alpha: 1.0,
            open_anim: if start_expanded { 1.0 } else { 0.08 },
            can_go_back: false,
            can_go_forward: false,
            pinned: false,
            is_muted: false,
            favicon: None,
            blocked_on_tab: 0,
            zoom_percent: 100,
            browser: None,
        }
    }

    fn browser_hwnd(&self) -> Option<HWND> {
        let b = self.browser.as_ref()?;
        let host = b.host()?;
        let raw = host.window_handle();
        if raw.0.is_null() {
            None
        } else {
            Some(HWND(raw.0 as *mut _))
        }
    }
}

pub struct BrowserShell {
    hwnd: HWND,
    omnibox_hwnd: HWND,
    findbox_hwnd: HWND,
    dpi: u32,
    width: i32,
    height: i32,
    store: Arc<BrowserStore>,
    bus: Arc<EventBus>,
    tabs: Vec<Tab>,
    active_tab: usize,
    next_tab_id: u64,
    hover_target: HitTarget,
    hit_regions: Vec<HitRegion>,
    omnibox_rect: RECT,
    omnibox_focused: bool,
    omnibox_focus_anim: f32,
    hover_anim: f32,
    active_pill_x: f32,
    active_pill_w: f32,
    pill_anim_init: bool,
    dragging_tab: Option<usize>,
    drag_start_x: i32,
    drag_active: bool,
    split_tab_id: Option<u64>,
    split_ratio: f32,
    dragging_split: bool,
    logo_bgra: Option<(u32, u32, Vec<u8>)>,
    spin_phase: f32,
    shimmer_phase: f32,
    anim_timer_running: bool,
    find_open: bool,
    find_query: String,
    find_count: i32,
    find_active: i32,
    is_fullscreen: bool,
    saved_placement: WINDOWPLACEMENT,
    saved_style: isize,
    closing: bool,
    tracking_mouse: bool,
    font_ui: HFONT,
    font_ui_bold: HFONT,
    font_small: HFONT,
    font_omnibox: HFONT,
}

impl BrowserShell {
    pub fn create_and_show(store: Arc<BrowserStore>, bus: Arc<EventBus>) -> Result<(), String> {
        unsafe {
            let hinstance: HINSTANCE = GetModuleHandleW(None)
                .map_err(|e| format!("GetModuleHandleW failed: {e}"))?
                .into();

            let class_name = w!("CrimsonBrowserMainWindow");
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
                style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
                lpfnWndProc: Some(main_wnd_proc),
                hInstance: hinstance,
                hIcon: icon,
                hIconSm: icon,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hbrBackground: HBRUSH(std::ptr::null_mut()),
                lpszClassName: class_name,
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let omni_br = CreateSolidBrush(BG_OMNIBOX.to_colorref());
            let find_br = CreateSolidBrush(BG_OMNIBOX.to_colorref());
            OMNIBOX_BRUSH_RAW.store(omni_br.0 as isize, Ordering::Relaxed);
            FINDBOX_BRUSH_RAW.store(find_br.0 as isize, Ordering::Relaxed);

            // Calculate spacious centered initial window size (88% of screen work area)
            let mut work = RECT::default();
            let has_work = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut work as *mut RECT as *mut _),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok();
            let (win_x, win_y, win_w, win_h) = if has_work && (work.right - work.left) > 800 {
                let sw = work.right - work.left;
                let sh = work.bottom - work.top;
                let w = ((sw as f64 * 0.88) as i32).clamp(1280.min(sw), sw);
                let h = ((sh as f64 * 0.90) as i32).clamp(820.min(sh), sh);
                let x = work.left + (sw - w) / 2;
                let y = work.top + (sh - h) / 2;
                (x, y, w, h)
            } else {
                (CW_USEDEFAULT, CW_USEDEFAULT, 1680, 1000)
            };

            let title_wide = to_wide(APP_NAME);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                PCWSTR(title_wide.as_ptr()),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                win_x,
                win_y,
                win_w,
                win_h,
                None,
                None,
                Some(hinstance),
                None,
            )
            .map_err(|e| format!("CreateWindowExW failed: {e}"))?;

            DownloadsIsland::init(hwnd, store.clone());
            CrimsonContextMenu::init(hwnd, bus.clone());
            OmniboxPopup::init(hwnd, bus.clone(), store.is_incognito);
            ShieldIsland::init(hwnd, store.clone(), bus.clone());

            MAIN_HWND_RAW.store(hwnd.0 as isize, Ordering::Relaxed);
            store.set_main_hwnd(hwnd.0 as isize);

            // Windows 11 frameless shadow, rounded corners, dark mode & crimson-dark border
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
            let border_col: u32 = if store.is_incognito {
                Rgba::rgb(122, 54, 198).to_colorref().0
            } else {
                Rgba::rgb(82, 26, 46).to_colorref().0
            };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &border_col as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );
            let margins = MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 1,
                cyBottomHeight: 0,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

            // Trigger WM_NCCALCSIZE immediately
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
            );

            let dpi = GetDpiForWindow(hwnd).max(96);

            let omnibox_hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                w!(""),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_CLIPSIBLINGS
                    | WINDOW_STYLE(ES_AUTOHSCROLL as u32 | ES_LEFT as u32),
                0,
                0,
                400,
                22,
                Some(hwnd),
                Some(HMENU(ID_OMNIBOX as *mut _)),
                Some(hinstance),
                None,
            )
            .map_err(|e| format!("CreateWindowExW omnibox failed: {e}"))?;

            let orig_omni = SetWindowLongPtrW(
                omnibox_hwnd,
                GWLP_WNDPROC,
                omnibox_wnd_proc as *const () as isize,
            );
            OMNIBOX_ORIG_PROC.store(orig_omni, Ordering::Relaxed);

            let findbox_hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                w!(""),
                WS_CHILD
                    | WS_CLIPSIBLINGS
                    | WINDOW_STYLE(ES_AUTOHSCROLL as u32 | ES_LEFT as u32),
                0,
                0,
                240,
                22,
                Some(hwnd),
                Some(HMENU(ID_FINDBOX as *mut _)),
                Some(hinstance),
                None,
            )
            .map_err(|e| format!("CreateWindowExW findbox failed: {e}"))?;

            let orig_find = SetWindowLongPtrW(
                findbox_hwnd,
                GWLP_WNDPROC,
                findbox_wnd_proc as *const () as isize,
            );
            FINDBOX_ORIG_PROC.store(orig_find, Ordering::Relaxed);

            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);

            let (font_ui, font_ui_bold, font_small, font_omnibox) = create_fonts(dpi);
            SendMessageW(
                omnibox_hwnd,
                WM_SETFONT,
                Some(WPARAM(font_omnibox.0 as usize)),
                Some(LPARAM(1)),
            );
            SendMessageW(
                findbox_hwnd,
                WM_SETFONT,
                Some(WPARAM(font_ui.0 as usize)),
                Some(LPARAM(1)),
            );

            let mut shell = BrowserShell {
                hwnd,
                omnibox_hwnd,
                findbox_hwnd,
                dpi,
                width: (rc.right - rc.left).max(1),
                height: (rc.bottom - rc.top).max(1),
                store: store.clone(),
                bus,
                tabs: Vec::new(),
                active_tab: 0,
                next_tab_id: 1,
                hover_target: HitTarget::None,
                hit_regions: Vec::new(),
                omnibox_rect: RECT::default(),
                omnibox_focused: false,
                omnibox_focus_anim: 0.0,
                hover_anim: 0.0,
                active_pill_x: 0.0,
                active_pill_w: 0.0,
                pill_anim_init: false,
                dragging_tab: None,
                drag_start_x: 0,
                drag_active: false,
                split_tab_id: None,
                split_ratio: 0.5,
                dragging_split: false,
                logo_bgra: decode_crimson_logo_bgra(),
                spin_phase: 0.0,
                shimmer_phase: 0.0,
                anim_timer_running: false,
                find_open: false,
                find_query: String::new(),
                find_count: 0,
                find_active: 0,
                is_fullscreen: false,
                saved_placement: WINDOWPLACEMENT {
                    length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                    ..Default::default()
                },
                saved_style: 0,
                closing: false,
                tracking_mouse: false,
                font_ui,
                font_ui_bold,
                font_small,
                font_omnibox,
            };

            shell.layout_controls();

            let cli_url = std::env::args()
                .skip(1)
                .find(|a| !a.starts_with("--") && !a.starts_with('-'));

            if let Some(u) = cli_url {
                let engine = store.get_settings().search_engine;
                let resolved = resolve_omnibox_input(&u, &engine);
                shell.open_new_tab(&resolved, true);
            } else if store.is_incognito {
                shell.open_new_tab(URL_NEWTAB, true);
            } else if !store.get_settings().onboarding_completed {
                // Mark welcome screen as shown immediately so it ONLY ever auto-opens once on first launch
                {
                    let mut st = store.settings.write();
                    st.onboarding_completed = true;
                }
                store.save_settings();
                shell.open_new_tab(URL_WELCOME, true);
            } else if store.get_settings().restore_session {
                if let Some(sess) = store.load_session() {
                    let count = sess.urls.len();
                    let act = sess.active_index.min(count.saturating_sub(1));
                    for (idx, u) in sess.urls.into_iter().enumerate() {
                        shell.open_new_tab(&u, idx == act);
                    }
                } else {
                    let hp = store.get_settings().homepage;
                    shell.open_new_tab(&hp, true);
                }
            } else {
                let hp = store.get_settings().homepage;
                shell.open_new_tab(&hp, true);
            }

            SHELL.with(|cell| {
                *cell.borrow_mut() = Some(shell);
            });

            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = UpdateWindow(hwnd);
            Ok(())
        }
    }

    fn scale(&self, px: i32) -> i32 {
        (px * self.dpi as i32 + 48) / 96
    }

    fn top_chrome_height(&self) -> i32 {
        if self.is_fullscreen {
            return 0;
        }
        let mut h = self.scale(TAB_BAR_H) + self.scale(TOOLBAR_H);
        if self.store.settings.read().show_bookmarks_bar {
            h += self.scale(BOOKMARKS_BAR_H);
        }
        if self.find_open {
            h += self.scale(FIND_BAR_H);
        }
        h
    }

    fn viewport_rect(&self) -> RECT {
        let top = self.top_chrome_height();
        RECT {
            left: 0,
            top,
            right: self.width.max(1),
            bottom: self.height.max(top + 1),
        }
    }

    fn ensure_anim_timer(&mut self) {
        if !self.anim_timer_running {
            unsafe {
                let _ = SetTimer(Some(self.hwnd), TIMER_CHROME_ANIM, 16, None);
            }
            self.anim_timer_running = true;
        }
    }

    fn stop_anim_timer(&mut self) {
        if self.anim_timer_running {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_CHROME_ANIM);
            }
            self.anim_timer_running = false;
        }
    }

    fn tick_animations(&mut self) {
        let mut keep_running = false;

        // 1. Omnibox focus glow bloom (0.0 <-> 1.0)
        let focus_target = if self.omnibox_focused { 1.0 } else { 0.0 };
        let fdiff = focus_target - self.omnibox_focus_anim;
        if fdiff.abs() > 0.005 {
            self.omnibox_focus_anim += fdiff * 0.24;
            keep_running = true;
        } else {
            self.omnibox_focus_anim = focus_target;
        }

        // 2. Smooth button hover fade-in
        let hover_target = if self.hover_target != HitTarget::None { 1.0 } else { 0.0 };
        let hdiff = hover_target - self.hover_anim;
        if hdiff.abs() > 0.008 {
            self.hover_anim += hdiff * 0.30;
            keep_running = true;
        } else {
            self.hover_anim = hover_target;
        }

        // 3. Per-tab expand animation & loading progress interpolation + fade-out
        let mut any_loading = false;
        for tab in &mut self.tabs {
            if tab.open_anim < 0.995 {
                tab.open_anim += (1.0 - tab.open_anim) * 0.26;
                keep_running = true;
            } else {
                tab.open_anim = 1.0;
            }

            if tab.is_loading {
                any_loading = true;
                let target = (tab.progress as f32).clamp(0.10, 0.96);
                tab.display_progress += (target - tab.display_progress) * 0.18;
                tab.progress_alpha = (tab.progress_alpha + 0.18).min(1.0);
            } else if tab.progress_alpha > 0.01 {
                tab.display_progress += (1.0 - tab.display_progress) * 0.32;
                tab.progress_alpha = (tab.progress_alpha - 0.08).max(0.0);
                keep_running = true;
            }
        }

        // 4. Sliding active tab indicator pill
        self.layout_controls();
        if let Some(active_r) = self
            .hit_regions
            .iter()
            .find(|r| r.target == HitTarget::Tab(self.active_tab))
            .map(|r| r.rect)
        {
            let tx = active_r.left as f32;
            let tw = (active_r.right - active_r.left) as f32;
            if !self.pill_anim_init {
                self.active_pill_x = tx;
                self.active_pill_w = tw;
                self.pill_anim_init = true;
            } else {
                let dx = tx - self.active_pill_x;
                let dw = tw - self.active_pill_w;
                if dx.abs() > 0.4 || dw.abs() > 0.4 {
                    self.active_pill_x += dx * 0.28;
                    self.active_pill_w += dw * 0.28;
                    keep_running = true;
                } else {
                    self.active_pill_x = tx;
                    self.active_pill_w = tw;
                }
            }
        }

        if any_loading {
            self.spin_phase = (self.spin_phase + 0.15) % std::f32::consts::TAU;
            self.shimmer_phase = (self.shimmer_phase + 0.024) % 1.0;
            keep_running = true;
        }

        if keep_running {
            self.invalidate_chrome();
        } else {
            self.stop_anim_timer();
            self.invalidate_chrome();
        }
    }

    fn open_new_tab(&mut self, url: &str, activate: bool) {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let target = if url.trim().is_empty() {
            URL_NEWTAB.to_string()
        } else {
            url.to_string()
        };

        let is_first = self.tabs.is_empty();
        let en = self.store.get_settings().is_english();
        let tab = Tab::new(id, target.clone(), is_first, en);
        self.tabs.push(tab);
        let new_idx = self.tabs.len() - 1;
        if activate {
            self.active_tab = new_idx;
        }

        let vp = self.viewport_rect();
        let cef_rect = CefRect {
            x: vp.left,
            y: vp.top,
            width: (vp.right - vp.left).max(1),
            height: (vp.bottom - vp.top).max(1),
        };

        create_tab_browser(
            self.hwnd.0 as isize,
            cef_rect,
            id,
            &target,
            self.store.clone(),
            self.bus.clone(),
        );

        self.sync_active_tab_visibility();
        self.sync_omnibox_text();
        self.update_window_title();
        self.ensure_anim_timer();
        self.invalidate_chrome();
    }

    fn activate_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.active_tab = idx;
        self.sync_active_tab_visibility();
        self.sync_omnibox_text();
        self.update_window_title();
        if self.find_open && !self.find_query.is_empty() {
            self.run_find(true, false);
        }
        self.ensure_anim_timer();
        self.invalidate_chrome();
    }

    fn close_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let url = self.tabs[idx].url.clone();
        self.store.push_closed_tab(url);

        if let Some(browser) = self.tabs[idx].browser.clone() {
            if let Some(host) = browser.host() {
                host.close_browser(1);
            }
        }
        self.tabs.remove(idx);

        if self.tabs.is_empty() {
            if !self.closing {
                self.open_new_tab(URL_NEWTAB, true);
            }
            return;
        }

        if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        } else if idx < self.active_tab {
            self.active_tab = self.active_tab.saturating_sub(1);
        }

        self.sync_active_tab_visibility();
        self.sync_omnibox_text();
        self.update_window_title();
        self.ensure_anim_timer();
        self.invalidate_chrome();
    }

    fn navigate_active(&mut self, raw_input: &str) {
        let engine = self.store.get_settings().search_engine;
        let url = resolve_omnibox_input(raw_input, &engine);
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.url = url.clone();
            if let Some(b) = tab.browser.as_ref() {
                if let Some(frame) = b.main_frame() {
                    frame.load_url(Some(&CefString::from(url.as_str())));
                }
                if let Some(host) = b.host() {
                    host.set_focus(1);
                }
            }
        }
        self.sync_omnibox_text();
        self.invalidate_chrome();
    }

    fn active_browser(&self) -> Option<cef::Browser> {
        self.tabs.get(self.active_tab)?.browser.clone()
    }

    fn split_pane_index(&self) -> Option<usize> {
        let sid = self.split_tab_id?;
        let idx = self.tabs.iter().position(|t| t.id == sid)?;
        if idx == self.active_tab {
            None
        } else {
            Some(idx)
        }
    }

    fn toggle_split_view(&mut self) {
        if self.split_tab_id.is_some() {
            self.split_tab_id = None;
            self.dragging_split = false;
            self.layout_controls();
            self.sync_active_tab_visibility();
            self.invalidate_chrome();
            return;
        }
        if self.tabs.len() >= 2 {
            let other = (self.active_tab + 1) % self.tabs.len();
            self.split_tab_id = Some(self.tabs[other].id);
        } else {
            // Open a second tab on the right while keeping current tab active on the left
            self.open_new_tab(URL_NEWTAB, false);
            if let Some(last) = self.tabs.last() {
                self.split_tab_id = Some(last.id);
            }
        }
        self.split_ratio = 0.5;
        self.layout_controls();
        self.sync_active_tab_visibility();
        self.invalidate_chrome();
    }

    fn capture_page_screenshot(&self) {
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        let Some(bhwnd) = tab.browser_hwnd() else {
            return;
        };
        unsafe {
            let mut rc = RECT::default();
            if GetClientRect(bhwnd, &mut rc).is_err() {
                return;
            }
            let w = (rc.right - rc.left).max(1);
            let h = (rc.bottom - rc.top).max(1);

            let hdc_screen = GetDC(None);
            let hdc_mem = CreateCompatibleDC(Some(hdc_screen));
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let Ok(hbmp) = CreateDIBSection(Some(hdc_mem), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(hdc_mem);
                let _ = ReleaseDC(None, hdc_screen);
                return;
            };
            let old = SelectObject(hdc_mem, hbmp.into());
            // PW_RENDERFULLCONTENT = 2 captures GPU-composited Chromium surface
            let _ = windows::Win32::Storage::Xps::PrintWindow(bhwnd, hdc_mem, windows::Win32::Storage::Xps::PRINT_WINDOW_FLAGS(2));
            let byte_len = (w as usize) * (h as usize) * 4;
            let bgra = if !bits.is_null() {
                std::slice::from_raw_parts(bits as *const u8, byte_len).to_vec()
            } else {
                Vec::new()
            };
            let _ = SelectObject(hdc_mem, old);
            let _ = DeleteObject(hbmp.into());
            let _ = DeleteDC(hdc_mem);
            let _ = ReleaseDC(None, hdc_screen);

            if bgra.is_empty() {
                return;
            }

            // Convert BGRA -> RGBA for PNG encoding
            let mut rgba = bgra.clone();
            for px in rgba.chunks_exact_mut(4) {
                px.swap(0, 2);
                px[3] = 255;
            }
            let mut png_bytes = Vec::new();
            {
                let mut enc = png::Encoder::new(&mut png_bytes, w as u32, h as u32);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                if let Ok(mut writer) = enc.write_header() {
                    let _ = writer.write_image_data(&rgba);
                }
            }

            // 1. Copy PNG + CF_DIB straight to Windows Clipboard!
            write_image_to_clipboard(Some(&bgra), w, h, Some(&png_bytes));

            // 2. Save PNG to Downloads folder & record in Crimson Downloads Island!
            let dl_dir = std::path::PathBuf::from(self.store.get_settings().download_dir);
            let _ = std::fs::create_dir_all(&dl_dir);
            let ts = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S");
            let filename = format!("Crimson_Screenshot_{ts}.png");
            let full_path = dl_dir.join(&filename);
            if std::fs::write(&full_path, &png_bytes).is_ok() {
                let rec = crate::storage::DownloadRecord {
                    id: (chrono::Utc::now().timestamp_millis() & 0x7FFFFFFF) as u32,
                    filename,
                    url: tab.url.clone(),
                    full_path: full_path.to_string_lossy().into_owned(),
                    total_bytes: png_bytes.len() as i64,
                    received_bytes: png_bytes.len() as i64,
                    speed_bps: 0,
                    percent: 100,
                    state: crate::storage::DownloadState::Complete,
                    started_at: chrono::Utc::now(),
                };
                self.store.upsert_download(rec);
                self.store.push_ui_command(UiCommand::ShowDownloadsIsland);
            }
        }
    }

    fn sync_active_tab_visibility(&self) {
        let vp = self.viewport_rect();
        let w = (vp.right - vp.left).max(1);
        let h = (vp.bottom - vp.top).max(1);
        let split_idx = self.split_pane_index();
        let div_w = self.scale(6);
        let left_w = if split_idx.is_some() {
            (((w - div_w).max(120)) as f32 * self.split_ratio.clamp(0.22, 0.78)) as i32
        } else {
            w
        };
        let right_x = vp.left + left_w + div_w;
        let right_w = (w - left_w - div_w).max(120);

        unsafe {
            for (i, tab) in self.tabs.iter().enumerate() {
                if let Some(bhwnd) = tab.browser_hwnd() {
                    if i == self.active_tab {
                        let _ = SetWindowPos(
                            bhwnd,
                            None,
                            vp.left,
                            vp.top,
                            left_w,
                            h,
                            SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        );
                    } else if split_idx == Some(i) {
                        let _ = SetWindowPos(
                            bhwnd,
                            None,
                            right_x,
                            vp.top,
                            right_w,
                            h,
                            SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        );
                    } else {
                        let _ = ShowWindow(bhwnd, SW_HIDE);
                    }
                }
            }
        }
    }

    fn sync_omnibox_text(&self) {
        if self.omnibox_focused {
            return;
        }
        let url = self
            .tabs
            .get(self.active_tab)
            .map(|t| t.url.as_str())
            .unwrap_or("");
        // Clean look on New Tab: leave omnibox clean & empty just like flagship browsers
        let shown = if url.starts_with("crimson://newtab") || url.starts_with("crimson://welcome") {
            ""
        } else {
            url
        };
        let wide = to_wide(shown);
        SUPPRESS_OMNI_CHANGE.store(true, Ordering::Relaxed);
        unsafe {
            let _ = SetWindowTextW(self.omnibox_hwnd, PCWSTR(wide.as_ptr()));
        }
        SUPPRESS_OMNI_CHANGE.store(false, Ordering::Relaxed);
    }

    fn refresh_omnibox_popup(&self) {
        if !self.omnibox_focused || self.is_fullscreen {
            OmniboxPopup::hide();
            return;
        }
        let query = get_window_text(self.omnibox_hwnd);
        let open_tabs: Vec<(usize, String, String)> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| (i, t.title.clone(), t.url.clone()))
            .collect();
        let items = build_suggestions(&query, &self.store, &open_tabs, self.active_tab);
        let en = self.store.get_settings().is_english();
        OmniboxPopup::update(self.omnibox_rect, items, en);
    }

    fn toggle_pin_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let target_id = self.tabs[idx].id;
        let new_pinned = !self.tabs[idx].pinned;
        self.tabs[idx].pinned = new_pinned;

        // Keep pinned tabs cleanly grouped on the left, normal tabs on the right
        let tab = self.tabs.remove(idx);
        let pinned_end = self.tabs.iter().take_while(|t| t.pinned).count();
        let insert_pos = pinned_end;
        self.tabs.insert(insert_pos, tab);

        if let Some(new_active) = self.tabs.iter().position(|t| t.id == target_id) {
            if idx == self.active_tab {
                self.active_tab = new_active;
            } else {
                // Keep active_tab pointing at the same active tab id
                if idx < self.active_tab && insert_pos >= self.active_tab {
                    self.active_tab = self.active_tab.saturating_sub(1);
                } else if idx > self.active_tab && insert_pos <= self.active_tab {
                    self.active_tab = (self.active_tab + 1).min(self.tabs.len() - 1);
                }
            }
        }
        self.layout_controls();
        self.ensure_anim_timer();
        self.invalidate_chrome();
    }

    fn toggle_mute_tab(&mut self, idx: usize) {
        if let Some(tab) = self.tabs.get_mut(idx) {
            tab.is_muted = !tab.is_muted;
            if let Some(b) = tab.browser.as_ref() {
                if let Some(host) = b.host() {
                    host.set_audio_muted(if tab.is_muted { 1 } else { 0 });
                }
            }
            self.invalidate_chrome();
        }
    }

    fn duplicate_tab(&mut self, idx: usize) {
        if let Some(url) = self.tabs.get(idx).map(|t| t.url.clone()) {
            self.open_new_tab(&url, true);
        }
    }

    fn close_other_tabs(&mut self, keep_id: u64) {
        let mut i = 0;
        while i < self.tabs.len() {
            if self.tabs[i].id != keep_id && !self.tabs[i].pinned {
                self.close_tab(i);
            } else {
                i += 1;
            }
        }
    }

    fn update_window_title(&self) {
        let en = self.store.get_settings().is_english();
        let suffix = if self.store.is_incognito {
            if en {
                format!("{APP_NAME} (Private)")
            } else {
                format!("{APP_NAME} (Инкогнито)")
            }
        } else {
            APP_NAME.to_string()
        };
        let title = match self.tabs.get(self.active_tab) {
            Some(t) if !t.title.is_empty() => format!("{} — {}", t.title, suffix),
            _ => suffix,
        };
        let wide = to_wide(&title);
        unsafe {
            let _ = SetWindowTextW(self.hwnd, PCWSTR(wide.as_ptr()));
        }
    }

    fn focus_omnibox(&mut self) {
        if self.is_fullscreen {
            return;
        }
        unsafe {
            let _ = SetFocus(Some(self.omnibox_hwnd));
            SendMessageW(
                self.omnibox_hwnd,
                EM_SETSEL,
                Some(WPARAM(0)),
                Some(LPARAM(-1)),
            );
        }
        self.omnibox_focused = true;
        self.ensure_anim_timer();
        self.invalidate_chrome();
    }

    fn open_find_bar(&mut self) {
        self.find_open = true;
        self.layout_controls();
        self.sync_active_tab_visibility();
        unsafe {
            let _ = ShowWindow(self.findbox_hwnd, SW_SHOW);
            let _ = SetFocus(Some(self.findbox_hwnd));
            SendMessageW(
                self.findbox_hwnd,
                EM_SETSEL,
                Some(WPARAM(0)),
                Some(LPARAM(-1)),
            );
        }
        self.invalidate_chrome();
    }

    fn close_find_bar(&mut self) {
        if !self.find_open {
            return;
        }
        self.find_open = false;
        self.find_count = 0;
        self.find_active = 0;
        if let Some(b) = self.active_browser() {
            if let Some(host) = b.host() {
                host.stop_finding(1);
                host.set_focus(1);
            }
        }
        unsafe {
            let _ = ShowWindow(self.findbox_hwnd, SW_HIDE);
        }
        self.layout_controls();
        self.sync_active_tab_visibility();
        self.invalidate_chrome();
    }

    fn run_find(&mut self, forward: bool, find_next: bool) {
        self.find_query = get_window_text(self.findbox_hwnd);
        if let Some(b) = self.active_browser() {
            if let Some(host) = b.host() {
                if self.find_query.is_empty() {
                    host.stop_finding(1);
                    self.find_count = 0;
                    self.find_active = 0;
                    self.invalidate_chrome();
                } else {
                    host.find(
                        Some(&CefString::from(self.find_query.as_str())),
                        if forward { 1 } else { 0 },
                        0,
                        if find_next { 1 } else { 0 },
                    );
                }
            }
        }
    }

    fn set_fullscreen(&mut self, fullscreen: bool) {
        if self.is_fullscreen == fullscreen {
            return;
        }
        if fullscreen {
            DownloadsIsland::hide();
            ShieldIsland::hide();
        }
        self.is_fullscreen = fullscreen;
        unsafe {
            if fullscreen {
                self.saved_style = GetWindowLongPtrW(self.hwnd, GWL_STYLE);
                self.saved_placement.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
                let _ = GetWindowPlacement(self.hwnd, &mut self.saved_placement);
                let monitor = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(monitor, &mut mi).as_bool() {
                    let _ = ShowWindow(self.omnibox_hwnd, SW_HIDE);
                    let _ = ShowWindow(self.findbox_hwnd, SW_HIDE);
                    SetWindowLongPtrW(
                        self.hwnd,
                        GWL_STYLE,
                        self.saved_style & !(WS_OVERLAPPEDWINDOW.0 as isize),
                    );
                    let r = mi.rcMonitor;
                    let _ = SetWindowPos(
                        self.hwnd,
                        Some(HWND_TOP),
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
                    );
                }
            } else {
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, self.saved_style);
                let _ = SetWindowPlacement(self.hwnd, &self.saved_placement);
                let _ = SetWindowPos(
                    self.hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
                );
                let _ = ShowWindow(self.omnibox_hwnd, SW_SHOW);
                if self.find_open {
                    let _ = ShowWindow(self.findbox_hwnd, SW_SHOW);
                }
            }
        }
        self.layout_controls();
        self.sync_active_tab_visibility();
        self.invalidate_chrome();
    }

    fn adjust_zoom(&mut self, cmd: ZoomCommand) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            if let Some(b) = tab.browser.as_ref() {
                if let Some(host) = b.host() {
                    host.zoom(cmd);
                    if cmd == ZoomCommand::RESET {
                        tab.zoom_percent = 100;
                    } else if cmd == ZoomCommand::IN {
                        tab.zoom_percent = (tab.zoom_percent + 15).min(300);
                    } else if cmd == ZoomCommand::OUT {
                        tab.zoom_percent = (tab.zoom_percent - 15).max(30);
                    }
                }
            }
        }
        self.invalidate_chrome();
    }

    fn handle_shortcut(&mut self, sc: BrowserShortcut) {
        match sc {
            BrowserShortcut::NewTab => self.open_new_tab(URL_NEWTAB, true),
            BrowserShortcut::CloseTab => {
                let idx = self.active_tab;
                self.close_tab(idx);
            }
            BrowserShortcut::ReopenTab => {
                if let Some(url) = self.store.pop_closed_tab() {
                    self.open_new_tab(&url, true);
                }
            }
            BrowserShortcut::NextTab => {
                if !self.tabs.is_empty() {
                    let next = (self.active_tab + 1) % self.tabs.len();
                    self.activate_tab(next);
                }
            }
            BrowserShortcut::PrevTab => {
                if !self.tabs.is_empty() {
                    let prev = if self.active_tab == 0 {
                        self.tabs.len() - 1
                    } else {
                        self.active_tab - 1
                    };
                    self.activate_tab(prev);
                }
            }
            BrowserShortcut::FocusOmnibox => self.focus_omnibox(),
            BrowserShortcut::Find => self.open_find_bar(),
            BrowserShortcut::Reload => {
                if let Some(b) = self.active_browser() {
                    b.reload();
                }
            }
            BrowserShortcut::HardReload => {
                if let Some(b) = self.active_browser() {
                    b.reload_ignore_cache();
                }
            }
            BrowserShortcut::Back => {
                if let Some(b) = self.active_browser() {
                    if b.can_go_back() != 0 {
                        b.go_back();
                    }
                }
            }
            BrowserShortcut::Forward => {
                if let Some(b) = self.active_browser() {
                    if b.can_go_forward() != 0 {
                        b.go_forward();
                    }
                }
            }
            BrowserShortcut::History => self.open_new_tab(URL_HISTORY, true),
            BrowserShortcut::Downloads => {
                let (ax, ay) = self.downloads_island_anchor();
                DownloadsIsland::toggle(ax, ay);
            }
            BrowserShortcut::Settings => self.open_new_tab(URL_SETTINGS, true),
            BrowserShortcut::NewIncognitoWindow => spawn_incognito_window(None),
            BrowserShortcut::ToggleMuteTab => {
                let idx = self.active_tab;
                self.toggle_mute_tab(idx);
            }
            BrowserShortcut::ToggleSplitView => self.toggle_split_view(),
            BrowserShortcut::Screenshot => self.capture_page_screenshot(),
            BrowserShortcut::BookmarkCurrent => {
                if let Some(tab) = self.tabs.get(self.active_tab) {
                    let t = tab.title.clone();
                    let u = tab.url.clone();
                    self.store.toggle_bookmark(t, u);
                    self.layout_controls();
                    self.invalidate_chrome();
                }
            }
            BrowserShortcut::ToggleBookmarksBar => {
                self.store.toggle_bookmarks_bar();
                self.layout_controls();
                self.sync_active_tab_visibility();
                self.invalidate_chrome();
            }
            BrowserShortcut::DevTools => {
                if let Some(b) = self.active_browser() {
                    if let Some(host) = b.host() {
                        if host.has_dev_tools() != 0 {
                            host.close_dev_tools();
                        } else {
                            open_devtools_window(&b, None);
                        }
                    }
                }
            }
            BrowserShortcut::ZoomIn => self.adjust_zoom(ZoomCommand::IN),
            BrowserShortcut::ZoomOut => self.adjust_zoom(ZoomCommand::OUT),
            BrowserShortcut::ZoomReset => self.adjust_zoom(ZoomCommand::RESET),
            BrowserShortcut::Escape => {
                if CrimsonContextMenu::is_visible() {
                    CrimsonContextMenu::hide();
                } else if ShieldIsland::is_visible() {
                    ShieldIsland::hide();
                } else if OmniboxPopup::is_visible() {
                    OmniboxPopup::hide();
                } else if DownloadsIsland::is_visible() {
                    DownloadsIsland::hide();
                } else if self.find_open {
                    self.close_find_bar();
                } else if self.is_fullscreen {
                    if let Some(b) = self.active_browser() {
                        if let Some(host) = b.host() {
                            host.exit_fullscreen(1);
                        }
                    }
                    self.set_fullscreen(false);
                }
            }
            BrowserShortcut::SelectTab(i) => {
                if !self.tabs.is_empty() {
                    let target = if i == 8 {
                        self.tabs.len() - 1
                    } else {
                        i.min(self.tabs.len() - 1)
                    };
                    self.activate_tab(target);
                }
            }
        }
    }

    fn process_events(&mut self) {
        let events = self.bus.drain();
        let mut need_repaint = false;

        for ev in events {
            match ev {
                BrowserEvent::BrowserCreated { tab_id, browser } => {
                    if self.closing {
                        if let Some(host) = browser.host() {
                            host.close_browser(1);
                        }
                        continue;
                    }
                    if let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) {
                        self.tabs[idx].browser = Some(browser);
                        self.sync_active_tab_visibility();
                        need_repaint = true;
                    } else if let Some(host) = browser.host() {
                        host.close_browser(1);
                    }
                }
                BrowserEvent::BrowserClosed { tab_id } => {
                    if let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) {
                        self.tabs[idx].browser = None;
                    }
                }
                BrowserEvent::OpenNewTab { url } => {
                    self.open_new_tab(&url, true);
                }
                BrowserEvent::TitleChanged { tab_id, title } => {
                    if let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) {
                        let clean = title
                            .replace(" — Crimson Browser", "")
                            .replace(" — Crimson", "");
                        self.tabs[idx].title = clean.clone();
                        let url = self.tabs[idx].url.clone();
                        if !url.is_empty() && !url.starts_with("crimson://") {
                            self.store.record_history(clean, url);
                        }
                        if idx == self.active_tab {
                            self.update_window_title();
                        }
                        need_repaint = true;
                    }
                }
                BrowserEvent::AddressChanged { tab_id, url } => {
                    if let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) {
                        let old_host = url::Url::parse(&self.tabs[idx].url)
                            .ok()
                            .and_then(|u| u.host_str().map(|s| s.to_string()));
                        let new_host = url::Url::parse(&url)
                            .ok()
                            .and_then(|u| u.host_str().map(|s| s.to_string()));
                        if old_host != new_host || url.starts_with("crimson://") {
                            self.tabs[idx].favicon = None;
                        }
                        self.tabs[idx].url = url;
                        self.tabs[idx].blocked_on_tab = 0;
                        if idx == self.active_tab {
                            self.sync_omnibox_text();
                            self.update_window_title();
                        }
                        need_repaint = true;
                    }
                }
                BrowserEvent::FaviconLoaded {
                    tab_id,
                    width,
                    height,
                    bgra,
                } => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.favicon = Some((width, height, bgra));
                        need_repaint = true;
                    }
                }
                BrowserEvent::LoadingStateChanged {
                    tab_id,
                    is_loading,
                    can_go_back,
                    can_go_forward,
                } => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.is_loading = is_loading;
                        if is_loading {
                            tab.display_progress = 0.08;
                            tab.progress_alpha = 1.0;
                        } else {
                            tab.progress = 1.0;
                        }
                        tab.can_go_back = can_go_back;
                        tab.can_go_forward = can_go_forward;
                        self.ensure_anim_timer();
                        need_repaint = true;
                    }
                }
                BrowserEvent::LoadingProgress { tab_id, progress } => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.progress = progress;
                        need_repaint = true;
                    }
                }
                BrowserEvent::FullscreenChanged { tab_id, fullscreen } => {
                    if self.tabs.get(self.active_tab).map(|t| t.id) == Some(tab_id) {
                        self.set_fullscreen(fullscreen);
                    }
                }
                BrowserEvent::FindResult {
                    tab_id,
                    count,
                    active_ordinal,
                } => {
                    if self.tabs.get(self.active_tab).map(|t| t.id) == Some(tab_id) {
                        self.find_count = count;
                        self.find_active = active_ordinal;
                        need_repaint = true;
                    }
                }
                BrowserEvent::AdBlocked { tab_id } => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.blocked_on_tab += 1;
                    }
                    if ShieldIsland::is_visible() {
                        self.sync_shield_island();
                    }
                    need_repaint = true;
                }
                BrowserEvent::ShowContextMenu(req) => {
                    DownloadsIsland::hide();
                    ShieldIsland::hide();
                    let en = self.store.get_settings().is_english();
                    let items = req.build_items(en);
                    let mut pt = POINT::default();
                    let got_cursor = unsafe { GetCursorPos(&mut pt).is_ok() };
                    if !got_cursor {
                        pt = POINT {
                            x: req.client_x,
                            y: req.client_y,
                        };
                        if let Some(bhwnd) = self
                            .tabs
                            .iter()
                            .find(|t| t.id == req.tab_id)
                            .and_then(|t| t.browser_hwnd())
                        {
                            unsafe {
                                let _ = ClientToScreen(bhwnd, &mut pt);
                            }
                        } else {
                            unsafe {
                                let _ = ClientToScreen(self.hwnd, &mut pt);
                            }
                        }
                    }
                    CrimsonContextMenu::show(req.tab_id, pt.x, pt.y, items);
                }
                BrowserEvent::ContextMenuAction { tab_id, action } => {
                    self.execute_context_menu_action(tab_id, action);
                    need_repaint = true;
                }
                BrowserEvent::OmniboxNavigate(url) => {
                    self.omnibox_focused = false;
                    OmniboxPopup::hide();
                    self.navigate_active(&url);
                    need_repaint = true;
                }
                BrowserEvent::OmniboxSwitchTab(idx) => {
                    self.omnibox_focused = false;
                    OmniboxPopup::hide();
                    self.activate_tab(idx);
                    if let Some(b) = self.active_browser() {
                        if let Some(host) = b.host() {
                            host.set_focus(1);
                        }
                    }
                    need_repaint = true;
                }
                BrowserEvent::ReloadActiveTab => {
                    if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                        tab.blocked_on_tab = 0;
                    }
                    if let Some(b) = self.active_browser() {
                        b.reload();
                    }
                    self.sync_shield_island();
                    need_repaint = true;
                }
                BrowserEvent::Shortcut(sc) => {
                    self.handle_shortcut(sc);
                }
            }
        }

        if need_repaint {
            self.invalidate_chrome();
        }
    }

    fn execute_context_menu_action(&mut self, tab_id: u64, action: ContextMenuAction) {
        let browser = self
            .tabs
            .iter()
            .find(|t| t.id == tab_id)
            .and_then(|t| t.browser.clone())
            .or_else(|| self.active_browser());
        let en = self.store.get_settings().is_english();

        match action {
            ContextMenuAction::Back => {
                if let Some(b) = browser {
                    if b.can_go_back() != 0 {
                        b.go_back();
                    }
                }
            }
            ContextMenuAction::Forward => {
                if let Some(b) = browser {
                    if b.can_go_forward() != 0 {
                        b.go_forward();
                    }
                }
            }
            ContextMenuAction::Reload => {
                if let Some(b) = browser {
                    b.reload();
                }
            }
            ContextMenuAction::Undo => {
                if let Some(f) = browser.and_then(|b| b.focused_frame().or_else(|| b.main_frame())) {
                    f.undo();
                }
            }
            ContextMenuAction::Redo => {
                if let Some(f) = browser.and_then(|b| b.focused_frame().or_else(|| b.main_frame())) {
                    f.redo();
                }
            }
            ContextMenuAction::Cut => {
                if let Some(f) = browser.and_then(|b| b.focused_frame().or_else(|| b.main_frame())) {
                    f.cut();
                }
            }
            ContextMenuAction::Copy => {
                if let Some(f) = browser.and_then(|b| b.focused_frame().or_else(|| b.main_frame())) {
                    f.copy();
                }
            }
            ContextMenuAction::Paste => {
                if let Some(f) = browser.and_then(|b| b.focused_frame().or_else(|| b.main_frame())) {
                    f.paste();
                }
            }
            ContextMenuAction::SelectAll => {
                if let Some(f) = browser.and_then(|b| b.focused_frame().or_else(|| b.main_frame())) {
                    f.select_all();
                }
            }
            ContextMenuAction::OpenUrlNewTab(url) => {
                self.open_new_tab(&url, true);
            }
            ContextMenuAction::OpenUrlIncognito(url) => {
                spawn_incognito_window(Some(&url));
            }
            ContextMenuAction::NewIncognitoWindow => {
                spawn_incognito_window(None);
            }
            ContextMenuAction::TogglePinTab(tid) => {
                if let Some(idx) = self.tabs.iter().position(|t| t.id == tid) {
                    self.toggle_pin_tab(idx);
                }
            }
            ContextMenuAction::ToggleToolbarButton(key) => {
                self.store.toggle_toolbar_button(&key);
            }
            ContextMenuAction::ResetToolbarButtons => {
                self.store.reset_toolbar_buttons();
            }
            ContextMenuAction::ToggleMuteTab(tid) => {
                if let Some(idx) = self.tabs.iter().position(|t| t.id == tid) {
                    self.toggle_mute_tab(idx);
                }
            }
            ContextMenuAction::DuplicateTab(tid) => {
                if let Some(idx) = self.tabs.iter().position(|t| t.id == tid) {
                    self.duplicate_tab(idx);
                }
            }
            ContextMenuAction::CloseTabById(tid) => {
                if let Some(idx) = self.tabs.iter().position(|t| t.id == tid) {
                    self.close_tab(idx);
                }
            }
            ContextMenuAction::CloseOtherTabs(tid) => {
                self.close_other_tabs(tid);
            }
            ContextMenuAction::CopyText(text) => {
                copy_to_clipboard(self.hwnd, &text);
            }
            ContextMenuAction::SearchText(query) => {
                let engine = self.store.get_settings().search_engine;
                let url = resolve_omnibox_input(&query, &engine);
                self.open_new_tab(&url, true);
            }
            ContextMenuAction::CopyImage(url) => {
                if let Some(b) = browser {
                    trigger_image_action(&b, &url, ImageActionMode::CopyToClipboard, en);
                }
            }
            ContextMenuAction::CopyImageAs(url) => {
                if let Some(b) = browser {
                    trigger_image_action(&b, &url, ImageActionMode::SaveAs, en);
                }
            }
            ContextMenuAction::PinToHome { title, url } => {
                if !url.is_empty() && !url.starts_with("crimson://") {
                    self.store.add_pinned(title, url);
                }
            }
            ContextMenuAction::BookmarkPage { title, url } => {
                if !url.is_empty() && !url.starts_with("crimson://") {
                    self.store.add_bookmark(title, url);
                    self.layout_controls();
                }
            }
            ContextMenuAction::OpenDownloads => {
                let (ax, ay) = self.downloads_island_anchor();
                DownloadsIsland::show(ax, ay);
            }
            ContextMenuAction::ViewSource => {
                if let Some(f) = browser.and_then(|b| b.main_frame()) {
                    f.view_source();
                }
            }
            ContextMenuAction::InspectElement(x, y) => {
                if let Some(b) = browser {
                    open_devtools_window(&b, Some((x, y)));
                }
            }
        }
    }

    fn downloads_island_anchor(&self) -> (i32, i32) {
        let right = self.width - self.scale(14);
        let top = self.scale(TAB_BAR_H) + self.scale(TOOLBAR_H);
        (right, top)
    }

    fn shield_island_anchor(&self) -> (i32, i32) {
        let right = self.omnibox_rect.right.max(self.scale(380));
        let top = self.omnibox_rect.bottom;
        (right, top)
    }

    fn sync_shield_island(&self) {
        let (ax, ay) = self.shield_island_anchor();
        let (url, blocked) = self
            .tabs
            .get(self.active_tab)
            .map(|t| (t.url.as_str(), t.blocked_on_tab))
            .unwrap_or(("", 0));
        ShieldIsland::refresh_stats(ax, ay, url, blocked);
    }

    fn process_ui_commands(&mut self) {
        let cmds = self.store.drain_ui_commands();
        for cmd in cmds {
            match cmd {
                UiCommand::OpenTab(url) => self.open_new_tab(&url, true),
                UiCommand::SyncChrome => {
                    self.layout_controls();
                    self.invalidate_chrome();
                    let (ax, ay) = self.downloads_island_anchor();
                    DownloadsIsland::reposition_and_refresh(ax, ay);
                }
                UiCommand::ApplySettings => {
                    let en = self.store.get_settings().is_english();
                    for tab in &mut self.tabs {
                        if let Some(t) = internal_page_title(&tab.url, en) {
                            tab.title = t.replace(" — Crimson", "");
                        }
                    }
                    self.update_window_title();
                    self.layout_controls();
                    self.sync_active_tab_visibility();
                    let (ax, ay) = self.downloads_island_anchor();
                    DownloadsIsland::reposition_and_refresh(ax, ay);
                    self.ensure_anim_timer();
                    self.invalidate_chrome();
                }
                UiCommand::ShowDownloadsIsland => {
                    let (ax, ay) = self.downloads_island_anchor();
                    DownloadsIsland::show(ax, ay);
                    self.invalidate_chrome();
                }
                UiCommand::RefreshDownloadsIsland => {
                    let (ax, ay) = self.downloads_island_anchor();
                    DownloadsIsland::reposition_and_refresh(ax, ay);
                    self.invalidate_chrome();
                }
                UiCommand::InjectCookies(cookies) => {
                    inject_cookies_into_cef(&cookies);
                }
                UiCommand::RestartBrowser => {
                    if let Ok(exe) = std::env::current_exe() {
                        use std::os::windows::process::CommandExt;
                        let exe_str = exe.to_string_lossy().into_owned();
                        let script = format!("ping -n 2 127.0.0.1 >nul & start \"\" \"{exe_str}\" {URL_EXTENSIONS}");
                        let _ = std::process::Command::new("cmd.exe")
                            .args(["/C", &script])
                            .creation_flags(0x08000000) // CREATE_NO_WINDOW
                            .spawn();
                    }
                    unsafe {
                        let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
            }
        }
    }

    fn layout_controls(&mut self) {
        self.hit_regions.clear();
        if self.is_fullscreen {
            return;
        }

        let w = self.width.max(360);
        let tab_h = self.scale(TAB_BAR_H);
        let tb_h = self.scale(TOOLBAR_H);
        let pad = self.scale(8);

        // --- 1. Window Caption Buttons (Windows Top-Right OR macOS Traffic Lights Top-Left) ---
        let macos_ctrl = self.store.settings.read().is_macos_controls();
        let plus_sz = self.scale(28);
        let (tabs_left, tabs_right_limit) = if macos_ctrl {
            let hit_sz = self.scale(18);
            let cy = tab_h / 2;
            let top = cy - hit_sz / 2;
            let bot = top + hit_sz;
            let step = self.scale(20);
            let x0 = pad + self.scale(6);
            let close_r = RECT { left: x0, top, right: x0 + hit_sz, bottom: bot };
            let min_r = RECT { left: x0 + step, top, right: x0 + step + hit_sz, bottom: bot };
            let max_r = RECT { left: x0 + step * 2, top, right: x0 + step * 2 + hit_sz, bottom: bot };
            self.hit_regions.push(HitRegion { rect: close_r, target: HitTarget::WinClose });
            self.hit_regions.push(HitRegion { rect: min_r, target: HitTarget::WinMin });
            self.hit_regions.push(HitRegion { rect: max_r, target: HitTarget::WinMax });
            let left = x0 + step * 2 + hit_sz + self.scale(14);
            let right = (w - pad - self.scale(12) - plus_sz).max(left + self.scale(140));
            (left, right)
        } else {
            let cap_w = self.scale(44);
            let cap_h = tab_h;
            let close_r = RECT {
                left: w - cap_w,
                top: 0,
                right: w,
                bottom: cap_h,
            };
            let max_r = RECT {
                left: w - cap_w * 2,
                top: 0,
                right: w - cap_w,
                bottom: cap_h,
            };
            let min_r = RECT {
                left: w - cap_w * 3,
                top: 0,
                right: w - cap_w * 2,
                bottom: cap_h,
            };
            self.hit_regions.push(HitRegion {
                rect: close_r,
                target: HitTarget::WinClose,
            });
            self.hit_regions.push(HitRegion {
                rect: max_r,
                target: HitTarget::WinMax,
            });
            self.hit_regions.push(HitRegion {
                rect: min_r,
                target: HitTarget::WinMin,
            });
            let right = (min_r.left - self.scale(48) - plus_sz).max(self.scale(140));
            (pad, right)
        };

        // --- 2. Floating Pill Tab Strip (Pinned Compact Tabs + Normal Tabs) ---
        let avail_w = (tabs_right_limit - tabs_left).max(100);
        let tab_gap = self.scale(5);
        let pin_w = self.scale(40);
        let pinned_cnt = self.tabs.iter().filter(|t| t.pinned).count() as i32;
        let normal_cnt = (self.tabs.len() as i32 - pinned_cnt).max(1);
        let total_gaps = tab_gap * (self.tabs.len().saturating_sub(1) as i32);
        let rem_for_normal = (avail_w - pinned_cnt * pin_w - total_gaps).max(90);
        let normal_w = (rem_for_normal / normal_cnt).clamp(self.scale(92), self.scale(224));
        let tab_top = self.scale(6);
        let tab_bot = tab_h - self.scale(4);
        let mut x = tabs_left;

        for (i, tab) in self.tabs.iter().enumerate() {
            let eased = 1.0 - (1.0 - tab.open_anim.clamp(0.05, 1.0)).powi(3);
            let target_w = if tab.pinned { pin_w } else { normal_w };
            let cur_w = ((target_w as f32) * eased).round().max(self.scale(28) as f32) as i32;
            let rect = RECT {
                left: x,
                top: tab_top,
                right: x + cur_w,
                bottom: tab_bot,
            };
            if !tab.pinned {
                let close_sz = self.scale(18);
                let close_rect = RECT {
                    left: rect.right - close_sz - self.scale(7),
                    top: rect.top + (rect.bottom - rect.top - close_sz) / 2,
                    right: rect.right - self.scale(7),
                    bottom: rect.top + (rect.bottom - rect.top + close_sz) / 2,
                };
                self.hit_regions.push(HitRegion {
                    rect: close_rect,
                    target: HitTarget::TabClose(i),
                });
                if cur_w >= self.scale(108) || tab.is_muted {
                    let mute_sz = self.scale(18);
                    let mute_rect = RECT {
                        left: close_rect.left - mute_sz - self.scale(3),
                        top: rect.top + (rect.bottom - rect.top - mute_sz) / 2,
                        right: close_rect.left - self.scale(3),
                        bottom: rect.top + (rect.bottom - rect.top + mute_sz) / 2,
                    };
                    self.hit_regions.push(HitRegion {
                        rect: mute_rect,
                        target: HitTarget::TabMute(i),
                    });
                }
            }
            self.hit_regions.push(HitRegion {
                rect,
                target: HitTarget::Tab(i),
            });
            x += cur_w + tab_gap;
        }

        let plus_rect = RECT {
            left: x + self.scale(2),
            top: tab_top + (tab_bot - tab_top - plus_sz) / 2,
            right: x + self.scale(2) + plus_sz,
            bottom: tab_top + (tab_bot - tab_top + plus_sz) / 2,
        };
        self.hit_regions.push(HitRegion {
            rect: plus_rect,
            target: HitTarget::NewTab,
        });

        // --- 3. Navigation Toolbar (Row 2) ---
        let tb_y = tab_h;
        let btn_w = self.scale(30);
        let btn_h = self.scale(28);
        let btn_y = tb_y + (tb_h - btn_h) / 2;
        let gap = self.scale(4);
        let mut lx = pad;

        for target in [HitTarget::Back, HitTarget::Forward, HitTarget::ReloadStop] {
            self.hit_regions.push(HitRegion {
                rect: RECT {
                    left: lx,
                    top: btn_y,
                    right: lx + btn_w,
                    bottom: btn_y + btn_h,
                },
                target,
            });
            lx += btn_w + gap;
        }

        // Right-side clean minimal action icons
        let mut rx = w - pad;
        let zoom_pct = self.tabs.get(self.active_tab).map(|t| t.zoom_percent).unwrap_or(100);
        let zoom_w = self.scale(46);
        let incog_w = if self.store.is_incognito {
            self.scale(94)
        } else {
            btn_w
        };

        let mut push_right = |width: i32, target: HitTarget| {
            let r = RECT {
                left: rx - width,
                top: btn_y,
                right: rx,
                bottom: btn_y + btn_h,
            };
            self.hit_regions.push(HitRegion { rect: r, target });
            rx -= width + gap;
        };

        let tb_cfg = self.store.settings.read().clone();
        push_right(btn_w, HitTarget::MenuSettings);
        if tb_cfg.is_toolbar_button_visible("devtools") {
            push_right(btn_w, HitTarget::DevTools);
        }
        if tb_cfg.is_toolbar_button_visible("history") {
            push_right(btn_w, HitTarget::HistoryPage);
        }
        if tb_cfg.is_toolbar_button_visible("downloads") {
            push_right(btn_w, HitTarget::Downloads);
        }
        if tb_cfg.is_toolbar_button_visible("extensions") {
            push_right(btn_w, HitTarget::ExtensionsBtn);
        }
        if tb_cfg.is_toolbar_button_visible("screenshot") {
            push_right(btn_w, HitTarget::ScreenshotBtn);
        }
        if tb_cfg.is_toolbar_button_visible("split_view") {
            push_right(btn_w, HitTarget::SplitViewBtn);
        }
        if self.store.is_incognito || tb_cfg.is_toolbar_button_visible("incognito") {
            push_right(incog_w, HitTarget::IncognitoBtn);
        }
        if zoom_pct != 100 {
            push_right(zoom_w, HitTarget::ZoomBadge);
        }

        // Omnibox fills sleek center span
        let omni_left = lx + self.scale(6);
        let omni_right = (rx - self.scale(6)).max(omni_left + self.scale(160));
        let omni_h = self.scale(30);
        let omni_y = tb_y + (tb_h - omni_h) / 2;
        self.omnibox_rect = RECT {
            left: omni_left,
            top: omni_y,
            right: omni_right,
            bottom: omni_y + omni_h,
        };

        // Right-inside-Omnibox: Crimson Shield + Bookmark Ribbon
        let shield_w = self.scale(32);
        let shield_rect = RECT {
            left: self.omnibox_rect.right - shield_w - self.scale(4),
            top: self.omnibox_rect.top + self.scale(2),
            right: self.omnibox_rect.right - self.scale(4),
            bottom: self.omnibox_rect.bottom - self.scale(2),
        };
        let star_w = self.scale(28);
        let star_rect = RECT {
            left: shield_rect.left - star_w - self.scale(2),
            top: self.omnibox_rect.top + self.scale(2),
            right: shield_rect.left - self.scale(2),
            bottom: self.omnibox_rect.bottom - self.scale(2),
        };
        self.hit_regions.push(HitRegion {
            rect: shield_rect,
            target: HitTarget::AdBlock,
        });
        self.hit_regions.push(HitRegion {
            rect: star_rect,
            target: HitTarget::BookmarkStar,
        });
        self.hit_regions.push(HitRegion {
            rect: self.omnibox_rect,
            target: HitTarget::Omnibox,
        });

        // Position Win32 EDIT cleanly inside Omnibox
        let lead_w = self.scale(32);
        let edit_h = self.scale(19);
        let edit_y = self.omnibox_rect.top + (omni_h - edit_h) / 2 + self.scale(1);
        let edit_x = self.omnibox_rect.left + lead_w;
        let edit_w = (star_rect.left - edit_x - self.scale(6)).max(60);
        unsafe {
            let _ = MoveWindow(self.omnibox_hwnd, edit_x, edit_y, edit_w, edit_h, true);
        }

        let mut cur_y = tb_y + tb_h;

        // --- 4. Optional Bookmarks Bar ---
        if self.store.settings.read().show_bookmarks_bar {
            let bm_h = self.scale(BOOKMARKS_BAR_H);
            let bookmarks = self.store.list_bookmarks();
            let mut bx = pad;
            let pill_h = self.scale(22);
            let pill_y = cur_y + (bm_h - pill_h) / 2;

            for (i, bm) in bookmarks.iter().enumerate() {
                let char_count = bm.title.chars().count().clamp(3, 18) as i32;
                let pill_w = self.scale(20 + char_count * 7);
                if bx + pill_w > w - pad {
                    break;
                }
                self.hit_regions.push(HitRegion {
                    rect: RECT {
                        left: bx,
                        top: pill_y,
                        right: bx + pill_w,
                        bottom: pill_y + pill_h,
                    },
                    target: HitTarget::BookmarkBarItem(i),
                });
                bx += pill_w + self.scale(6);
            }
            cur_y += bm_h;
        }

        // --- 5. Optional Find-in-Page Bar ---
        if self.find_open {
            let fh = self.scale(FIND_BAR_H);
            let label_w = self.scale(56);
            let box_w = self.scale(260);
            let box_h = self.scale(22);
            let fy = cur_y + (fh - box_h) / 2;
            let fx = pad + label_w;
            unsafe {
                let _ = MoveWindow(
                    self.findbox_hwnd,
                    fx + self.scale(4),
                    fy + self.scale(2),
                    box_w - self.scale(8),
                    box_h - self.scale(4),
                    true,
                );
            }

            let mut ctl_x = fx + box_w + self.scale(72);
            let fbtn_w = self.scale(28);
            let fbtn_h = self.scale(24);
            let fbtn_y = cur_y + (fh - fbtn_h) / 2;
            for target in [HitTarget::FindPrev, HitTarget::FindNext, HitTarget::FindClose] {
                self.hit_regions.push(HitRegion {
                    rect: RECT {
                        left: ctl_x,
                        top: fbtn_y,
                        right: ctl_x + fbtn_w,
                        bottom: fbtn_y + fbtn_h,
                    },
                    target,
                });
                ctl_x += fbtn_w + self.scale(4);
            }
        }

        // --- 6. Split View Draggable Divider ---
        if self.split_pane_index().is_some() {
            let vp = self.viewport_rect();
            let vp_w = (vp.right - vp.left).max(1);
            let div_w = self.scale(6);
            let left_w = (((vp_w - div_w).max(120)) as f32 * self.split_ratio.clamp(0.22, 0.78)) as i32;
            self.hit_regions.push(HitRegion {
                rect: RECT {
                    left: vp.left + left_w,
                    top: vp.top,
                    right: vp.left + left_w + div_w,
                    bottom: vp.bottom,
                },
                target: HitTarget::SplitDivider,
            });
        }
    }

    fn hit_test(&self, x: i32, y: i32) -> HitTarget {
        for r in &self.hit_regions {
            if x >= r.rect.left && x < r.rect.right && y >= r.rect.top && y < r.rect.bottom {
                return r.target.clone();
            }
        }
        HitTarget::None
    }

    fn on_left_click(&mut self, x: i32, y: i32) {
        let target = self.hit_test(x, y);
        if target != HitTarget::Downloads && DownloadsIsland::is_visible() {
            DownloadsIsland::hide();
        }
        if target != HitTarget::AdBlock && ShieldIsland::is_visible() {
            ShieldIsland::hide();
        }
        if target != HitTarget::Omnibox && OmniboxPopup::is_visible() {
            OmniboxPopup::hide();
        }
        match target {
            HitTarget::WinMin => unsafe {
                let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
            },
            HitTarget::WinMax => unsafe {
                if IsZoomed(self.hwnd).as_bool() {
                    let _ = ShowWindow(self.hwnd, SW_RESTORE);
                } else {
                    let _ = ShowWindow(self.hwnd, SW_MAXIMIZE);
                }
            },
            HitTarget::WinClose => unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            HitTarget::Tab(i) => {
                self.activate_tab(i);
                self.dragging_tab = Some(i);
                self.drag_start_x = x;
                self.drag_active = false;
                unsafe {
                    let _ = SetCapture(self.hwnd);
                }
            }
            HitTarget::TabMute(i) => self.toggle_mute_tab(i),
            HitTarget::TabClose(i) => self.close_tab(i),
            HitTarget::NewTab => self.open_new_tab(URL_NEWTAB, true),
            HitTarget::Back => {
                if let Some(b) = self.active_browser() {
                    if b.can_go_back() != 0 {
                        b.go_back();
                    }
                }
            }
            HitTarget::Forward => {
                if let Some(b) = self.active_browser() {
                    if b.can_go_forward() != 0 {
                        b.go_forward();
                    }
                }
            }
            HitTarget::ReloadStop => {
                let loading = self
                    .tabs
                    .get(self.active_tab)
                    .map(|t| t.is_loading)
                    .unwrap_or(false);
                if let Some(b) = self.active_browser() {
                    if loading {
                        b.stop_load();
                    } else {
                        b.reload();
                    }
                }
            }
            HitTarget::Omnibox => self.focus_omnibox(),
            HitTarget::BookmarkStar => {
                if let Some(tab) = self.tabs.get(self.active_tab) {
                    if tab.url.starts_with("crimson://") {
                        self.open_new_tab(URL_BOOKMARKS, true);
                    } else {
                        let t = tab.title.clone();
                        let u = tab.url.clone();
                        self.store.toggle_bookmark(t, u);
                        self.layout_controls();
                        self.invalidate_chrome();
                    }
                }
            }
            HitTarget::AdBlock => {
                DownloadsIsland::hide();
                OmniboxPopup::hide();
                let (ax, ay) = self.shield_island_anchor();
                let (url, blocked) = self
                    .tabs
                    .get(self.active_tab)
                    .map(|t| (t.url.clone(), t.blocked_on_tab))
                    .unwrap_or_default();
                ShieldIsland::toggle(ax, ay, &url, blocked);
            }
            HitTarget::ZoomBadge => self.adjust_zoom(ZoomCommand::RESET),
            HitTarget::IncognitoBtn => spawn_incognito_window(None),
            HitTarget::SplitViewBtn => self.toggle_split_view(),
            HitTarget::ScreenshotBtn => self.capture_page_screenshot(),
            HitTarget::ExtensionsBtn => self.open_new_tab(URL_EXTENSIONS, true),
            HitTarget::SplitDivider => {
                self.dragging_split = true;
                unsafe {
                    let _ = SetCapture(self.hwnd);
                }
            }
            HitTarget::Downloads => {
                let (ax, ay) = self.downloads_island_anchor();
                DownloadsIsland::toggle(ax, ay);
            }
            HitTarget::HistoryPage => self.open_new_tab(URL_HISTORY, true),
            HitTarget::DevTools => self.handle_shortcut(BrowserShortcut::DevTools),
            HitTarget::MenuSettings => self.open_new_tab(URL_SETTINGS, true),
            HitTarget::BookmarkBarItem(i) => {
                let list = self.store.list_bookmarks();
                if let Some(bm) = list.get(i) {
                    self.navigate_active(&bm.url);
                }
            }
            HitTarget::FindPrev => self.run_find(false, true),
            HitTarget::FindNext => self.run_find(true, true),
            HitTarget::FindClose => self.close_find_bar(),
            HitTarget::None => {}
        }
    }

    fn on_middle_click(&mut self, x: i32, y: i32) {
        match self.hit_test(x, y) {
            HitTarget::Tab(i) | HitTarget::TabClose(i) | HitTarget::TabMute(i) => self.close_tab(i),
            HitTarget::BookmarkBarItem(i) => {
                let list = self.store.list_bookmarks();
                if let Some(bm) = list.get(i) {
                    self.open_new_tab(&bm.url, true);
                }
            }
            _ => {}
        }
    }

    fn on_right_click(&mut self, x: i32, y: i32) {
        let hit = self.hit_test(x, y);
        let tab_idx = match hit {
            HitTarget::Tab(i) | HitTarget::TabClose(i) | HitTarget::TabMute(i) => Some(i),
            _ => None,
        };
        if let Some(i) = tab_idx {
            if let Some(tab) = self.tabs.get(i) {
                let en = self.store.get_settings().is_english();
                let items = build_tab_menu_items(tab.id, tab.pinned, tab.is_muted, self.tabs.len(), en);
                let mut pt = POINT { x, y };
                unsafe {
                    let _ = ClientToScreen(self.hwnd, &mut pt);
                }
                DownloadsIsland::hide();
                OmniboxPopup::hide();
                CrimsonContextMenu::show(tab.id, pt.x, pt.y, items);
            }
            return;
        }

        // Right-click any quick-access toolbar button or the toolbar strip -> Unpin / Pin menu!
        let clicked_tb_key = match hit {
            HitTarget::IncognitoBtn => Some("incognito"),
            HitTarget::SplitViewBtn => Some("split_view"),
            HitTarget::ScreenshotBtn => Some("screenshot"),
            HitTarget::ExtensionsBtn => Some("extensions"),
            HitTarget::Downloads => Some("downloads"),
            HitTarget::HistoryPage => Some("history"),
            HitTarget::DevTools => Some("devtools"),
            _ => None,
        };
        let tab_h = self.scale(TAB_BAR_H);
        let tb_h = self.scale(TOOLBAR_H);
        let in_toolbar = y >= tab_h && y < tab_h + tb_h;
        if clicked_tb_key.is_some() || hit == HitTarget::MenuSettings || in_toolbar {
            let settings = self.store.get_settings();
            let en = settings.is_english();
            let items = build_toolbar_menu_items(clicked_tb_key, &settings.hidden_toolbar_buttons, en);
            let mut pt = POINT { x, y };
            unsafe {
                let _ = ClientToScreen(self.hwnd, &mut pt);
            }
            DownloadsIsland::hide();
            OmniboxPopup::hide();
            ShieldIsland::hide();
            CrimsonContextMenu::show(0, pt.x, pt.y, items);
        }
    }

    fn on_left_up(&mut self) {
        if self.dragging_split {
            self.dragging_split = false;
            unsafe {
                let _ = ReleaseCapture();
            }
            self.invalidate_chrome();
            return;
        }
        if self.dragging_tab.is_some() {
            self.dragging_tab = None;
            self.drag_active = false;
            unsafe {
                let _ = ReleaseCapture();
            }
            self.invalidate_chrome();
        }
    }

    fn on_mouse_move(&mut self, x: i32, y: i32) {
        if self.dragging_split {
            let vp = self.viewport_rect();
            let w = (vp.right - vp.left).max(1) as f32;
            let rel = ((x - vp.left) as f32 / w).clamp(0.22, 0.78);
            self.split_ratio = rel;
            self.layout_controls();
            self.sync_active_tab_visibility();
            self.invalidate_chrome();
            return;
        }
        if let Some(drag_idx) = self.dragging_tab {
            if (x - self.drag_start_x).abs() > self.scale(6) {
                self.drag_active = true;
            }
            if self.drag_active && drag_idx < self.tabs.len() {
                let is_pinned = self.tabs[drag_idx].pinned;
                // Check if cursor crossed left or right neighbor's midpoint within the same group
                let mut swap_with: Option<usize> = None;
                for reg in &self.hit_regions {
                    if let HitTarget::Tab(other) = reg.target {
                        if other == drag_idx || other >= self.tabs.len() || self.tabs[other].pinned != is_pinned {
                            continue;
                        }
                        let mid = (reg.rect.left + reg.rect.right) / 2;
                        if other + 1 == drag_idx && x < mid {
                            swap_with = Some(other);
                            break;
                        } else if other == drag_idx + 1 && x > mid {
                            swap_with = Some(other);
                            break;
                        }
                    }
                }
                if let Some(target_idx) = swap_with {
                    self.tabs.swap(drag_idx, target_idx);
                    self.dragging_tab = Some(target_idx);
                    self.active_tab = target_idx;
                    self.drag_start_x = x;
                    self.layout_controls();
                    self.ensure_anim_timer();
                    self.invalidate_chrome();
                }
            }
            return;
        }

        if !self.tracking_mouse {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = TrackMouseEvent(&mut tme);
            }
            self.tracking_mouse = true;
        }
        let target = self.hit_test(x, y);
        if target != self.hover_target {
            self.hover_target = target;
            self.hover_anim = 0.25;
            self.ensure_anim_timer();
            self.invalidate_chrome();
        }
    }

    fn invalidate_chrome(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn paint(&mut self) {
        self.layout_controls();
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(self.hwnd, &mut ps);
            if hdc.is_invalid() {
                return;
            }

            let w = self.width.max(1);
            let chrome_h = self.top_chrome_height().max(1);

            if self.is_fullscreen {
                let _ = EndPaint(self.hwnd, &ps);
                return;
            }

            let mem_dc = CreateCompatibleDC(Some(hdc));
            let mem_bmp = CreateCompatibleBitmap(hdc, w, chrome_h);
            let old_bmp = SelectObject(mem_dc, mem_bmp.into());

            // Render crisp anti-aliased SDF vector chrome into PixelCanvas
            let mut canvas = PixelCanvas::new(w, chrome_h);
            self.render_chrome_canvas(&mut canvas);
            canvas.blit_to_hdc(mem_dc, 0, 0);

            // Render ClearType text labels cleanly over the anti-aliased vector canvas
            self.render_chrome_text(mem_dc);

            let _ = BitBlt(hdc, 0, 0, w, chrome_h, Some(mem_dc), 0, 0, SRCCOPY);

            SelectObject(mem_dc, old_bmp);
            let _ = DeleteObject(mem_bmp.into());
            let _ = DeleteDC(mem_dc);

            // Paint dark Crimson Split View divider directly so there is NEVER a white gap between panes!
            if self.split_pane_index().is_some() {
                let vp = self.viewport_rect();
                let vp_w = (vp.right - vp.left).max(1);
                let vp_h = (vp.bottom - vp.top).max(1);
                let div_w = self.scale(6).max(4);
                let left_w = (((vp_w - div_w).max(120)) as f32 * self.split_ratio.clamp(0.22, 0.78)) as i32;
                let div_x = vp.left + left_w;
                let hot = self.dragging_split || self.hover_target == HitTarget::SplitDivider;

                let mut div_c = PixelCanvas::new(div_w, vp_h);
                div_c.fill_rect(
                    0,
                    0,
                    div_w,
                    vp_h,
                    if self.store.is_incognito {
                        Rgba::rgb(13, 8, 22)
                    } else {
                        Rgba::rgb(14, 7, 12)
                    },
                );
                // Center crimson hairline
                let line_col = if hot {
                    Rgba::new(244, 63, 94, 210)
                } else {
                    Rgba::new(225, 29, 72, 75)
                };
                div_c.fill_rect(div_w / 2, 0, 1, vp_h, line_col);
                // Center vertical grip pill
                let pill_h = self.scale(48).min(vp_h / 2).max(20);
                let pill_w = (div_w - 2).max(2);
                let pill_x = ((div_w - pill_w) / 2) as f32;
                let pill_y = ((vp_h - pill_h) / 2) as f32;
                div_c.draw_rounded_rect(
                    pill_x,
                    pill_y,
                    pill_w as f32,
                    pill_h as f32,
                    (pill_w as f32) * 0.5,
                    if hot { ACCENT_BRIGHT } else { Rgba::new(225, 29, 72, 130) },
                    None,
                );
                div_c.blit_to_hdc(hdc, div_x, vp.top);
            }

            let _ = EndPaint(self.hwnd, &ps);
        }
    }

    fn render_chrome_canvas(&self, c: &mut PixelCanvas) {
        let w = self.width;
        let tab_h = self.scale(TAB_BAR_H);
        let tb_h = self.scale(TOOLBAR_H);
        let is_max = unsafe { IsZoomed(self.hwnd).as_bool() };

        let incog = self.store.is_incognito;
        let (frame_top, frame_bot, tb_top, tb_bot, accent_main, accent_hi, tab_top_c, tab_bot_c, tab_brd) = if incog {
            (
                Rgba::rgb(13, 8, 22),
                Rgba::rgb(18, 11, 30),
                Rgba::rgb(22, 13, 36),
                Rgba::rgb(16, 10, 27),
                Rgba::rgb(147, 51, 234),
                Rgba::rgb(192, 132, 252),
                Rgba::rgb(42, 22, 66),
                Rgba::rgb(28, 15, 45),
                Rgba::new(192, 132, 252, 95),
            )
        } else {
            (
                BG_FRAME_TOP,
                BG_FRAME_BOT,
                BG_TOOLBAR_TOP,
                BG_TOOLBAR_BOT,
                ACCENT_CRIMSON,
                ACCENT_BRIGHT,
                BG_TAB_ACTIVE_TOP,
                BG_TAB_ACTIVE_BOT,
                BG_TAB_BORDER,
            )
        };

        // Row 1 background: deep velvet obsidian (or amethyst-obsidian in Incognito)
        c.fill_vgrad(0, 0, w, tab_h, frame_top, frame_bot);
        // Row 2 background: sleek toolbar gradient
        c.fill_vgrad(0, tab_h, w, tb_h, tb_top, tb_bot);
        // Subtle ambient glow from top-left
        c.fill_radial_glow(
            self.scale(140) as f32,
            0.0,
            self.scale(260) as f32,
            (tab_h + tb_h) as f32,
            accent_main.with_alpha(if incog { 38 } else { 26 }),
        );

        // Subtle 1px bottom hairline under toolbar
        let mut cur_y = tab_h + tb_h;
        c.fill_rect(0, cur_y - 1, w, 1, BORDER_HAIRLINE);

        // --- Row 1: Floating Pill Tabs & Caption Buttons (Pass 0: Smooth Gliding Active Tab Pill) ---
        if let Some(active_r) = self
            .hit_regions
            .iter()
            .find(|r| r.target == HitTarget::Tab(self.active_tab))
            .map(|r| r.rect)
        {
            let tab_top = self.scale(6) as f32;
            let tab_bot = (tab_h - self.scale(4)) as f32;
            let rh = (tab_bot - tab_top).max(1.0);
            let (px, pw) = if self.pill_anim_init && self.active_pill_w > 12.0 {
                (self.active_pill_x, self.active_pill_w)
            } else {
                (active_r.left as f32, (active_r.right - active_r.left) as f32)
            };
            c.fill_radial_glow(
                px + pw * 0.5,
                tab_top,
                pw * 0.7,
                rh * 1.15,
                accent_main.with_alpha(46),
            );
            c.draw_rounded_rect_grad(
                px,
                tab_top,
                pw,
                rh,
                self.scale(9) as f32,
                tab_top_c,
                tab_bot_c,
                Some((tab_brd, 1.0)),
            );
            let bar_inset = (pw * 0.16).clamp(self.scale(6) as f32, self.scale(14) as f32);
            c.draw_rounded_rect(
                px + bar_inset,
                tab_top,
                (pw - bar_inset * 2.0).max(8.0),
                self.scale(2).max(2) as f32,
                1.5,
                accent_hi,
                None,
            );
        }

        // Pass 1: Tab icons (real favicons / Crimson Vortex logo), inactive hovers & caption buttons
        let ha = self.hover_anim.clamp(0.0, 1.0);
        let macos_ctrl = self.store.settings.read().is_macos_controls();
        let mac_group_hover = matches!(
            self.hover_target,
            HitTarget::WinClose | HitTarget::WinMin | HitTarget::WinMax
        );
        for region in &self.hit_regions {
            let r = region.rect;
            let rw = (r.right - r.left) as f32;
            let rh = (r.bottom - r.top) as f32;
            let cx = (r.left + r.right) as f32 * 0.5;
            let cy = (r.top + r.bottom) as f32 * 0.5;

            match region.target {
                HitTarget::Tab(i) => {
                    let is_active = i == self.active_tab;
                    let is_hover = matches!(
                        self.hover_target,
                        HitTarget::Tab(h) | HitTarget::TabClose(h) | HitTarget::TabMute(h) if h == i
                    );

                    if !is_active && is_hover {
                        c.draw_rounded_rect(
                            r.left as f32,
                            r.top as f32,
                            rw,
                            rh,
                            self.scale(9) as f32,
                            BG_TAB_HOVER.with_alpha((BG_TAB_HOVER.a as f32 * ha) as u8),
                            None,
                        );
                    }

                    // Tab favicon / embedded Crimson Vortex logo / 60 FPS Crimson Comet Spinner
                    if let Some(tab) = self.tabs.get(i) {
                        let fav_sz = self.scale(15) as f32;
                        let icon_cx = if tab.pinned {
                            cx
                        } else {
                            r.left as f32 + self.scale(15) as f32
                        };
                        if tab.is_loading {
                            c.icon_spinner(icon_cx, cy, self.scale(5) as f32, self.spin_phase);
                        } else if let Some((fw, fh, ref bgra)) = tab.favicon {
                            c.draw_bgra_scaled(
                                bgra,
                                fw,
                                fh,
                                icon_cx - fav_sz * 0.5,
                                cy - fav_sz * 0.5,
                                fav_sz,
                                fav_sz,
                            );
                        } else if tab.url.starts_with("crimson://") {
                            if let Some((lw, lh, ref lbgra)) = self.logo_bgra {
                                c.draw_bgra_scaled(
                                    lbgra,
                                    lw,
                                    lh,
                                    icon_cx - fav_sz * 0.5,
                                    cy - fav_sz * 0.5,
                                    fav_sz,
                                    fav_sz,
                                );
                            } else {
                                c.icon_crimson_gem(icon_cx, cy, self.scale(6) as f32);
                            }
                        } else if is_active {
                            c.icon_crimson_gem(icon_cx, cy, self.scale(6) as f32);
                        } else {
                            c.icon_globe(icon_cx, cy, self.scale(11) as f32, TEXT_MUTED);
                        }

                        // Tiny crimson dot indicator at bottom-right of a muted pinned tab
                        if tab.pinned && tab.is_muted {
                            c.draw_circle_aa(
                                r.right as f32 - self.scale(7) as f32,
                                r.bottom as f32 - self.scale(7) as f32,
                                self.scale(3) as f32,
                                ACCENT_BRIGHT,
                            );
                        }
                    }
                }
                HitTarget::NewTab => {
                    let is_hover = self.hover_target == HitTarget::NewTab;
                    if is_hover {
                        c.draw_rounded_rect(
                            r.left as f32,
                            r.top as f32,
                            rw,
                            rh,
                            self.scale(8) as f32,
                            BG_BTN_HOVER.with_alpha((BG_BTN_HOVER.a as f32 * ha) as u8),
                            None,
                        );
                    }
                    c.icon_plus(
                        cx,
                        cy,
                        self.scale(11) as f32,
                        if is_hover { TEXT_PRIMARY } else { TEXT_SECONDARY },
                    );
                }
                HitTarget::WinMin => {
                    if macos_ctrl {
                        let rad = self.scale(6) as f32;
                        let is_h = self.hover_target == HitTarget::WinMin;
                        if is_h {
                            c.draw_circle_aa(cx, cy, rad + 2.5, Rgba::new(254, 188, 46, 55));
                        }
                        c.draw_circle_aa(cx, cy, rad, Rgba::rgb(254, 188, 46));
                        c.draw_circle_ring_aa(cx, cy, rad, 1.0, Rgba::new(216, 158, 36, 190));
                        if mac_group_hover {
                            let d = rad * 0.48;
                            c.draw_line_aa(cx - d, cy, cx + d, cy, 1.5, Rgba::rgb(112, 70, 8));
                        }
                    } else {
                        if self.hover_target == HitTarget::WinMin {
                            c.fill_rect(
                                r.left,
                                r.top,
                                r.right - r.left,
                                r.bottom - r.top,
                                BG_BTN_HOVER.with_alpha((BG_BTN_HOVER.a as f32 * ha) as u8),
                            );
                        }
                        c.icon_win_min(cx, cy, self.scale(10) as f32, TEXT_SECONDARY);
                    }
                }
                HitTarget::WinMax => {
                    if macos_ctrl {
                        let rad = self.scale(6) as f32;
                        let is_h = self.hover_target == HitTarget::WinMax;
                        if is_h {
                            c.draw_circle_aa(cx, cy, rad + 2.5, Rgba::new(40, 200, 64, 55));
                        }
                        c.draw_circle_aa(cx, cy, rad, Rgba::rgb(40, 200, 64));
                        c.draw_circle_ring_aa(cx, cy, rad, 1.0, Rgba::new(26, 170, 41, 190));
                        if mac_group_hover {
                            let d = rad * 0.44;
                            let gc = Rgba::rgb(10, 84, 22);
                            c.draw_line_aa(cx - d, cy, cx + d, cy, 1.5, gc);
                            c.draw_line_aa(cx, cy - d, cx, cy + d, 1.5, gc);
                        }
                    } else {
                        if self.hover_target == HitTarget::WinMax {
                            c.fill_rect(
                                r.left,
                                r.top,
                                r.right - r.left,
                                r.bottom - r.top,
                                BG_BTN_HOVER.with_alpha((BG_BTN_HOVER.a as f32 * ha) as u8),
                            );
                        }
                        c.icon_win_max(cx, cy, self.scale(10) as f32, is_max, TEXT_SECONDARY);
                    }
                }
                HitTarget::WinClose => {
                    if macos_ctrl {
                        let rad = self.scale(6) as f32;
                        let is_h = self.hover_target == HitTarget::WinClose;
                        if is_h {
                            c.draw_circle_aa(cx, cy, rad + 2.5, Rgba::new(255, 95, 87, 65));
                        }
                        c.draw_circle_aa(cx, cy, rad, Rgba::rgb(255, 95, 87));
                        c.draw_circle_ring_aa(cx, cy, rad, 1.0, Rgba::new(224, 68, 62, 190));
                        if mac_group_hover {
                            let d = rad * 0.38;
                            let gc = Rgba::rgb(78, 16, 14);
                            c.draw_line_aa(cx - d, cy - d, cx + d, cy + d, 1.5, gc);
                            c.draw_line_aa(cx + d, cy - d, cx - d, cy + d, 1.5, gc);
                        }
                    } else {
                        let is_hover = self.hover_target == HitTarget::WinClose;
                        if is_hover {
                            c.fill_rect(
                                r.left,
                                r.top,
                                r.right - r.left,
                                r.bottom - r.top,
                                BG_BTN_CLOSE_HOVER.with_alpha((255.0 * ha) as u8),
                            );
                        }
                        c.icon_win_close(
                            cx,
                            cy,
                            self.scale(10) as f32,
                            if is_hover { TEXT_PRIMARY } else { TEXT_SECONDARY },
                        );
                    }
                }
                _ => {}
            }
        }

        // Pass 2: Draw Tab Mute & Tab Close 'x' buttons ON TOP of tab pill backgrounds
        for region in &self.hit_regions {
            match region.target {
                HitTarget::TabClose(i) => {
                    let r = region.rect;
                    let rw = (r.right - r.left) as f32;
                    let rh = (r.bottom - r.top) as f32;
                    let cx = (r.left + r.right) as f32 * 0.5;
                    let cy = (r.top + r.bottom) as f32 * 0.5;
                    let is_hover = self.hover_target == HitTarget::TabClose(i);
                    let tab_active = i == self.active_tab;
                    let tab_hover = matches!(
                        self.hover_target,
                        HitTarget::Tab(h) | HitTarget::TabClose(h) | HitTarget::TabMute(h) if h == i
                    );
                    if tab_active || tab_hover {
                        if is_hover {
                            c.draw_rounded_rect(
                                r.left as f32,
                                r.top as f32,
                                rw,
                                rh,
                                self.scale(5) as f32,
                                ACCENT_CRIMSON,
                                None,
                            );
                        }
                        c.icon_close(
                            cx,
                            cy,
                            self.scale(9) as f32,
                            if is_hover { TEXT_PRIMARY } else { TEXT_SECONDARY },
                        );
                    }
                }
                HitTarget::TabMute(i) => {
                    let Some(tab) = self.tabs.get(i) else { continue; };
                    let r = region.rect;
                    let rw = (r.right - r.left) as f32;
                    let rh = (r.bottom - r.top) as f32;
                    let cx = (r.left + r.right) as f32 * 0.5;
                    let cy = (r.top + r.bottom) as f32 * 0.5;
                    let is_hover = self.hover_target == HitTarget::TabMute(i);
                    let tab_active = i == self.active_tab;
                    let tab_hover = matches!(
                        self.hover_target,
                        HitTarget::Tab(h) | HitTarget::TabClose(h) | HitTarget::TabMute(h) if h == i
                    );
                    if tab.is_muted || is_hover || (tab_active && tab_hover) {
                        if is_hover || tab.is_muted {
                            c.draw_rounded_rect(
                                r.left as f32,
                                r.top as f32,
                                rw,
                                rh,
                                self.scale(5) as f32,
                                if is_hover { BG_BTN_HOVER } else { Rgba::new(225, 29, 72, 34) },
                                None,
                            );
                        }
                        c.icon_speaker(
                            cx,
                            cy,
                            self.scale(10) as f32,
                            tab.is_muted,
                            if tab.is_muted || is_hover { TEXT_PRIMARY } else { TEXT_MUTED },
                        );
                    }
                }
                _ => {}
            }
        }

        // --- Row 2: Omnibox with Crimson Halo + Minimal Vector Buttons ---
        let active = self.tabs.get(self.active_tab);
        let can_back = active.map(|t| t.can_go_back).unwrap_or(false);
        let can_fwd = active.map(|t| t.can_go_forward).unwrap_or(false);
        let loading = active.map(|t| t.is_loading).unwrap_or(false);
        let cur_url = active.map(|t| t.url.as_str()).unwrap_or("");
        let is_bm = self.store.is_bookmarked(cur_url);
        let adblock_on = self.store.adblocker.is_enabled();
        let active_dl = self.store.active_downloads_count();

        let om = self.omnibox_rect;
        let om_w = (om.right - om.left) as f32;
        let om_h = (om.bottom - om.top) as f32;
        let om_rad = self.scale(10) as f32;

        let fa = self.omnibox_focus_anim.clamp(0.0, 1.0);
        if fa > 0.01 {
            c.draw_rounded_glow(
                om.left as f32,
                om.top as f32,
                om_w,
                om_h,
                om_rad,
                (self.scale(2) as f32) + (self.scale(4) as f32) * fa,
                accent_main.with_alpha((105.0 * fa) as u8),
            );
        }
        let om_bg = if self.hover_target == HitTarget::Omnibox && !self.omnibox_focused {
            BG_OMNIBOX_HOVER
        } else {
            BG_OMNIBOX
        };
        let focus_brd = if incog { Rgba::rgb(168, 85, 247) } else { BORDER_OMNIBOX_FOCUS };
        let border_col = lerp_rgba(BORDER_OMNIBOX, focus_brd, fa);
        let om_border = (border_col, 1.0 + 0.45 * fa);
        c.draw_rounded_rect(
            om.left as f32,
            om.top as f32,
            om_w,
            om_h,
            om_rad,
            om_bg,
            Some(om_border),
        );

        // Leading icon inside Omnibox (Search lens / HTTPS lock / Crimson gem)
        let lead_cx = om.left as f32 + self.scale(16) as f32;
        let lead_cy = (om.top + om.bottom) as f32 * 0.5;
        if cur_url.starts_with("crimson://newtab") || cur_url.is_empty() {
            c.icon_search(lead_cx, lead_cy, self.scale(12) as f32, TEXT_MUTED);
        } else if cur_url.starts_with("crimson://") {
            c.icon_crimson_gem(lead_cx, lead_cy, self.scale(6) as f32);
        } else if cur_url.starts_with("https://") {
            c.icon_lock(lead_cx, lead_cy, self.scale(12) as f32, SEC_HTTPS);
        } else {
            c.icon_lock(lead_cx, lead_cy, self.scale(12) as f32, SEC_WARN);
        }

        // Toolbar buttons & inside-omnibox controls
        for region in &self.hit_regions {
            let r = region.rect;
            let rw = (r.right - r.left) as f32;
            let rh = (r.bottom - r.top) as f32;
            let cx = (r.left + r.right) as f32 * 0.5;
            let cy = (r.top + r.bottom) as f32 * 0.5;
            let is_hover = self.hover_target == region.target;
            let icon_s = self.scale(13) as f32;

            match region.target {
                HitTarget::Back => {
                    if is_hover && can_back {
                        c.draw_rounded_rect(r.left as f32, r.top as f32, rw, rh, self.scale(7) as f32, BG_BTN_HOVER, None);
                    }
                    c.icon_chevron_left(cx, cy, icon_s, if can_back { TEXT_PRIMARY } else { TEXT_DISABLED });
                }
                HitTarget::Forward => {
                    if is_hover && can_fwd {
                        c.draw_rounded_rect(r.left as f32, r.top as f32, rw, rh, self.scale(7) as f32, BG_BTN_HOVER, None);
                    }
                    c.icon_chevron_right(cx, cy, icon_s, if can_fwd { TEXT_PRIMARY } else { TEXT_DISABLED });
                }
                HitTarget::ReloadStop => {
                    if is_hover {
                        c.draw_rounded_rect(r.left as f32, r.top as f32, rw, rh, self.scale(7) as f32, BG_BTN_HOVER, None);
                    }
                    if loading {
                        c.icon_close(cx, cy, self.scale(11) as f32, ACCENT_BRIGHT);
                    } else {
                        c.icon_reload(cx, cy, self.scale(12) as f32, TEXT_PRIMARY);
                    }
                }
                HitTarget::BookmarkStar => {
                    if is_hover {
                        c.draw_rounded_rect(r.left as f32, r.top as f32, rw, rh, self.scale(6) as f32, BG_BTN_HOVER, None);
                    }
                    c.icon_bookmark(
                        cx,
                        cy,
                        self.scale(12) as f32,
                        is_bm,
                        if is_bm { ACCENT_BRIGHT } else { TEXT_MUTED },
                    );
                }
                HitTarget::AdBlock => {
                    let site_shield_on = adblock_on
                        && extract_web_host(cur_url)
                            .map(|h| !self.store.adblocker.is_site_whitelisted(&h))
                            .unwrap_or(true);
                    if is_hover || ShieldIsland::is_visible() {
                        c.draw_rounded_rect(
                            r.left as f32,
                            r.top as f32,
                            rw,
                            rh,
                            self.scale(6) as f32,
                            if site_shield_on { BG_SHIELD_ON } else { BG_BTN_HOVER },
                            None,
                        );
                    }
                    c.icon_shield(cx, cy, self.scale(14) as f32, site_shield_on, TEXT_MUTED);
                    // Tiny bright notification dot when ads blocked on current tab
                    if site_shield_on && active.map(|t| t.blocked_on_tab).unwrap_or(0) > 0 {
                        c.draw_circle_aa(
                            r.right as f32 - self.scale(5) as f32,
                            r.top as f32 + self.scale(6) as f32,
                            self.scale(3) as f32,
                            ACCENT_GLOW,
                        );
                    }
                }
                HitTarget::ZoomBadge => {
                    c.draw_rounded_rect(
                        r.left as f32,
                        r.top as f32,
                        rw,
                        rh,
                        self.scale(7) as f32,
                        if is_hover { BG_BTN_HOVER } else { BG_OMNIBOX },
                        Some((BORDER_OMNIBOX, 1.0)),
                    );
                }
                HitTarget::IncognitoBtn => {
                    if incog {
                        c.draw_rounded_rect(
                            r.left as f32,
                            r.top as f32,
                            rw,
                            rh,
                            self.scale(8) as f32,
                            if is_hover { Rgba::new(147, 51, 234, 90) } else { Rgba::new(147, 51, 234, 58) },
                            Some((Rgba::new(192, 132, 252, 160), 1.0)),
                        );
                        c.icon_incognito(
                            r.left as f32 + self.scale(15) as f32,
                            cy,
                            self.scale(13) as f32,
                            Rgba::rgb(233, 213, 255),
                        );
                    } else {
                        if is_hover {
                            c.draw_rounded_rect(r.left as f32, r.top as f32, rw, rh, self.scale(7) as f32, BG_BTN_HOVER, None);
                        }
                        c.icon_incognito(
                            cx,
                            cy,
                            self.scale(13) as f32,
                            if is_hover { Rgba::rgb(192, 132, 252) } else { TEXT_SECONDARY },
                        );
                    }
                }
                HitTarget::SplitViewBtn => {
                    let active = self.split_pane_index().is_some();
                    if is_hover || active {
                        c.draw_rounded_rect(
                            r.left as f32,
                            r.top as f32,
                            rw,
                            rh,
                            self.scale(7) as f32,
                            if active { BG_SHIELD_ON } else { BG_BTN_HOVER },
                            None,
                        );
                    }
                    c.icon_split_view(
                        cx,
                        cy,
                        self.scale(13) as f32,
                        active,
                        if active { ACCENT_GLOW } else { TEXT_SECONDARY },
                    );
                }
                HitTarget::ScreenshotBtn => {
                    if is_hover {
                        c.draw_rounded_rect(r.left as f32, r.top as f32, rw, rh, self.scale(7) as f32, BG_BTN_HOVER, None);
                    }
                    c.icon_camera(
                        cx,
                        cy,
                        self.scale(13) as f32,
                        if is_hover { ACCENT_GLOW } else { TEXT_SECONDARY },
                    );
                }
                HitTarget::ExtensionsBtn => {
                    let ext_on = self.store.extensions.enabled_count();
                    if is_hover || ext_on > 0 {
                        c.draw_rounded_rect(
                            r.left as f32,
                            r.top as f32,
                            rw,
                            rh,
                            self.scale(7) as f32,
                            if is_hover { BG_BTN_HOVER } else { Rgba::new(225, 29, 72, 34) },
                            None,
                        );
                    }
                    c.icon_puzzle(
                        cx,
                        cy,
                        self.scale(13) as f32,
                        if ext_on > 0 { ACCENT_GLOW } else { TEXT_SECONDARY },
                    );
                    if ext_on > 0 {
                        c.draw_circle_aa(
                            r.right as f32 - self.scale(6) as f32,
                            r.top as f32 + self.scale(6) as f32,
                            self.scale(3) as f32,
                            ACCENT_BRIGHT,
                        );
                    }
                }
                HitTarget::Downloads => {
                    if is_hover || active_dl > 0 {
                        c.draw_rounded_rect(
                            r.left as f32,
                            r.top as f32,
                            rw,
                            rh,
                            self.scale(7) as f32,
                            if active_dl > 0 { BG_SHIELD_ON } else { BG_BTN_HOVER },
                            None,
                        );
                    }
                    c.icon_download(
                        cx,
                        cy,
                        self.scale(13) as f32,
                        if active_dl > 0 { ACCENT_GLOW } else { TEXT_SECONDARY },
                    );
                }
                HitTarget::HistoryPage => {
                    if is_hover {
                        c.draw_rounded_rect(r.left as f32, r.top as f32, rw, rh, self.scale(7) as f32, BG_BTN_HOVER, None);
                    }
                    c.icon_history(cx, cy, self.scale(13) as f32, TEXT_SECONDARY);
                }
                HitTarget::DevTools => {
                    if is_hover {
                        c.draw_rounded_rect(r.left as f32, r.top as f32, rw, rh, self.scale(7) as f32, BG_BTN_HOVER, None);
                    }
                    c.icon_devtools(cx, cy, self.scale(13) as f32, TEXT_SECONDARY);
                }
                HitTarget::MenuSettings => {
                    if is_hover {
                        c.draw_rounded_rect(r.left as f32, r.top as f32, rw, rh, self.scale(7) as f32, BG_BTN_HOVER, None);
                    }
                    c.icon_menu(cx, cy, self.scale(13) as f32, TEXT_PRIMARY);
                }
                _ => {}
            }
        }

        // --- Optional Bookmarks Bar ---
        if self.store.settings.read().show_bookmarks_bar {
            let bm_h = self.scale(BOOKMARKS_BAR_H);
            c.fill_rect(0, cur_y, w, bm_h, BG_BOOKMARKS);
            c.fill_rect(0, cur_y + bm_h - 1, w, 1, BORDER_HAIRLINE);
            for region in &self.hit_regions {
                if let HitTarget::BookmarkBarItem(_) = region.target {
                    if self.hover_target == region.target {
                        let r = region.rect;
                        c.draw_rounded_rect(
                            r.left as f32,
                            r.top as f32,
                            (r.right - r.left) as f32,
                            (r.bottom - r.top) as f32,
                            self.scale(6) as f32,
                            BG_BTN_HOVER,
                            None,
                        );
                    }
                }
            }
            cur_y += bm_h;
        }

        // --- Optional Find Bar ---
        if self.find_open {
            let fh = self.scale(FIND_BAR_H);
            let pad = self.scale(8);
            c.fill_rect(0, cur_y, w, fh, BG_FINDBAR);
            c.fill_rect(0, cur_y + fh - 1, w, 1, ACCENT_CRIMSON);
            let box_x = (pad + self.scale(56)) as f32;
            let box_y = (cur_y + self.scale(6)) as f32;
            let box_w = self.scale(260) as f32;
            let box_h = (fh - self.scale(12)) as f32;
            c.draw_rounded_rect(
                box_x,
                box_y,
                box_w,
                box_h,
                self.scale(7) as f32,
                BG_OMNIBOX,
                Some((BORDER_OMNIBOX_FOCUS, 1.2)),
            );

            for region in &self.hit_regions {
                let r = region.rect;
                let rw = (r.right - r.left) as f32;
                let rh = (r.bottom - r.top) as f32;
                let cx = (r.left + r.right) as f32 * 0.5;
                let cy = (r.top + r.bottom) as f32 * 0.5;
                let is_hover = self.hover_target == region.target;
                match region.target {
                    HitTarget::FindPrev => {
                        if is_hover {
                            c.draw_rounded_rect(r.left as f32, r.top as f32, rw, rh, self.scale(6) as f32, BG_BTN_HOVER, None);
                        }
                        c.icon_chevron_left(cx, cy, self.scale(11) as f32, TEXT_PRIMARY);
                    }
                    HitTarget::FindNext => {
                        if is_hover {
                            c.draw_rounded_rect(r.left as f32, r.top as f32, rw, rh, self.scale(6) as f32, BG_BTN_HOVER, None);
                        }
                        c.icon_chevron_right(cx, cy, self.scale(11) as f32, TEXT_PRIMARY);
                    }
                    HitTarget::FindClose => {
                        if is_hover {
                            c.draw_rounded_rect(r.left as f32, r.top as f32, rw, rh, self.scale(6) as f32, ACCENT_CRIMSON, None);
                        }
                        c.icon_close(cx, cy, self.scale(10) as f32, TEXT_PRIMARY);
                    }
                    _ => {}
                }
            }
            cur_y += fh;
        }

        // Smoothly animated 2px luminous crimson loading progress bar with shimmer & fade-out
        if let Some(tab) = active {
            if tab.is_loading || tab.progress_alpha > 0.01 {
                c.draw_shimmer_progress(
                    0,
                    (cur_y - 2).max(0),
                    w,
                    2,
                    tab.display_progress,
                    self.shimmer_phase,
                    tab.progress_alpha,
                );
            }
        }
    }

    unsafe fn render_chrome_text(&self, hdc: HDC) {
        let _ = SetBkMode(hdc, TRANSPARENT);

        // Tab titles (pinned tabs are compact icon-only pills)
        for region in &self.hit_regions {
            if let HitTarget::Tab(i) = region.target {
                let Some(tab) = self.tabs.get(i) else { continue; };
                if tab.pinned {
                    continue;
                }
                let is_active = i == self.active_tab;
                let right_reserve = if tab.is_muted { self.scale(48) } else { self.scale(28) };
                let tr = RECT {
                    left: region.rect.left + self.scale(28),
                    top: region.rect.top,
                    right: (region.rect.right - right_reserve).max(region.rect.left + self.scale(32)),
                    bottom: region.rect.bottom,
                };
                SelectObject(
                    hdc,
                    if is_active {
                        self.font_ui_bold.into()
                    } else {
                        self.font_ui.into()
                    },
                );
                SetTextColor(
                    hdc,
                    if is_active {
                        TEXT_PRIMARY.to_colorref()
                    } else {
                        TEXT_SECONDARY.to_colorref()
                    },
                );
                draw_text_ellipsis(
                    hdc,
                    &tab.title,
                    tr,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
            } else if region.target == HitTarget::IncognitoBtn && self.store.is_incognito {
                SelectObject(hdc, self.font_small.into());
                SetTextColor(hdc, Rgba::rgb(233, 213, 255).to_colorref());
                let lbl = if self.store.get_settings().is_english() {
                    "Private"
                } else {
                    "Инкогнито"
                };
                let tr = RECT {
                    left: region.rect.left + self.scale(26),
                    top: region.rect.top,
                    right: region.rect.right - self.scale(6),
                    bottom: region.rect.bottom,
                };
                draw_text_ellipsis(hdc, lbl, tr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            } else if region.target == HitTarget::ZoomBadge {
                let zoom_pct = self
                    .tabs
                    .get(self.active_tab)
                    .map(|t| t.zoom_percent)
                    .unwrap_or(100);
                SelectObject(hdc, self.font_small.into());
                SetTextColor(hdc, TEXT_PRIMARY.to_colorref());
                let lbl = format!("{zoom_pct}%");
                draw_text_ellipsis(hdc, &lbl, region.rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
        }

        // Bookmarks bar titles
        if self.store.settings.read().show_bookmarks_bar {
            let bookmarks = self.store.list_bookmarks();
            SelectObject(hdc, self.font_small.into());
            for region in &self.hit_regions {
                if let HitTarget::BookmarkBarItem(i) = region.target {
                    let Some(bm) = bookmarks.get(i) else { continue; };
                    let is_hover = self.hover_target == HitTarget::BookmarkBarItem(i);
                    SetTextColor(
                        hdc,
                        if is_hover {
                            TEXT_PRIMARY.to_colorref()
                        } else {
                            TEXT_SECONDARY.to_colorref()
                        },
                    );
                    let mut tr = region.rect;
                    tr.left += self.scale(8);
                    tr.right -= self.scale(8);
                    draw_text_ellipsis(
                        hdc,
                        &bm.title,
                        tr,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                }
            }
        }

        // Find bar label & count
        if self.find_open {
            let mut y = self.scale(TAB_BAR_H) + self.scale(TOOLBAR_H);
            if self.store.settings.read().show_bookmarks_bar {
                y += self.scale(BOOKMARKS_BAR_H);
            }
            let fh = self.scale(FIND_BAR_H);
            let pad = self.scale(8);
            SelectObject(hdc, self.font_small.into());
            SetTextColor(hdc, TEXT_MUTED.to_colorref());
            let find_lbl = if self.store.get_settings().is_english() {
                "Find:"
            } else {
                "Поиск:"
            };
            draw_text_ellipsis(
                hdc,
                find_lbl,
                RECT {
                    left: pad,
                    top: y,
                    right: pad + self.scale(52),
                    bottom: y + fh,
                },
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            if !self.find_query.is_empty() {
                let count_str = format!("{} / {}", self.find_active.max(0), self.find_count.max(0));
                SetTextColor(
                    hdc,
                    if self.find_count == 0 {
                        ACCENT_BRIGHT.to_colorref()
                    } else {
                        TEXT_SECONDARY.to_colorref()
                    },
                );
                let box_right = pad + self.scale(56 + 260);
                draw_text_ellipsis(
                    hdc,
                    &count_str,
                    RECT {
                        left: box_right + self.scale(6),
                        top: y,
                        right: box_right + self.scale(68),
                        bottom: y + fh,
                    },
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
            }
        }
    }

    fn nc_hit_test(&self, screen_x: i32, screen_y: i32) -> isize {
        if self.is_fullscreen {
            return HTCLIENT as isize;
        }
        let mut pt = POINT {
            x: screen_x,
            y: screen_y,
        };
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut pt);
        }
        let is_max = unsafe { IsZoomed(self.hwnd).as_bool() };
        let b = self.scale(6);

        if !is_max {
            let left = pt.x < b;
            let right = pt.x >= self.width - b;
            let top = pt.y < b;
            let bottom = pt.y >= self.height - b;

            if top && left {
                return HTTOPLEFT as isize;
            }
            if top && right {
                return HTTOPRIGHT as isize;
            }
            if bottom && left {
                return HTBOTTOMLEFT as isize;
            }
            if bottom && right {
                return HTBOTTOMRIGHT as isize;
            }
            if top {
                return HTTOP as isize;
            }
            if bottom {
                return HTBOTTOM as isize;
            }
            if left {
                return HTLEFT as isize;
            }
            if right {
                return HTRIGHT as isize;
            }
        }

        // Draggable empty space inside the integrated tab strip!
        if pt.y >= 0 && pt.y < self.scale(TAB_BAR_H) && self.hit_test(pt.x, pt.y) == HitTarget::None {
            return HTCAPTION as isize;
        }

        HTCLIENT as isize
    }

    fn begin_shutdown(&mut self) -> bool {
        if self.closing {
            return true;
        }
        self.closing = true;
        self.store.set_closing(true);

        let urls: Vec<String> = self.tabs.iter().map(|t| t.url.clone()).collect();
        self.store.save_session(urls, self.active_tab);

        if self.store.browser_count() == 0 {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            cef::quit_message_loop();
            return false;
        }

        for tab in &self.tabs {
            if let Some(b) = tab.browser.as_ref() {
                if let Some(host) = b.host() {
                    host.close_browser(1);
                }
            }
        }
        false
    }
}

// ---------------------------------------------------------------------------
// Win32 Window Procedures
// ---------------------------------------------------------------------------

unsafe extern "system" fn main_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCCALCSIZE => {
            if wparam.0 != 0 {
                let ncc = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
                if IsZoomed(hwnd).as_bool() {
                    let dpi = GetDpiForWindow(hwnd).max(96);
                    let fx = GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    let fy = GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    ncc.rgrc[0].left += fx;
                    ncc.rgrc[0].right -= fx;
                    ncc.rgrc[0].top += fy;
                    ncc.rgrc[0].bottom -= fy;
                }
                return LRESULT(0);
            }
        }
        WM_NCHITTEST => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut hit = HTCLIENT as isize;
            SHELL.with(|cell| {
                if let Ok(guard) = cell.try_borrow() {
                    if let Some(shell) = guard.as_ref() {
                        hit = shell.nc_hit_test(x, y);
                    }
                }
            });
            return LRESULT(hit);
        }
        WM_GETMINMAXINFO => {
            let mmi = &mut *(lparam.0 as *mut MINMAXINFO);
            mmi.ptMinTrackSize.x = 640;
            mmi.ptMinTrackSize.y = 420;
            return LRESULT(0);
        }
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut _);
            SetTextColor(hdc, TEXT_PRIMARY.to_colorref());
            SetBkColor(hdc, BG_OMNIBOX.to_colorref());
            let br = if lparam.0 != 0 {
                OMNIBOX_BRUSH_RAW.load(Ordering::Relaxed)
            } else {
                FINDBOX_BRUSH_RAW.load(Ordering::Relaxed)
            };
            return LRESULT(br);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            SHELL.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(shell) = guard.as_mut() {
                        shell.paint();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_MOVE => {
            CrimsonContextMenu::hide();
            OmniboxPopup::hide();
            ShieldIsland::hide();
            SHELL.with(|cell| {
                if let Ok(guard) = cell.try_borrow() {
                    if let Some(shell) = guard.as_ref() {
                        let (ax, ay) = shell.downloads_island_anchor();
                        DownloadsIsland::reposition_and_refresh(ax, ay);
                    }
                }
            });
            return LRESULT(0);
        }
        WM_SIZE => {
            CrimsonContextMenu::hide();
            OmniboxPopup::hide();
            ShieldIsland::hide();
            let w = (lparam.0 & 0xFFFF) as i16 as i32;
            let h = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            SHELL.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(shell) = guard.as_mut() {
                        shell.width = w.max(1);
                        shell.height = h.max(1);
                        shell.layout_controls();
                        shell.sync_active_tab_visibility();
                        shell.invalidate_chrome();
                        let (ax, ay) = shell.downloads_island_anchor();
                        DownloadsIsland::reposition_and_refresh(ax, ay);
                    }
                }
            });
            return LRESULT(0);
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as u32;
            SHELL.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(shell) = guard.as_mut() {
                        shell.dpi = new_dpi.max(96);
                        let (f1, f2, f3, f4) = create_fonts(shell.dpi);
                        let _ = DeleteObject(shell.font_ui.into());
                        let _ = DeleteObject(shell.font_ui_bold.into());
                        let _ = DeleteObject(shell.font_small.into());
                        let _ = DeleteObject(shell.font_omnibox.into());
                        shell.font_ui = f1;
                        shell.font_ui_bold = f2;
                        shell.font_small = f3;
                        shell.font_omnibox = f4;
                        SendMessageW(
                            shell.omnibox_hwnd,
                            WM_SETFONT,
                            Some(WPARAM(shell.font_omnibox.0 as usize)),
                            Some(LPARAM(1)),
                        );
                        SendMessageW(
                            shell.findbox_hwnd,
                            WM_SETFONT,
                            Some(WPARAM(shell.font_ui.0 as usize)),
                            Some(LPARAM(1)),
                        );
                        shell.layout_controls();
                        shell.sync_active_tab_visibility();
                        shell.invalidate_chrome();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            SHELL.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(shell) = guard.as_mut() {
                        shell.on_mouse_move(x, y);
                    }
                }
            });
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            SHELL.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(shell) = guard.as_mut() {
                        shell.tracking_mouse = false;
                        if shell.hover_target != HitTarget::None {
                            shell.hover_target = HitTarget::None;
                            shell.invalidate_chrome();
                        }
                    }
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            CrimsonContextMenu::hide();
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            SHELL.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(shell) = guard.as_mut() {
                        shell.on_left_click(x, y);
                    }
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => {
            SHELL.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(shell) = guard.as_mut() {
                        shell.on_left_up();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_MBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            SHELL.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(shell) = guard.as_mut() {
                        shell.on_middle_click(x, y);
                    }
                }
            });
            return LRESULT(0);
        }
        WM_RBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            SHELL.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(shell) = guard.as_mut() {
                        shell.on_right_click(x, y);
                    }
                }
            });
            return LRESULT(0);
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                let mut cursor_hand = false;
                let mut cursor_split = false;
                SHELL.with(|cell| {
                    if let Ok(guard) = cell.try_borrow() {
                        if let Some(shell) = guard.as_ref() {
                            cursor_split = shell.dragging_split
                                || shell.hover_target == HitTarget::SplitDivider;
                            cursor_hand = !cursor_split
                                && !matches!(
                                    shell.hover_target,
                                    HitTarget::None
                                        | HitTarget::Omnibox
                                        | HitTarget::WinMin
                                        | HitTarget::WinMax
                                        | HitTarget::WinClose
                                );
                        }
                    }
                });
                if cursor_split {
                    if let Ok(c) = LoadCursorW(None, IDC_SIZEWE) {
                        SetCursor(Some(c));
                        return LRESULT(1);
                    }
                }
                if cursor_hand {
                    if let Ok(c) = LoadCursorW(None, IDC_HAND) {
                        SetCursor(Some(c));
                        return LRESULT(1);
                    }
                }
            }
        }
        WM_TIMER => {
            if wparam.0 == TIMER_CHROME_ANIM {
                SHELL.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(shell) = guard.as_mut() {
                            shell.tick_animations();
                        }
                    }
                });
                return LRESULT(0);
            }
        }
        WM_COMMAND => {
            let ctrl_id = wparam.0 & 0xFFFF;
            let notif = ((wparam.0 >> 16) & 0xFFFF) as u32;
            SHELL.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(shell) = guard.as_mut() {
                        if ctrl_id == ID_OMNIBOX {
                            if notif == EN_SETFOCUS {
                                shell.omnibox_focused = true;
                                shell.ensure_anim_timer();
                                shell.invalidate_chrome();
                                shell.refresh_omnibox_popup();
                            } else if notif == EN_CHANGE {
                                if !SUPPRESS_OMNI_CHANGE.load(Ordering::Relaxed) && shell.omnibox_focused {
                                    shell.refresh_omnibox_popup();
                                }
                            } else if notif == EN_KILLFOCUS {
                                shell.omnibox_focused = false;
                                OmniboxPopup::hide();
                                shell.sync_omnibox_text();
                                shell.ensure_anim_timer();
                                shell.invalidate_chrome();
                            }
                        } else if ctrl_id == ID_FINDBOX && notif == EN_CHANGE {
                            shell.run_find(true, false);
                        }
                    }
                }
            });
            return LRESULT(0);
        }
        WM_CRIMSON_EVENT => {
            SHELL.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(shell) = guard.as_mut() {
                        shell.process_events();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_CRIMSON_COMMAND => {
            SHELL.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(shell) = guard.as_mut() {
                        shell.process_ui_commands();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_CLOSE => {
            let mut allow_destroy = false;
            SHELL.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(shell) = guard.as_mut() {
                        allow_destroy = shell.begin_shutdown();
                    }
                }
            });
            if allow_destroy {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            return LRESULT(0);
        }
        WM_DESTROY => {
            let _ = KillTimer(Some(hwnd), TIMER_CHROME_ANIM);
            ShieldIsland::destroy();
            OmniboxPopup::destroy();
            CrimsonContextMenu::destroy();
            DownloadsIsland::destroy();
            MAIN_HWND_RAW.store(0, Ordering::Relaxed);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn omnibox_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let orig = OMNIBOX_ORIG_PROC.load(Ordering::Relaxed);
    let orig_fn: WNDPROC = std::mem::transmute(orig);

    match msg {
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
            let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;

            if vk == VK_DOWN.0 {
                if OmniboxPopup::move_selection(1).is_some() {
                    return LRESULT(0);
                }
            } else if vk == VK_UP.0 {
                if OmniboxPopup::move_selection(-1).is_some() {
                    return LRESULT(0);
                }
            } else if vk == VK_RETURN.0 {
                if let Some(sug) = OmniboxPopup::take_selected() {
                    SHELL.with(|cell| {
                        if let Ok(mut guard) = cell.try_borrow_mut() {
                            if let Some(shell) = guard.as_mut() {
                                shell.omnibox_focused = false;
                                match sug.kind {
                                    SuggestionKind::OpenTab(idx) => {
                                        shell.activate_tab(idx);
                                        if let Some(b) = shell.active_browser() {
                                            if let Some(host) = b.host() {
                                                host.set_focus(1);
                                            }
                                        }
                                    }
                                    _ => shell.navigate_active(&sug.target),
                                }
                            }
                        }
                    });
                    return LRESULT(0);
                }
                OmniboxPopup::hide();
                let input = get_window_text(hwnd);
                SHELL.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(shell) = guard.as_mut() {
                            shell.omnibox_focused = false;
                            shell.navigate_active(&input);
                        }
                    }
                });
                return LRESULT(0);
            } else if vk == VK_ESCAPE.0 {
                if OmniboxPopup::is_visible() {
                    OmniboxPopup::hide();
                    return LRESULT(0);
                }
                SHELL.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(shell) = guard.as_mut() {
                            shell.omnibox_focused = false;
                            shell.sync_omnibox_text();
                            if let Some(b) = shell.active_browser() {
                                if let Some(host) = b.host() {
                                    host.set_focus(1);
                                }
                            }
                            shell.invalidate_chrome();
                        }
                    }
                });
                return LRESULT(0);
            } else if ctrl && shift && vk == 0x4E {
                dispatch_shortcut_from_edit(BrowserShortcut::NewIncognitoWindow);
                return LRESULT(0);
            } else if ctrl && !shift && vk == 0x41 {
                SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                return LRESULT(0);
            } else if ctrl && !shift && vk == 0x54 {
                dispatch_shortcut_from_edit(BrowserShortcut::NewTab);
                return LRESULT(0);
            } else if ctrl && !shift && vk == 0x57 {
                dispatch_shortcut_from_edit(BrowserShortcut::CloseTab);
                return LRESULT(0);
            } else if ctrl && !shift && vk == 0x46 {
                dispatch_shortcut_from_edit(BrowserShortcut::Find);
                return LRESULT(0);
            } else if vk == 0x74 {
                dispatch_shortcut_from_edit(BrowserShortcut::Reload);
                return LRESULT(0);
            } else if vk == 0x7B {
                dispatch_shortcut_from_edit(BrowserShortcut::DevTools);
                return LRESULT(0);
            }
        }
        WM_CHAR => {
            if wparam.0 == 13 || wparam.0 == 27 {
                return LRESULT(0);
            }
        }
        WM_LBUTTONDOWN => {
            if GetFocus() != hwnd {
                let _ = SetFocus(Some(hwnd));
                SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                return LRESULT(0);
            }
        }
        _ => {}
    }

    CallWindowProcW(orig_fn, hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn findbox_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let orig = FINDBOX_ORIG_PROC.load(Ordering::Relaxed);
    let orig_fn: WNDPROC = std::mem::transmute(orig);

    match msg {
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
            if vk == VK_RETURN.0 {
                SHELL.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(shell) = guard.as_mut() {
                            shell.run_find(!shift, true);
                        }
                    }
                });
                return LRESULT(0);
            } else if vk == VK_ESCAPE.0 {
                SHELL.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(shell) = guard.as_mut() {
                            shell.close_find_bar();
                        }
                    }
                });
                return LRESULT(0);
            }
        }
        WM_CHAR => {
            if wparam.0 == 13 || wparam.0 == 27 {
                return LRESULT(0);
            }
        }
        _ => {}
    }

    CallWindowProcW(orig_fn, hwnd, msg, wparam, lparam)
}

fn dispatch_shortcut_from_edit(sc: BrowserShortcut) {
    SHELL.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(shell) = guard.as_mut() {
                shell.handle_shortcut(sc);
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

unsafe fn create_fonts(dpi: u32) -> (HFONT, HFONT, HFONT, HFONT) {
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
        make(9, FW_NORMAL.0 as i32),
        make(9, FW_SEMIBOLD.0 as i32),
        make(8, FW_NORMAL.0 as i32),
        make(10, FW_NORMAL.0 as i32),
    )
}

unsafe fn draw_text_ellipsis(hdc: HDC, text: &str, mut rect: RECT, flags: DRAW_TEXT_FORMAT) {
    let mut wide: Vec<u16> = OsStr::new(text).encode_wide().collect();
    if wide.is_empty() {
        return;
    }
    let _ = DrawTextW(hdc, &mut wide, &mut rect, flags | DT_NOPREFIX);
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn get_window_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let read = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..read as usize])
    }
}

fn copy_to_clipboard(hwnd: HWND, text: &str) {
    let wide = to_wide(text);
    let byte_len = wide.len() * std::mem::size_of::<u16>();
    unsafe {
        if OpenClipboard(Some(hwnd)).is_ok() {
            let _ = EmptyClipboard();
            if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) {
                let ptr = GlobalLock(hmem);
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
                    let _ = GlobalUnlock(hmem);
                    let _ = SetClipboardData(
                        CF_UNICODETEXT_VAL,
                        Some(windows::Win32::Foundation::HANDLE(hmem.0)),
                    );
                }
            }
            let _ = CloseClipboard();
        }
    }
}

fn spawn_incognito_window(url: Option<&str>) {
    if let Ok(exe) = std::env::current_exe() {
        let mut cmd = std::process::Command::new(exe);
        cmd.arg("--incognito");
        if let Some(u) = url {
            if !u.is_empty() {
                cmd.arg(u);
            }
        }
        let _ = cmd.spawn();
    }
}
