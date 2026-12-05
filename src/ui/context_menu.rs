use crate::cef_engine::{BrowserEvent, EventBus};
use crate::ui::canvas::PixelCanvas;
use crate::ui::theme::*;
use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::Arc;
use std::time::{Duration, Instant};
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
    SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const TIMER_CTX_ANIM: usize = 88;

thread_local! {
    static CTX_MENU: RefCell<Option<ContextMenuState>> = const { RefCell::new(None) };
}

#[derive(Debug, Clone)]
pub enum ContextMenuAction {
    Back,
    Forward,
    Reload,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    OpenUrlNewTab(String),
    OpenUrlIncognito(String),
    NewIncognitoWindow,
    TogglePinTab(u64),
    ToggleMuteTab(u64),
    DuplicateTab(u64),
    CloseTabById(u64),
    CloseOtherTabs(u64),
    CopyText(String),
    SearchText(String),
    CopyImage(String),
    CopyImageAs(String),
    PinToHome { title: String, url: String },
    BookmarkPage { title: String, url: String },
    OpenDownloads,
    ViewSource,
    InspectElement(i32, i32),
    ToggleToolbarButton(String),
    ResetToolbarButtons,
}

#[derive(Debug, Clone)]
pub enum ContextMenuItem {
    Action {
        label: String,
        shortcut: &'static str,
        enabled: bool,
        accent: bool,
        action: ContextMenuAction,
    },
    Separator,
}

#[derive(Debug, Clone)]
pub struct ContextMenuRequest {
    pub tab_id: u64,
    pub client_x: i32,
    pub client_y: i32,
    pub link_url: String,
    pub image_url: String,
    pub has_image: bool,
    pub page_url: String,
    pub page_title: String,
    pub selection_text: String,
    pub is_editable: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
}

impl ContextMenuRequest {
    pub fn build_items(&self, en: bool) -> Vec<ContextMenuItem> {
        let mut items: Vec<ContextMenuItem> = Vec::new();
        let push_sep = |v: &mut Vec<ContextMenuItem>| {
            if !v.is_empty() && !matches!(v.last(), Some(ContextMenuItem::Separator)) {
                v.push(ContextMenuItem::Separator);
            }
        };

        // 1. Image section (Copy image & Copy image as...)
        if self.has_image && !self.image_url.is_empty() {
            items.push(ContextMenuItem::Action {
                label: if en { "Copy image" } else { "Копировать изображение" }.to_string(),
                shortcut: "",
                enabled: true,
                accent: true,
                action: ContextMenuAction::CopyImage(self.image_url.clone()),
            });
            items.push(ContextMenuItem::Action {
                label: if en { "Copy image as..." } else { "Копировать изображение как..." }.to_string(),
                shortcut: "",
                enabled: true,
                accent: true,
                action: ContextMenuAction::CopyImageAs(self.image_url.clone()),
            });
            items.push(ContextMenuItem::Action {
                label: if en { "Open image in new tab" } else { "Открыть изображение в новой вкладке" }.to_string(),
                shortcut: "",
                enabled: true,
                accent: false,
                action: ContextMenuAction::OpenUrlNewTab(self.image_url.clone()),
            });
            items.push(ContextMenuItem::Action {
                label: if en { "Copy image address" } else { "Копировать адрес изображения" }.to_string(),
                shortcut: "",
                enabled: true,
                accent: false,
                action: ContextMenuAction::CopyText(self.image_url.clone()),
            });
            push_sep(&mut items);
        }

        // 2. Link section
        if !self.link_url.is_empty() {
            items.push(ContextMenuItem::Action {
                label: if en { "Open link in new tab" } else { "Открыть ссылку в новой вкладке" }.to_string(),
                shortcut: "",
                enabled: true,
                accent: false,
                action: ContextMenuAction::OpenUrlNewTab(self.link_url.clone()),
            });
            items.push(ContextMenuItem::Action {
                label: if en { "Open link in Private window" } else { "Открыть в окне Инкогнито" }.to_string(),
                shortcut: "",
                enabled: true,
                accent: false,
                action: ContextMenuAction::OpenUrlIncognito(self.link_url.clone()),
            });
            items.push(ContextMenuItem::Action {
                label: if en { "Copy link address" } else { "Копировать адрес ссылки" }.to_string(),
                shortcut: "",
                enabled: true,
                accent: false,
                action: ContextMenuAction::CopyText(self.link_url.clone()),
            });
            push_sep(&mut items);
        }

        // 3. Editable input / selection section
        if self.is_editable {
            items.push(ContextMenuItem::Action {
                label: if en { "Undo" } else { "Отменить" }.to_string(),
                shortcut: "Ctrl+Z",
                enabled: true,
                accent: false,
                action: ContextMenuAction::Undo,
            });
            items.push(ContextMenuItem::Action {
                label: if en { "Redo" } else { "Повторить" }.to_string(),
                shortcut: "Ctrl+Y",
                enabled: true,
                accent: false,
                action: ContextMenuAction::Redo,
            });
            push_sep(&mut items);
            items.push(ContextMenuItem::Action {
                label: if en { "Cut" } else { "Вырезать" }.to_string(),
                shortcut: "Ctrl+X",
                enabled: !self.selection_text.is_empty(),
                accent: false,
                action: ContextMenuAction::Cut,
            });
            items.push(ContextMenuItem::Action {
                label: if en { "Copy" } else { "Копировать" }.to_string(),
                shortcut: "Ctrl+C",
                enabled: !self.selection_text.is_empty(),
                accent: false,
                action: ContextMenuAction::Copy,
            });
            items.push(ContextMenuItem::Action {
                label: if en { "Paste" } else { "Вставить" }.to_string(),
                shortcut: "Ctrl+V",
                enabled: true,
                accent: false,
                action: ContextMenuAction::Paste,
            });
            items.push(ContextMenuItem::Action {
                label: if en { "Select all" } else { "Выделить всё" }.to_string(),
                shortcut: "Ctrl+A",
                enabled: true,
                accent: false,
                action: ContextMenuAction::SelectAll,
            });
            push_sep(&mut items);
        } else if !self.selection_text.is_empty() {
            let trimmed = self.selection_text.trim();
            let preview: String = if trimmed.chars().count() > 22 {
                let s: String = trimmed.chars().take(21).collect();
                format!("{s}…")
            } else {
                trimmed.to_string()
            };
            items.push(ContextMenuItem::Action {
                label: if en { "Copy" } else { "Копировать" }.to_string(),
                shortcut: "Ctrl+C",
                enabled: true,
                accent: false,
                action: ContextMenuAction::CopyText(self.selection_text.clone()),
            });
            if !preview.is_empty() {
                items.push(ContextMenuItem::Action {
                    label: if en {
                        format!("Search \"{preview}\"")
                    } else {
                        format!("Найти «{preview}»")
                    },
                    shortcut: "",
                    enabled: true,
                    accent: false,
                    action: ContextMenuAction::SearchText(trimmed.to_string()),
                });
            }
            push_sep(&mut items);
        }

        // 4. Page navigation & actions
        if !self.is_editable {
            items.push(ContextMenuItem::Action {
                label: if en { "Back" } else { "Назад" }.to_string(),
                shortcut: "Alt+←",
                enabled: self.can_go_back,
                accent: false,
                action: ContextMenuAction::Back,
            });
            items.push(ContextMenuItem::Action {
                label: if en { "Forward" } else { "Вперёд" }.to_string(),
                shortcut: "Alt+→",
                enabled: self.can_go_forward,
                accent: false,
                action: ContextMenuAction::Forward,
            });
            items.push(ContextMenuItem::Action {
                label: if en { "Reload" } else { "Обновить" }.to_string(),
                shortcut: "Ctrl+R",
                enabled: true,
                accent: false,
                action: ContextMenuAction::Reload,
            });
            push_sep(&mut items);

            let is_web_page = !self.page_url.is_empty() && !self.page_url.starts_with("crimson://");
            if is_web_page {
                items.push(ContextMenuItem::Action {
                    label: if en { "Pin site to Home" } else { "Закрепить на главной" }.to_string(),
                    shortcut: "",
                    enabled: true,
                    accent: false,
                    action: ContextMenuAction::PinToHome {
                        title: self.page_title.clone(),
                        url: self.page_url.clone(),
                    },
                });
                items.push(ContextMenuItem::Action {
                    label: if en { "Bookmark page" } else { "В закладки" }.to_string(),
                    shortcut: "Ctrl+D",
                    enabled: true,
                    accent: false,
                    action: ContextMenuAction::BookmarkPage {
                        title: self.page_title.clone(),
                        url: self.page_url.clone(),
                    },
                });
            }
            items.push(ContextMenuItem::Action {
                label: if en { "Downloads" } else { "Загрузки" }.to_string(),
                shortcut: "Ctrl+J",
                enabled: true,
                accent: false,
                action: ContextMenuAction::OpenDownloads,
            });
            if is_web_page {
                items.push(ContextMenuItem::Action {
                    label: if en { "View page source" } else { "Код страницы" }.to_string(),
                    shortcut: "",
                    enabled: true,
                    accent: false,
                    action: ContextMenuAction::ViewSource,
                });
            }
            push_sep(&mut items);
        }

        // 5. Inspect (DevTools)
        items.push(ContextMenuItem::Action {
            label: if en { "Inspect element" } else { "Инспектировать" }.to_string(),
            shortcut: "F12",
            enabled: true,
            accent: false,
            action: ContextMenuAction::InspectElement(self.client_x, self.client_y),
        });

        items
    }
}

pub fn build_tab_menu_items(
    tab_id: u64,
    pinned: bool,
    muted: bool,
    total_tabs: usize,
    en: bool,
) -> Vec<ContextMenuItem> {
    vec![
        ContextMenuItem::Action {
            label: if pinned {
                if en { "Unpin tab" } else { "Открепить вкладку" }
            } else if en {
                "Pin tab"
            } else {
                "Закрепить вкладку"
            }
            .to_string(),
            shortcut: "",
            enabled: true,
            accent: true,
            action: ContextMenuAction::TogglePinTab(tab_id),
        },
        ContextMenuItem::Action {
            label: if muted {
                if en { "Unmute tab" } else { "Включить звук" }
            } else if en {
                "Mute tab"
            } else {
                "Отключить звук"
            }
            .to_string(),
            shortcut: "Ctrl+M",
            enabled: true,
            accent: false,
            action: ContextMenuAction::ToggleMuteTab(tab_id),
        },
        ContextMenuItem::Action {
            label: if en { "Duplicate tab" } else { "Дублировать вкладку" }.to_string(),
            shortcut: "",
            enabled: true,
            accent: false,
            action: ContextMenuAction::DuplicateTab(tab_id),
        },
        ContextMenuItem::Separator,
        ContextMenuItem::Action {
            label: if en { "New Private window" } else { "Новое окно Инкогнито" }.to_string(),
            shortcut: "Ctrl+Shift+N",
            enabled: true,
            accent: false,
            action: ContextMenuAction::NewIncognitoWindow,
        },
        ContextMenuItem::Separator,
        ContextMenuItem::Action {
            label: if en { "Close tab" } else { "Закрыть вкладку" }.to_string(),
            shortcut: "Ctrl+W",
            enabled: true,
            accent: false,
            action: ContextMenuAction::CloseTabById(tab_id),
        },
        ContextMenuItem::Action {
            label: if en { "Close other tabs" } else { "Закрыть другие вкладки" }.to_string(),
            shortcut: "",
            enabled: total_tabs > 1,
            accent: false,
            action: ContextMenuAction::CloseOtherTabs(tab_id),
        },
    ]
}

pub const TOOLBAR_BUTTONS: &[(&str, &str, &str)] = &[
    ("incognito", "Инкогнито", "Incognito"),
    ("split_view", "Разделение экрана", "Split View"),
    ("screenshot", "Скриншот страницы", "Page Screenshot"),
    ("extensions", "Расширения", "Extensions"),
    ("downloads", "Загрузки", "Downloads"),
    ("history", "История", "History"),
    ("devtools", "DevTools", "DevTools"),
];

pub fn build_toolbar_menu_items(
    clicked_key: Option<&str>,
    hidden: &[String],
    en: bool,
) -> Vec<ContextMenuItem> {
    let mut items = Vec::new();
    let is_hidden = |k: &str| hidden.iter().any(|h| h.eq_ignore_ascii_case(k));

    if let Some(ck) = clicked_key {
        if let Some((_, ru, en_lbl)) = TOOLBAR_BUTTONS.iter().find(|(k, _, _)| *k == ck) {
            let name = if en { *en_lbl } else { *ru };
            items.push(ContextMenuItem::Action {
                label: if en {
                    format!("Unpin \"{name}\"")
                } else {
                    format!("Открепить «{name}»")
                },
                shortcut: "",
                enabled: true,
                accent: true,
                action: ContextMenuAction::ToggleToolbarButton(ck.to_string()),
            });
            items.push(ContextMenuItem::Separator);
        }
    }

    for &(key, ru, en_lbl) in TOOLBAR_BUTTONS {
        let visible = !is_hidden(key);
        let name = if en { en_lbl } else { ru };
        let mark = if visible { "✓  " } else { "    " };
        items.push(ContextMenuItem::Action {
            label: format!("{mark}{name}"),
            shortcut: "",
            enabled: true,
            accent: false,
            action: ContextMenuAction::ToggleToolbarButton(key.to_string()),
        });
    }

    if !hidden.is_empty() {
        items.push(ContextMenuItem::Separator);
        items.push(ContextMenuItem::Action {
            label: if en {
                "Show all toolbar buttons"
            } else {
                "Показать все кнопки"
            }
            .to_string(),
            shortcut: "",
            enabled: true,
            accent: false,
            action: ContextMenuAction::ResetToolbarButtons,
        });
    }

    items
}

struct RowLayout {
    index: usize,
    rect: RECT,
}

struct ContextMenuState {
    hwnd: HWND,
    owner: HWND,
    bus: Arc<EventBus>,
    dpi: u32,
    width: i32,
    height: i32,
    target_x: i32,
    target_y: i32,
    visible: bool,
    opened_at: Instant,
    anim_open: f32,
    timer_running: bool,
    tab_id: u64,
    items: Vec<ContextMenuItem>,
    rows: Vec<RowLayout>,
    hover_idx: Option<usize>,
    tracking: bool,
    font_item: HFONT,
    font_shortcut: HFONT,
}

pub struct CrimsonContextMenu;

impl CrimsonContextMenu {
    pub fn init(owner: HWND, bus: Arc<EventBus>) {
        unsafe {
            let Ok(hmod) = GetModuleHandleW(None) else {
                return;
            };
            let hinstance: HINSTANCE = hmod.into();
            let class_name = w!("CrimsonContextMenuWindow");

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
                lpfnWndProc: Some(ctx_wnd_proc),
                hInstance: hinstance,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hbrBackground: HBRUSH(std::ptr::null_mut()),
                lpszClassName: class_name,
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let Ok(hwnd) = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_LAYERED,
                class_name,
                w!("Crimson Menu"),
                WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0,
                0,
                260,
                200,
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
            let (font_item, font_shortcut) = create_menu_fonts(dpi);

            CTX_MENU.with(|cell| {
                *cell.borrow_mut() = Some(ContextMenuState {
                    hwnd,
                    owner,
                    bus,
                    dpi,
                    width: 268,
                    height: 200,
                    target_x: 0,
                    target_y: 0,
                    visible: false,
                    opened_at: Instant::now(),
                    anim_open: 0.0,
                    timer_running: false,
                    tab_id: 0,
                    items: Vec::new(),
                    rows: Vec::new(),
                    hover_idx: None,
                    tracking: false,
                    font_item,
                    font_shortcut,
                });
            });
        }
    }

    pub fn show(tab_id: u64, screen_x: i32, screen_y: i32, items: Vec<ContextMenuItem>) {
        CTX_MENU.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(st) = guard.as_mut() {
                    st.open_at(tab_id, screen_x, screen_y, items);
                }
            }
        });
    }

    pub fn hide() {
        CTX_MENU.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(st) = guard.as_mut() {
                    st.close_now();
                }
            }
        });
    }

    pub fn is_visible() -> bool {
        CTX_MENU.with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|g| g.as_ref().map(|s| s.visible))
                .unwrap_or(false)
        })
    }

    pub fn destroy() {
        CTX_MENU.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(st) = guard.take() {
                    unsafe {
                        let _ = KillTimer(Some(st.hwnd), TIMER_CTX_ANIM);
                        let _ = DestroyWindow(st.hwnd);
                        let _ = DeleteObject(st.font_item.into());
                        let _ = DeleteObject(st.font_shortcut.into());
                    }
                }
            }
        });
    }
}

impl ContextMenuState {
    fn scale(&self, px: i32) -> i32 {
        (px * self.dpi as i32 + 48) / 96
    }

    fn compute_layout(&mut self) {
        self.dpi = unsafe { GetDpiForWindow(self.owner).max(96) };
        let pad_x = self.scale(7);
        let pad_y = self.scale(7);
        let row_h = self.scale(31);
        let sep_h = self.scale(9);

        // Estimate comfortable width based on longest label + shortcut
        let max_chars = self
            .items
            .iter()
            .map(|it| match it {
                ContextMenuItem::Action { label, shortcut, .. } => {
                    label.chars().count() + if shortcut.is_empty() { 0 } else { shortcut.len() + 4 }
                }
                ContextMenuItem::Separator => 0,
            })
            .max()
            .unwrap_or(20);
        let est_w = self.scale((100 + max_chars as i32 * 8).clamp(242, 360));

        self.rows.clear();
        let mut y = pad_y;
        for (i, item) in self.items.iter().enumerate() {
            match item {
                ContextMenuItem::Action { .. } => {
                    self.rows.push(RowLayout {
                        index: i,
                        rect: RECT {
                            left: pad_x,
                            top: y,
                            right: est_w - pad_x,
                            bottom: y + row_h,
                        },
                    });
                    y += row_h;
                }
                ContextMenuItem::Separator => {
                    self.rows.push(RowLayout {
                        index: i,
                        rect: RECT {
                            left: pad_x + self.scale(6),
                            top: y,
                            right: est_w - pad_x - self.scale(6),
                            bottom: y + sep_h,
                        },
                    });
                    y += sep_h;
                }
            }
        }
        self.width = est_w;
        self.height = (y + pad_y).max(self.scale(48));
    }

    fn open_at(&mut self, tab_id: u64, screen_x: i32, screen_y: i32, items: Vec<ContextMenuItem>) {
        self.tab_id = tab_id;
        self.items = items;
        self.hover_idx = None;
        self.compute_layout();

        // Clamp within monitor work area (and keep right-edge toolbar menus neatly inside the window)
        let mut x = screen_x;
        let mut y = screen_y;
        unsafe {
            let mut owner_rect = RECT::default();
            if GetWindowRect(self.owner, &mut owner_rect).is_ok()
                && (owner_rect.right - owner_rect.left) > self.width + 24
                && x + self.width > owner_rect.right - 6
                && screen_x - self.width >= owner_rect.left + 6
            {
                x = screen_x - self.width;
            }
            let mon = MonitorFromPoint(POINT { x: screen_x, y: screen_y }, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(mon, &mut mi).as_bool() {
                let work = mi.rcWork;
                if x + self.width > work.right - 6 {
                    x = (screen_x - self.width).max(work.left + 6);
                }
                if y + self.height > work.bottom - 6 {
                    y = (screen_y - self.height).max(work.top + 6);
                }
                if x < work.left + 6 {
                    x = work.left + 6;
                }
                if y < work.top + 6 {
                    y = work.top + 6;
                }
            }
        }

        self.target_x = x;
        self.target_y = y;
        self.visible = true;
        self.opened_at = Instant::now();
        self.anim_open = 0.08;
        self.apply_anim_frame();

        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
            if !self.timer_running {
                let _ = SetTimer(Some(self.hwnd), TIMER_CTX_ANIM, 16, None);
                self.timer_running = true;
            }
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn close_now(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        self.hover_idx = None;
        unsafe {
            if self.timer_running {
                let _ = KillTimer(Some(self.hwnd), TIMER_CTX_ANIM);
                self.timer_running = false;
            }
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    fn apply_anim_frame(&self) {
        let t = self.anim_open.clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - t).powi(3);
        let slide = ((1.0 - eased) * -(self.scale(8) as f32)).round() as i32;
        let alpha = (eased * 248.0).clamp(20.0, 255.0) as u8;
        unsafe {
            let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOP),
                self.target_x,
                self.target_y + slide,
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
            self.apply_anim_frame();
        } else if self.timer_running {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_CTX_ANIM);
            }
            self.timer_running = false;
        }
    }

    fn hit_test(&self, x: i32, y: i32) -> Option<usize> {
        for row in &self.rows {
            if x >= row.rect.left
                && x < row.rect.right
                && y >= row.rect.top
                && y < row.rect.bottom
            {
                if let Some(ContextMenuItem::Action { enabled: true, .. }) =
                    self.items.get(row.index)
                {
                    return Some(row.index);
                }
                return None;
            }
        }
        None
    }

    fn move_selection(&mut self, delta: i32) {
        let enabled_indices: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| match it {
                ContextMenuItem::Action { enabled: true, .. } => Some(i),
                _ => None,
            })
            .collect();
        if enabled_indices.is_empty() {
            return;
        }
        let next = match self.hover_idx.and_then(|h| enabled_indices.iter().position(|&i| i == h)) {
            Some(pos) => {
                let len = enabled_indices.len() as i32;
                let np = (pos as i32 + delta).rem_euclid(len) as usize;
                enabled_indices[np]
            }
            None => {
                if delta >= 0 {
                    enabled_indices[0]
                } else {
                    *enabled_indices.last().unwrap()
                }
            }
        };
        self.hover_idx = Some(next);
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn trigger_item(&mut self, idx: usize) {
        let action = match self.items.get(idx) {
            Some(ContextMenuItem::Action {
                enabled: true,
                action,
                ..
            }) => action.clone(),
            _ => return,
        };
        let tab_id = self.tab_id;
        self.close_now();
        self.bus.send(BrowserEvent::ContextMenuAction { tab_id, action });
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
            c.fill_vgrad(0, 0, w, h, Rgba::rgb(26, 13, 21), Rgba::rgb(13, 7, 11));
            c.fill_radial_glow(
                w as f32 * 0.25,
                0.0,
                w as f32 * 0.72,
                self.scale(110) as f32,
                ACCENT_CRIMSON.with_alpha(34),
            );

            for row in &self.rows {
                let r = row.rect;
                match self.items.get(row.index) {
                    Some(ContextMenuItem::Separator) => {
                        let my = (r.top + r.bottom) / 2;
                        c.fill_rect(r.left, my, r.right - r.left, 1, BORDER_HAIRLINE);
                    }
                    Some(ContextMenuItem::Action {
                        enabled, accent, ..
                    }) => {
                        let is_hover = self.hover_idx == Some(row.index) && *enabled;
                        if is_hover {
                            c.draw_rounded_rect(
                                r.left as f32,
                                r.top as f32,
                                (r.right - r.left) as f32,
                                (r.bottom - r.top) as f32,
                                self.scale(7) as f32,
                                ACCENT_CRIMSON.with_alpha(58),
                                Some((ACCENT_BRIGHT.with_alpha(120), 1.0)),
                            );
                        }
                        if *accent && *enabled {
                            let dx = (r.left + self.scale(11)) as f32;
                            let dy = ((r.top + r.bottom) as f32) * 0.5;
                            c.draw_circle_aa(
                                dx,
                                dy,
                                self.scale(3) as f32,
                                if is_hover { ACCENT_GLOW } else { ACCENT_BRIGHT },
                            );
                        }
                    }
                    None => {}
                }
            }

            c.blit_to_hdc(mem_dc, 0, 0);

            let _ = SetBkMode(mem_dc, TRANSPARENT);
            for row in &self.rows {
                if let Some(ContextMenuItem::Action {
                    label,
                    shortcut,
                    enabled,
                    accent,
                    ..
                }) = self.items.get(row.index)
                {
                    let is_hover = self.hover_idx == Some(row.index) && *enabled;
                    let left_pad = if *accent { self.scale(22) } else { self.scale(12) };
                    let shortcut_w = self.scale(86);
                    let right_pad = if shortcut.is_empty() {
                        self.scale(10)
                    } else {
                        shortcut_w + self.scale(12)
                    };

                    SelectObject(mem_dc, self.font_item.into());
                    let fg = if !*enabled {
                        TEXT_DISABLED
                    } else if is_hover {
                        Rgba::rgb(255, 245, 248)
                    } else if *accent {
                        Rgba::rgb(255, 224, 234)
                    } else {
                        TEXT_PRIMARY
                    };
                    SetTextColor(mem_dc, fg.to_colorref());
                    draw_text(
                        mem_dc,
                        label,
                        RECT {
                            left: row.rect.left + left_pad,
                            top: row.rect.top,
                            right: row.rect.right - right_pad,
                            bottom: row.rect.bottom,
                        },
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );

                    if !shortcut.is_empty() {
                        SelectObject(mem_dc, self.font_shortcut.into());
                        SetTextColor(
                            mem_dc,
                            if !*enabled {
                                TEXT_DISABLED.to_colorref()
                            } else if is_hover {
                                TEXT_SECONDARY.to_colorref()
                            } else {
                                TEXT_MUTED.to_colorref()
                            },
                        );
                        draw_text(
                            mem_dc,
                            shortcut,
                            RECT {
                                left: row.rect.right - shortcut_w - self.scale(8),
                                top: row.rect.top,
                                right: row.rect.right - self.scale(10),
                                bottom: row.rect.bottom,
                            },
                            DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
                        );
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

unsafe extern "system" fn ctx_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            CTX_MENU.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(st) = g.as_mut() {
                        st.paint();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_TIMER => {
            if wparam.0 == TIMER_CTX_ANIM {
                CTX_MENU.with(|cell| {
                    if let Ok(mut g) = cell.try_borrow_mut() {
                        if let Some(st) = g.as_mut() {
                            st.tick_anim();
                        }
                    }
                });
                return LRESULT(0);
            }
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == WA_INACTIVE as usize {
                CTX_MENU.with(|cell| {
                    if let Ok(mut g) = cell.try_borrow_mut() {
                        if let Some(st) = g.as_mut() {
                            if st.opened_at.elapsed() > Duration::from_millis(120) {
                                st.close_now();
                            }
                        }
                    }
                });
            }
            return LRESULT(0);
        }
        WM_KILLFOCUS => {
            CTX_MENU.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(st) = g.as_mut() {
                        if st.opened_at.elapsed() > Duration::from_millis(120) {
                            st.close_now();
                        }
                    }
                }
            });
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            CTX_MENU.with(|cell| {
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
            CTX_MENU.with(|cell| {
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
        WM_LBUTTONUP | WM_RBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            CTX_MENU.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(st) = g.as_mut() {
                        if let Some(idx) = st.hit_test(x, y) {
                            st.trigger_item(idx);
                        } else {
                            st.close_now();
                        }
                    }
                }
            });
            return LRESULT(0);
        }
        WM_SETCURSOR => {
            let mut is_hand = false;
            CTX_MENU.with(|cell| {
                if let Ok(g) = cell.try_borrow() {
                    if let Some(st) = g.as_ref() {
                        is_hand = st.hover_idx.is_some();
                    }
                }
            });
            if is_hand {
                if let Ok(c) = LoadCursorW(None, IDC_HAND) {
                    SetCursor(Some(c));
                    return LRESULT(1);
                }
            }
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                CrimsonContextMenu::hide();
                return LRESULT(0);
            } else if vk == VK_DOWN.0 {
                CTX_MENU.with(|cell| {
                    if let Ok(mut g) = cell.try_borrow_mut() {
                        if let Some(st) = g.as_mut() {
                            st.move_selection(1);
                        }
                    }
                });
                return LRESULT(0);
            } else if vk == VK_UP.0 {
                CTX_MENU.with(|cell| {
                    if let Ok(mut g) = cell.try_borrow_mut() {
                        if let Some(st) = g.as_mut() {
                            st.move_selection(-1);
                        }
                    }
                });
                return LRESULT(0);
            } else if vk == VK_RETURN.0 {
                CTX_MENU.with(|cell| {
                    if let Ok(mut g) = cell.try_borrow_mut() {
                        if let Some(st) = g.as_mut() {
                            if let Some(idx) = st.hover_idx {
                                st.trigger_item(idx);
                            }
                        }
                    }
                });
                return LRESULT(0);
            }
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn create_menu_fonts(dpi: u32) -> (HFONT, HFONT) {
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
