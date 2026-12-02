use crate::cef_engine::{BrowserEvent, EventBus};
use crate::config::resolve_omnibox_input;
use crate::storage::BrowserStore;
use crate::ui::canvas::PixelCanvas;
use crate::ui::theme::*;
use std::cell::RefCell;
use std::collections::HashSet;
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

const TIMER_OMNI_ANIM: usize = 91;

thread_local! {
    static OMNI_POPUP: RefCell<Option<OmniboxPopupState>> = const { RefCell::new(None) };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuggestionKind {
    Search,
    DirectUrl,
    OpenTab(usize),
    Bookmark,
    Pinned,
    History,
}

#[derive(Debug, Clone)]
pub struct OmniboxSuggestion {
    pub kind: SuggestionKind,
    pub title: String,
    pub subtitle: String,
    pub target: String,
}

pub fn build_suggestions(
    query: &str,
    store: &BrowserStore,
    open_tabs: &[(usize, String, String)],
    active_tab: usize,
) -> Vec<OmniboxSuggestion> {
    let q = query.trim();
    let ql = q.to_lowercase();
    let settings = store.get_settings();
    let en = settings.is_english();
    let mut out: Vec<OmniboxSuggestion> = Vec::new();
    let mut seen_urls: HashSet<String> = HashSet::new();

    // 1. Primary action for non-empty query (Direct URL or Search Engine)
    if !q.is_empty() {
        let looks_like_url = q.starts_with("http://")
            || q.starts_with("https://")
            || q.starts_with("crimson://")
            || (!q.contains(' ') && q.contains('.'));
        if looks_like_url {
            let resolved = resolve_omnibox_input(q, &settings.search_engine);
            seen_urls.insert(resolved.trim_end_matches('/').to_lowercase());
            out.push(OmniboxSuggestion {
                kind: SuggestionKind::DirectUrl,
                title: q.to_string(),
                subtitle: resolved.clone(),
                target: resolved,
            });
        } else {
            let eng_name = settings.search_engine.label();
            let resolved = resolve_omnibox_input(q, &settings.search_engine);
            out.push(OmniboxSuggestion {
                kind: SuggestionKind::Search,
                title: q.to_string(),
                subtitle: if en {
                    format!("Search with {eng_name}")
                } else {
                    format!("Найти в {eng_name}")
                },
                target: resolved,
            });
        }
    }

    // 2. Open tabs match (Switch to tab!)
    if !ql.is_empty() {
        for (idx, title, url) in open_tabs {
            if *idx == active_tab || url.is_empty() || url.starts_with("crimson://") {
                continue;
            }
            if title.to_lowercase().contains(&ql) || url.to_lowercase().contains(&ql) {
                let norm = url.trim_end_matches('/').to_lowercase();
                seen_urls.insert(norm);
                out.push(OmniboxSuggestion {
                    kind: SuggestionKind::OpenTab(*idx),
                    title: if title.is_empty() { url.clone() } else { title.clone() },
                    subtitle: url.clone(),
                    target: url.clone(),
                });
                if out.len() >= 3 {
                    break;
                }
            }
        }
    }

    // 3. Pinned sites
    for p in store.list_pinned() {
        if out.len() >= 7 {
            break;
        }
        let norm = p.url.trim_end_matches('/').to_lowercase();
        if seen_urls.contains(&norm) {
            continue;
        }
        if ql.is_empty()
            || p.title.to_lowercase().contains(&ql)
            || p.url.to_lowercase().contains(&ql)
        {
            seen_urls.insert(norm);
            out.push(OmniboxSuggestion {
                kind: SuggestionKind::Pinned,
                title: p.title,
                subtitle: p.url.clone(),
                target: p.url,
            });
        }
    }

    // 4. Bookmarks
    for b in store.list_bookmarks() {
        if out.len() >= 7 {
            break;
        }
        let norm = b.url.trim_end_matches('/').to_lowercase();
        if seen_urls.contains(&norm) {
            continue;
        }
        if ql.is_empty()
            || b.title.to_lowercase().contains(&ql)
            || b.url.to_lowercase().contains(&ql)
        {
            seen_urls.insert(norm);
            out.push(OmniboxSuggestion {
                kind: SuggestionKind::Bookmark,
                title: b.title,
                subtitle: b.url.clone(),
                target: b.url,
            });
        }
    }

    // 5. History (skipped automatically in Incognito because history list is empty!)
    for h in store.list_history() {
        if out.len() >= 7 {
            break;
        }
        let norm = h.url.trim_end_matches('/').to_lowercase();
        if seen_urls.contains(&norm) {
            continue;
        }
        if ql.is_empty()
            || h.title.to_lowercase().contains(&ql)
            || h.url.to_lowercase().contains(&ql)
        {
            seen_urls.insert(norm);
            out.push(OmniboxSuggestion {
                kind: SuggestionKind::History,
                title: h.title,
                subtitle: h.url.clone(),
                target: h.url,
            });
        }
    }

    out.truncate(7);
    out
}

struct OmniboxPopupState {
    hwnd: HWND,
    owner: HWND,
    bus: Arc<EventBus>,
    is_incognito: bool,
    en: bool,
    dpi: u32,
    anchor_rect: RECT,
    width: i32,
    height: i32,
    visible: bool,
    anim_open: f32,
    timer_running: bool,
    items: Vec<OmniboxSuggestion>,
    selected_idx: Option<usize>,
    hover_idx: Option<usize>,
    tracking: bool,
    font_title: HFONT,
    font_sub: HFONT,
}

pub struct OmniboxPopup;

impl OmniboxPopup {
    pub fn init(owner: HWND, bus: Arc<EventBus>, is_incognito: bool) {
        unsafe {
            let Ok(hmod) = GetModuleHandleW(None) else {
                return;
            };
            let hinstance: HINSTANCE = hmod.into();
            let class_name = w!("CrimsonOmniboxPopup");

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
                lpfnWndProc: Some(omni_popup_proc),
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
                w!("Crimson Omnibox"),
                WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0,
                0,
                480,
                100,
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
            let border: u32 = if is_incognito {
                Rgba::rgb(138, 66, 214).to_colorref().0
            } else {
                Rgba::rgb(148, 34, 70).to_colorref().0
            };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &border as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );

            let dpi = GetDpiForWindow(owner).max(96);
            let (font_title, font_sub) = create_popup_fonts(dpi);

            OMNI_POPUP.with(|cell| {
                *cell.borrow_mut() = Some(OmniboxPopupState {
                    hwnd,
                    owner,
                    bus,
                    is_incognito,
                    en: false,
                    dpi,
                    anchor_rect: RECT::default(),
                    width: 480,
                    height: 100,
                    visible: false,
                    anim_open: 0.0,
                    timer_running: false,
                    items: Vec::new(),
                    selected_idx: None,
                    hover_idx: None,
                    tracking: false,
                    font_title,
                    font_sub,
                });
            });
        }
    }

    pub fn update(anchor_client: RECT, items: Vec<OmniboxSuggestion>, en: bool) {
        OMNI_POPUP.with(|cell| {
            if let Ok(mut g) = cell.try_borrow_mut() {
                if let Some(st) = g.as_mut() {
                    st.en = en;
                    if items.is_empty() {
                        st.hide_now();
                    } else {
                        st.show_items(anchor_client, items);
                    }
                }
            }
        });
    }

    pub fn hide() {
        OMNI_POPUP.with(|cell| {
            if let Ok(mut g) = cell.try_borrow_mut() {
                if let Some(st) = g.as_mut() {
                    st.hide_now();
                }
            }
        });
    }

    pub fn is_visible() -> bool {
        OMNI_POPUP.with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|g| g.as_ref().map(|s| s.visible))
                .unwrap_or(false)
        })
    }

    pub fn move_selection(delta: i32) -> Option<String> {
        OMNI_POPUP.with(|cell| {
            if let Ok(mut g) = cell.try_borrow_mut() {
                if let Some(st) = g.as_mut() {
                    if !st.visible || st.items.is_empty() {
                        return None;
                    }
                    let len = st.items.len() as i32;
                    let next = match st.selected_idx {
                        Some(cur) => (cur as i32 + delta).rem_euclid(len) as usize,
                        None => {
                            if delta >= 0 {
                                0
                            } else {
                                (len - 1) as usize
                            }
                        }
                    };
                    st.selected_idx = Some(next);
                    unsafe {
                        let _ = InvalidateRect(Some(st.hwnd), None, false);
                    }
                    return st.items.get(next).map(|s| s.target.clone());
                }
            }
            None
        })
    }

    pub fn take_selected() -> Option<OmniboxSuggestion> {
        OMNI_POPUP.with(|cell| {
            if let Ok(mut g) = cell.try_borrow_mut() {
                if let Some(st) = g.as_mut() {
                    if !st.visible {
                        return None;
                    }
                    let idx = st.selected_idx?;
                    let item = st.items.get(idx).cloned();
                    st.hide_now();
                    return item;
                }
            }
            None
        })
    }

    pub fn destroy() {
        OMNI_POPUP.with(|cell| {
            if let Ok(mut g) = cell.try_borrow_mut() {
                if let Some(st) = g.take() {
                    unsafe {
                        let _ = KillTimer(Some(st.hwnd), TIMER_OMNI_ANIM);
                        let _ = DestroyWindow(st.hwnd);
                        let _ = DeleteObject(st.font_title.into());
                        let _ = DeleteObject(st.font_sub.into());
                    }
                }
            }
        });
    }
}

impl OmniboxPopupState {
    fn scale(&self, px: i32) -> i32 {
        (px * self.dpi as i32 + 48) / 96
    }

    fn row_height(&self) -> i32 {
        self.scale(42)
    }

    fn show_items(&mut self, anchor_client: RECT, items: Vec<OmniboxSuggestion>) {
        self.dpi = unsafe { GetDpiForWindow(self.owner).max(96) };
        self.anchor_rect = anchor_client;
        self.items = items;
        self.selected_idx = None;
        self.hover_idx = None;

        let pad = self.scale(7);
        self.width = (anchor_client.right - anchor_client.left).max(self.scale(340));
        self.height = pad * 2 + (self.items.len() as i32) * self.row_height();

        let was_visible = self.visible;
        self.visible = true;
        if !was_visible {
            self.anim_open = 0.10;
        }
        self.apply_pos_alpha();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            if !self.timer_running && self.anim_open < 0.99 {
                let _ = SetTimer(Some(self.hwnd), TIMER_OMNI_ANIM, 16, None);
                self.timer_running = true;
            }
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn hide_now(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        self.selected_idx = None;
        self.hover_idx = None;
        unsafe {
            if self.timer_running {
                let _ = KillTimer(Some(self.hwnd), TIMER_OMNI_ANIM);
                self.timer_running = false;
            }
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    fn apply_pos_alpha(&self) {
        let t = self.anim_open.clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - t).powi(3);
        let slide = ((1.0 - eased) * -(self.scale(7) as f32)).round() as i32;
        let alpha = (eased * 248.0).clamp(24.0, 255.0) as u8;
        unsafe {
            let mut pt = POINT {
                x: self.anchor_rect.left,
                y: self.anchor_rect.bottom + self.scale(5),
            };
            let _ = ClientToScreen(self.owner, &mut pt);
            let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOP),
                pt.x,
                pt.y + slide,
                self.width,
                self.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    fn tick_anim(&mut self) {
        if !self.visible {
            return;
        }
        if self.anim_open < 0.995 {
            self.anim_open += (1.0 - self.anim_open) * 0.34;
            if self.anim_open > 0.992 {
                self.anim_open = 1.0;
            }
            self.apply_pos_alpha();
        } else if self.timer_running {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_OMNI_ANIM);
            }
            self.timer_running = false;
        }
    }

    fn hit_row(&self, _x: i32, y: i32) -> Option<usize> {
        let pad = self.scale(7);
        let rh = self.row_height();
        if y < pad {
            return None;
        }
        let idx = ((y - pad) / rh) as usize;
        if idx < self.items.len() {
            Some(idx)
        } else {
            None
        }
    }

    fn activate_row(&mut self, idx: usize) {
        let Some(item) = self.items.get(idx).cloned() else {
            return;
        };
        self.hide_now();
        match item.kind {
            SuggestionKind::OpenTab(tab_idx) => {
                self.bus.send(BrowserEvent::OmniboxSwitchTab(tab_idx));
            }
            _ => {
                self.bus.send(BrowserEvent::OmniboxNavigate(item.target));
            }
        }
    }

    fn paint(&mut self) {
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
            let (bg_top, bg_bot, glow_col, accent, accent_hi) = if self.is_incognito {
                (
                    Rgba::rgb(22, 13, 34),
                    Rgba::rgb(12, 7, 20),
                    Rgba::new(147, 51, 234, 42),
                    Rgba::rgb(147, 51, 234),
                    Rgba::rgb(192, 132, 252),
                )
            } else {
                (
                    Rgba::rgb(26, 13, 21),
                    Rgba::rgb(13, 7, 11),
                    ACCENT_CRIMSON.with_alpha(38),
                    ACCENT_CRIMSON,
                    ACCENT_BRIGHT,
                )
            };
            c.fill_vgrad(0, 0, w, h, bg_top, bg_bot);
            c.fill_radial_glow(w as f32 * 0.25, 0.0, w as f32 * 0.65, self.scale(100) as f32, glow_col);

            let pad = self.scale(7);
            let rh = self.row_height();
            let active_idx = self.selected_idx.or(self.hover_idx);

            for (i, item) in self.items.iter().enumerate() {
                let ry = pad + (i as i32) * rh;
                let is_hi = active_idx == Some(i);
                if is_hi {
                    c.draw_rounded_rect(
                        pad as f32,
                        (ry + self.scale(1)) as f32,
                        (w - pad * 2) as f32,
                        (rh - self.scale(2)) as f32,
                        self.scale(9) as f32,
                        accent.with_alpha(54),
                        Some((accent_hi.with_alpha(120), 1.0)),
                    );
                }

                // Icon circle on the left
                let icx = (pad + self.scale(20)) as f32;
                let icy = (ry + rh / 2) as f32;
                let ics = self.scale(13) as f32;
                let ic_col = if is_hi { accent_hi } else { TEXT_SECONDARY };
                match item.kind {
                    SuggestionKind::Search => c.icon_search(icx, icy, ics, ic_col),
                    SuggestionKind::DirectUrl => c.icon_globe(icx, icy, ics, ic_col),
                    SuggestionKind::OpenTab(_) => c.icon_tab_switch(icx, icy, ics, accent_hi),
                    SuggestionKind::Bookmark => c.icon_bookmark(icx, icy, ics * 0.9, true, accent_hi),
                    SuggestionKind::Pinned => {
                        c.draw_circle_aa(icx, icy, self.scale(5) as f32, accent.with_alpha(90));
                        c.draw_circle_aa(icx, icy, self.scale(3) as f32, accent_hi);
                    }
                    SuggestionKind::History => c.icon_history(icx, icy, ics, ic_col),
                }

                // Right badge pill for OpenTab / Bookmark / Pinned
                let has_badge = matches!(
                    item.kind,
                    SuggestionKind::OpenTab(_) | SuggestionKind::Bookmark | SuggestionKind::Pinned
                );
                if has_badge {
                    let bw = self.scale(if matches!(item.kind, SuggestionKind::OpenTab(_)) { 92 } else { 72 });
                    let bh = self.scale(20);
                    let bx = w - pad - self.scale(10) - bw;
                    let by = ry + (rh - bh) / 2;
                    c.draw_rounded_rect(
                        bx as f32,
                        by as f32,
                        bw as f32,
                        bh as f32,
                        self.scale(6) as f32,
                        accent.with_alpha(if matches!(item.kind, SuggestionKind::OpenTab(_)) { 64 } else { 34 }),
                        Some((accent_hi.with_alpha(90), 1.0)),
                    );
                }
            }

            c.blit_to_hdc(mem_dc, 0, 0);

            let _ = SetBkMode(mem_dc, TRANSPARENT);
            for (i, item) in self.items.iter().enumerate() {
                let ry = pad + (i as i32) * rh;
                let is_hi = active_idx == Some(i);
                let badge_reserve = match item.kind {
                    SuggestionKind::OpenTab(_) => self.scale(112),
                    SuggestionKind::Bookmark | SuggestionKind::Pinned => self.scale(92),
                    _ => self.scale(14),
                };

                SelectObject(mem_dc, self.font_title.into());
                SetTextColor(
                    mem_dc,
                    if is_hi {
                        Rgba::rgb(255, 246, 250).to_colorref()
                    } else {
                        TEXT_PRIMARY.to_colorref()
                    },
                );
                draw_text(
                    mem_dc,
                    &item.title,
                    RECT {
                        left: pad + self.scale(38),
                        top: ry + self.scale(5),
                        right: w - pad - badge_reserve,
                        bottom: ry + self.scale(22),
                    },
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );

                SelectObject(mem_dc, self.font_sub.into());
                SetTextColor(
                    mem_dc,
                    if is_hi {
                        TEXT_SECONDARY.to_colorref()
                    } else {
                        TEXT_MUTED.to_colorref()
                    },
                );
                draw_text(
                    mem_dc,
                    &item.subtitle,
                    RECT {
                        left: pad + self.scale(38),
                        top: ry + self.scale(22),
                        right: w - pad - badge_reserve,
                        bottom: ry + rh - self.scale(4),
                    },
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );

                let badge_lbl = match item.kind {
                    SuggestionKind::OpenTab(_) => Some(if self.en { "Switch tab" } else { "Вкладка →" }),
                    SuggestionKind::Bookmark => Some(if self.en { "Bookmark" } else { "Закладка" }),
                    SuggestionKind::Pinned => Some(if self.en { "Pinned" } else { "Закреплено" }),
                    _ => None,
                };
                if let Some(lbl) = badge_lbl {
                    let bw = self.scale(if matches!(item.kind, SuggestionKind::OpenTab(_)) { 92 } else { 72 });
                    let bh = self.scale(20);
                    let bx = w - pad - self.scale(10) - bw;
                    let by = ry + (rh - bh) / 2;
                    SetTextColor(mem_dc, accent_hi.to_colorref());
                    draw_text(
                        mem_dc,
                        lbl,
                        RECT {
                            left: bx,
                            top: by,
                            right: bx + bw,
                            bottom: by + bh,
                        },
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );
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

unsafe extern "system" fn omni_popup_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_PAINT => {
            OMNI_POPUP.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(st) = g.as_mut() {
                        st.paint();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_TIMER => {
            if wparam.0 == TIMER_OMNI_ANIM {
                OMNI_POPUP.with(|cell| {
                    if let Ok(mut g) = cell.try_borrow_mut() {
                        if let Some(st) = g.as_mut() {
                            st.tick_anim();
                        }
                    }
                });
                return LRESULT(0);
            }
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            OMNI_POPUP.with(|cell| {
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
                        let next = st.hit_row(x, y);
                        if next != st.hover_idx {
                            st.hover_idx = next;
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
            });
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            OMNI_POPUP.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(st) = g.as_mut() {
                        st.tracking = false;
                        if st.hover_idx.is_some() {
                            st.hover_idx = None;
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            OMNI_POPUP.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(st) = g.as_mut() {
                        if let Some(idx) = st.hit_row(x, y) {
                            st.activate_row(idx);
                        }
                    }
                }
            });
            return LRESULT(0);
        }
        WM_SETCURSOR => {
            if let Ok(c) = LoadCursorW(None, IDC_HAND) {
                SetCursor(Some(c));
                return LRESULT(1);
            }
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn create_popup_fonts(dpi: u32) -> (HFONT, HFONT) {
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
        make(9, FW_SEMIBOLD.0 as i32),
        make(8, FW_NORMAL.0 as i32),
    )
}

unsafe fn draw_text(hdc: HDC, text: &str, mut rect: RECT, flags: DRAW_TEXT_FORMAT) {
    let mut wide: Vec<u16> = OsStr::new(text).encode_wide().collect();
    if wide.is_empty() {
        return;
    }
    let _ = DrawTextW(hdc, &mut wide, &mut rect, flags | DT_NOPREFIX);
}
