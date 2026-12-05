use crate::config::{internal_page_title, URL_NEWTAB};
use crate::internal_pages::{handle_crimson_request, render_error_page};
use crate::storage::{BrowserStore, DownloadRecord, DownloadState};
use crate::ui::context_menu::{ContextMenuAction, ContextMenuRequest};
use cef::*;
use chrono::Utc;
use parking_lot::Mutex;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_RGB};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

const CF_DIB_VAL: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserShortcut {
    NewTab,
    CloseTab,
    ReopenTab,
    NextTab,
    PrevTab,
    FocusOmnibox,
    Find,
    Reload,
    HardReload,
    Back,
    Forward,
    History,
    Downloads,
    BookmarkCurrent,
    ToggleBookmarksBar,
    DevTools,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Settings,
    NewIncognitoWindow,
    ToggleMuteTab,
    ToggleSplitView,
    Screenshot,
    Escape,
    SelectTab(usize),
}

pub enum BrowserEvent {
    BrowserCreated { tab_id: u64, browser: Browser },
    BrowserClosed { tab_id: u64 },
    OpenNewTab { url: String },
    TitleChanged { tab_id: u64, title: String },
    AddressChanged { tab_id: u64, url: String },
    FaviconLoaded { tab_id: u64, width: u32, height: u32, bgra: Vec<u8> },
    LoadingStateChanged {
        tab_id: u64,
        is_loading: bool,
        can_go_back: bool,
        can_go_forward: bool,
    },
    LoadingProgress { tab_id: u64, progress: f64 },
    FullscreenChanged { tab_id: u64, fullscreen: bool },
    FindResult { tab_id: u64, count: i32, active_ordinal: i32 },
    AdBlocked { tab_id: u64 },
    ShowContextMenu(ContextMenuRequest),
    ContextMenuAction { tab_id: u64, action: ContextMenuAction },
    OmniboxNavigate(String),
    OmniboxSwitchTab(usize),
    ReloadActiveTab,
    Shortcut(BrowserShortcut),
}

// Browser contains a raw CEF RefGuard pointer, used strictly on the single-threaded CEF UI thread.
unsafe impl Send for BrowserEvent {}

pub struct EventBus {
    queue: Mutex<Vec<BrowserEvent>>,
    store: Arc<BrowserStore>,
}

impl EventBus {
    pub fn new(store: Arc<BrowserStore>) -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(Vec::new()),
            store,
        })
    }

    pub fn send(&self, ev: BrowserEvent) {
        self.queue.lock().push(ev);
        let hwnd = *self.store.main_hwnd.read();
        if hwnd != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(hwnd as *mut _)),
                    crate::ui::WM_CRIMSON_EVENT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    pub fn drain(&self) -> Vec<BrowserEvent> {
        std::mem::take(&mut *self.queue.lock())
    }
}

// ---------------------------------------------------------------------------
// CrimsonApp & BrowserProcessHandler
// ---------------------------------------------------------------------------

wrap_app! {
    pub struct CrimsonApp {
        store: Arc<BrowserStore>,
    }

    impl App {
        fn on_before_command_line_processing(
            &self,
            process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            if let Some(cmd) = command_line {
                cmd.append_switch(Some(&CefString::from("enable-smooth-scrolling")));
                cmd.append_switch(Some(&CefString::from("enable-gpu-rasterization")));
                cmd.append_switch(Some(&CefString::from("enable-zero-copy")));
                cmd.append_switch(Some(&CefString::from("disable-background-timer-throttling")));
                cmd.append_switch(Some(&CefString::from("enable-overlay-scrollbar")));
                cmd.append_switch_with_value(
                    Some(&CefString::from("enable-features")),
                    Some(&CefString::from("OverlayScrollbar,FluentOverlayScrollbar")),
                );

                // Browser process only: load all enabled extensions natively into Chromium's real extension engine!
                let is_browser_proc = process_type
                    .map(|p| p.to_string().is_empty())
                    .unwrap_or(true);
                if is_browser_proc && !self.store.is_incognito {
                    let ext_dirs = self.store.extensions.enabled_dirs_for_chromium();
                    if !ext_dirs.is_empty() {
                        let joined = ext_dirs.join(",");
                        cmd.append_switch_with_value(
                            Some(&CefString::from("load-extension")),
                            Some(&CefString::from(joined.as_str())),
                        );
                    }
                }
            }
        }

        fn on_register_custom_schemes(&self, registrar: Option<&mut SchemeRegistrar>) {
            if let Some(reg) = registrar {
                let options = SchemeOptions::STANDARD.get_raw()
                    | SchemeOptions::LOCAL.get_raw()
                    | SchemeOptions::SECURE.get_raw()
                    | SchemeOptions::CORS_ENABLED.get_raw()
                    | SchemeOptions::FETCH_ENABLED.get_raw();
                reg.add_custom_scheme(Some(&CefString::from("crimson")), options);
                reg.add_custom_scheme(Some(&CefString::from("crimson-ext")), options);
            }
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(CrimsonBrowserProcessHandler::new(self.store.clone()))
        }
    }
}

wrap_browser_process_handler! {
    pub struct CrimsonBrowserProcessHandler {
        store: Arc<BrowserStore>,
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            let mut factory = CrimsonSchemeFactory::new(self.store.clone());
            register_scheme_handler_factory(
                Some(&CefString::from("crimson")),
                None,
                Some(&mut factory),
            );
            let mut ext_factory = CrimsonExtSchemeFactory::new(self.store.clone());
            register_scheme_handler_factory(
                Some(&CefString::from("crimson-ext")),
                None,
                Some(&mut ext_factory),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Custom crimson:// Scheme Handler
// ---------------------------------------------------------------------------

wrap_scheme_handler_factory! {
    pub struct CrimsonSchemeFactory {
        store: Arc<BrowserStore>,
    }

    impl SchemeHandlerFactory {
        fn create(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _scheme_name: Option<&CefString>,
            request: Option<&mut Request>,
        ) -> Option<ResourceHandler> {
            let Some(req) = request else {
                return None;
            };
            let url_str = CefString::from(&req.url()).to_string();
            let method = CefString::from(&req.method()).to_string();

            let mut post_body = Vec::new();
            if let Some(post_data) = req.post_data() {
                let elem_count = post_data.element_count();
                if elem_count > 0 {
                    let mut elements: Vec<Option<PostDataElement>> = vec![None; elem_count];
                    post_data.elements(Some(&mut elements));
                    for elem in elements.into_iter().flatten() {
                        let count = elem.bytes_count();
                        if count > 0 && count < 4 * 1024 * 1024 {
                            let mut buf = vec![0u8; count];
                            let read = elem.bytes(count, buf.as_mut_ptr());
                            post_body.extend_from_slice(&buf[..read]);
                        }
                    }
                }
            }

            let resp = handle_crimson_request(&url_str, &method, &post_body, &self.store);
            Some(MemoryResourceHandler::new(
                resp.status_code,
                resp.mime_type,
                Arc::new(resp.body),
                Arc::new(AtomicUsize::new(0)),
            ))
        }
    }
}

wrap_scheme_handler_factory! {
    pub struct CrimsonExtSchemeFactory {
        store: Arc<BrowserStore>,
    }

    impl SchemeHandlerFactory {
        fn create(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _scheme_name: Option<&CefString>,
            request: Option<&mut Request>,
        ) -> Option<ResourceHandler> {
            let req = request?;
            let url_str = CefString::from(&req.url()).to_string();
            let (status, mime, body) = self
                .store
                .extensions
                .serve_resource(&url_str)
                .unwrap_or_else(|| (404, "text/plain".to_string(), b"Extension resource not found".to_vec()));
            Some(MemoryResourceHandler::new(
                status,
                mime,
                Arc::new(body),
                Arc::new(AtomicUsize::new(0)),
            ))
        }
    }
}

wrap_resource_handler! {
    pub struct MemoryResourceHandler {
        status_code: i32,
        mime_type: String,
        body: Arc<Vec<u8>>,
        offset: Arc<AtomicUsize>,
    }

    impl ResourceHandler {
        fn open(
            &self,
            _request: Option<&mut Request>,
            handle_request: Option<&mut i32>,
            _callback: Option<&mut Callback>,
        ) -> i32 {
            if let Some(hr) = handle_request {
                *hr = 1;
            }
            1
        }

        fn response_headers(
            &self,
            response: Option<&mut Response>,
            response_length: Option<&mut i64>,
            _redirect_url: Option<&mut CefString>,
        ) {
            if let Some(resp) = response {
                resp.set_status(self.status_code);
                let status_text = if self.status_code == 200 { "OK" } else { "Not Found" };
                resp.set_status_text(Some(&CefString::from(status_text)));
                resp.set_mime_type(Some(&CefString::from(self.mime_type.as_str())));
                resp.set_charset(Some(&CefString::from("utf-8")));
                resp.set_header_by_name(
                    Some(&CefString::from("Access-Control-Allow-Origin")),
                    Some(&CefString::from("*")),
                    1,
                );
                resp.set_header_by_name(
                    Some(&CefString::from("Access-Control-Allow-Methods")),
                    Some(&CefString::from("GET, POST, OPTIONS")),
                    1,
                );
                resp.set_header_by_name(
                    Some(&CefString::from("Access-Control-Allow-Headers")),
                    Some(&CefString::from("Content-Type")),
                    1,
                );
                resp.set_header_by_name(
                    Some(&CefString::from("Cache-Control")),
                    Some(&CefString::from("no-store")),
                    1,
                );
            }
            if let Some(len) = response_length {
                *len = self.body.len() as i64;
            }
        }

        fn read(
            &self,
            data_out: *mut u8,
            bytes_to_read: i32,
            bytes_read: Option<&mut i32>,
            _callback: Option<&mut ResourceReadCallback>,
        ) -> i32 {
            let Some(bytes_read) = bytes_read else {
                return 0;
            };
            if bytes_to_read <= 0 || data_out.is_null() {
                *bytes_read = 0;
                return 0;
            }
            let pos = self.offset.load(Ordering::Relaxed);
            if pos >= self.body.len() {
                *bytes_read = 0;
                return 0;
            }
            let remaining = self.body.len() - pos;
            let to_copy = remaining.min(bytes_to_read as usize);
            unsafe {
                std::ptr::copy_nonoverlapping(self.body.as_ptr().add(pos), data_out, to_copy);
            }
            self.offset.store(pos + to_copy, Ordering::Relaxed);
            *bytes_read = to_copy as i32;
            1
        }
    }
}

// ---------------------------------------------------------------------------
// Per-Tab CEF Client & Handlers
// ---------------------------------------------------------------------------

wrap_client! {
    pub struct CrimsonClient {
        tab_id: u64,
        store: Arc<BrowserStore>,
        bus: Arc<EventBus>,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(CrimsonLifeSpanHandler::new(
                self.tab_id,
                self.store.clone(),
                self.bus.clone(),
            ))
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(CrimsonDisplayHandler::new(
                self.tab_id,
                self.store.clone(),
                self.bus.clone(),
            ))
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(CrimsonLoadHandler::new(
                self.tab_id,
                self.store.clone(),
                self.bus.clone(),
            ))
        }

        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(CrimsonDownloadHandler::new(self.store.clone()))
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(CrimsonRequestHandler::new(
                self.tab_id,
                self.store.clone(),
                self.bus.clone(),
            ))
        }

        fn find_handler(&self) -> Option<FindHandler> {
            Some(CrimsonFindHandler::new(self.tab_id, self.bus.clone()))
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(CrimsonContextMenuHandler::new(
                self.tab_id,
                self.bus.clone(),
            ))
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(CrimsonKeyboardHandler::new(self.bus.clone()))
        }
    }
}

wrap_life_span_handler! {
    struct CrimsonLifeSpanHandler {
        tab_id: u64,
        store: Arc<BrowserStore>,
        bus: Arc<EventBus>,
    }

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: i32,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut i32>,
        ) -> i32 {
            if let Some(url) = target_url {
                let s = url.to_string();
                if !s.is_empty() {
                    self.bus.send(BrowserEvent::OpenNewTab { url: s });
                }
            }
            // Cancel Chromium's standalone popup window — we opened it cleanly as a Crimson tab!
            1
        }

        fn on_after_created(&self, browser: Option<&mut Browser>) {
            self.store.inc_browsers();
            if let Some(b) = browser {
                self.bus.send(BrowserEvent::BrowserCreated {
                    tab_id: self.tab_id,
                    browser: b.clone(),
                });
            }
        }

        fn do_close(&self, browser: Option<&mut Browser>) -> i32 {
            if !self.store.is_closing() {
                // Closing an individual tab: destroy ONLY the tab's child HWND so CEF
                // does not send WM_CLOSE to the main parent browser window!
                if let Some(b) = browser {
                    if let Some(host) = b.host() {
                        let raw = host.window_handle();
                        if !raw.0.is_null() {
                            unsafe {
                                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(
                                    HWND(raw.0 as *mut _),
                                );
                            }
                        }
                    }
                }
                return 1;
            }
            // Shutting down the whole browser: return 0 so CEF sends the final WM_CLOSE to parent
            0
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            let remaining = self.store.dec_browsers();
            self.bus.send(BrowserEvent::BrowserClosed {
                tab_id: self.tab_id,
            });
            if self.store.is_closing() && remaining == 0 {
                cef::quit_message_loop();
            }
        }
    }
}

wrap_display_handler! {
    struct CrimsonDisplayHandler {
        tab_id: u64,
        store: Arc<BrowserStore>,
        bus: Arc<EventBus>,
    }

    impl DisplayHandler {
        fn on_address_change(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            let is_main = frame.map(|f| f.is_main() != 0).unwrap_or(true);
            if !is_main {
                return;
            }
            if let Some(u) = url {
                let url_str = u.to_string();
                self.bus.send(BrowserEvent::AddressChanged {
                    tab_id: self.tab_id,
                    url: url_str.clone(),
                });
                let en = self.store.get_settings().is_english();
                if let Some(title) = internal_page_title(&url_str, en) {
                    self.bus.send(BrowserEvent::TitleChanged {
                        tab_id: self.tab_id,
                        title: title.to_string(),
                    });
                }
            }
        }

        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            if let Some(t) = title {
                let s = t.to_string();
                if !s.is_empty() {
                    self.bus.send(BrowserEvent::TitleChanged {
                        tab_id: self.tab_id,
                        title: s,
                    });
                }
            }
        }

        fn on_favicon_urlchange(
            &self,
            browser: Option<&mut Browser>,
            icon_urls: Option<&mut CefStringList>,
        ) {
            let Some(b) = browser else { return; };
            let Some(host) = b.host() else { return; };
            let Some(list) = icon_urls else { return; };
            let urls = cef_string_list_to_vec(list);
            let chosen = urls
                .iter()
                .find(|u| !u.is_empty() && !u.ends_with(".svg"))
                .or_else(|| urls.iter().find(|u| !u.is_empty()));
            if let Some(url) = chosen {
                let mut cb = CrimsonFaviconCallback::new(self.tab_id, self.bus.clone());
                host.download_image(Some(&CefString::from(url.as_str())), 1, 32, 0, Some(&mut cb));
            }
        }

        fn on_loading_progress_change(&self, _browser: Option<&mut Browser>, progress: f64) {
            self.bus.send(BrowserEvent::LoadingProgress {
                tab_id: self.tab_id,
                progress,
            });
        }

        fn on_fullscreen_mode_change(&self, _browser: Option<&mut Browser>, fullscreen: i32) {
            self.bus.send(BrowserEvent::FullscreenChanged {
                tab_id: self.tab_id,
                fullscreen: fullscreen != 0,
            });
        }
    }
}

wrap_load_handler! {
    struct CrimsonLoadHandler {
        tab_id: u64,
        store: Arc<BrowserStore>,
        bus: Arc<EventBus>,
    }

    impl LoadHandler {
        fn on_loading_state_change(
            &self,
            _browser: Option<&mut Browser>,
            is_loading: i32,
            can_go_back: i32,
            can_go_forward: i32,
        ) {
            self.bus.send(BrowserEvent::LoadingStateChanged {
                tab_id: self.tab_id,
                is_loading: is_loading != 0,
                can_go_back: can_go_back != 0,
                can_go_forward: can_go_forward != 0,
            });
        }

        fn on_load_start(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _transition_type: TransitionType,
        ) {
            if let Some(f) = frame {
                let url_str = CefString::from(&f.url()).to_string();
                let is_main = f.is_main() != 0;
                if url_str.starts_with("http://") || url_str.starts_with("https://") {
                    for (script_url, code) in self
                        .store
                        .extensions
                        .build_injection_scripts(&url_str, is_main, true)
                    {
                        f.execute_java_script(
                            Some(&CefString::from(code.as_str())),
                            Some(&CefString::from(script_url.as_str())),
                            0,
                        );
                    }
                }
            }
        }

        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _http_status_code: i32,
        ) {
            if let Some(f) = frame {
                let is_main = f.is_main() != 0;
                let url_str = CefString::from(&f.url()).to_string();
                if is_main
                    && !url_str.is_empty()
                    && !url_str.starts_with("crimson://")
                    && !url_str.starts_with("crimson-ext://")
                    && !url_str.starts_with("data:")
                {
                    self.store.record_history(url_str.clone(), url_str.clone());
                }

                // Inject enabled WebExtensions (document_end / document_idle content scripts & CSS)
                if url_str.starts_with("http://") || url_str.starts_with("https://") {
                    for (script_url, code) in self
                        .store
                        .extensions
                        .build_injection_scripts(&url_str, is_main, false)
                    {
                        f.execute_java_script(
                            Some(&CefString::from(code.as_str())),
                            Some(&CefString::from(script_url.as_str())),
                            0,
                        );
                    }

                    // Chrome Web Store 1-click "Install in Crimson Browser" helper bar
                    if is_main
                        && !self.store.is_incognito
                        && (url_str.contains("chromewebstore.google.com/")
                            || url_str.contains("chrome.google.com/webstore/"))
                    {
                        let en = self.store.get_settings().is_english();
                        let ws_js = build_webstore_install_bar_js(en);
                        f.execute_java_script(
                            Some(&CefString::from(ws_js.as_str())),
                            Some(&CefString::from("crimson://webstore_bridge.js")),
                            0,
                        );
                    }

                    // Safe origin-matched Password Autofill & Save-Login prompt (normal mode only)
                    if is_main && !self.store.is_incognito {
                        let creds = self.store.passwords.find_for_url(&url_str);
                        let en = self.store.get_settings().is_english();
                        let autofill_js = build_password_autofill_js(&creds, en);
                        f.execute_java_script(
                            Some(&CefString::from(autofill_js.as_str())),
                            Some(&CefString::from("crimson://autofill.js")),
                            0,
                        );
                    }
                }
            }
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            // Ignore ERR_ABORTED (-3), which happens normally on redirects or user-stopped loads
            let code = error_code.get_raw();
            if code == -3 {
                return;
            }
            let Some(f) = frame else { return; };
            if f.is_main() == 0 {
                return;
            }
            let failed = failed_url.map(|s| s.to_string()).unwrap_or_default();
            if failed.starts_with("data:") {
                return;
            }
            let err_str = error_text
                .map(|s| s.to_string())
                .unwrap_or_else(|| "ERR_FAILED".to_string());
            let html = render_error_page(&failed, code, &err_str);
            let encoded: String = url::form_urlencoded::byte_serialize(html.as_bytes()).collect();
            let data_url = format!("data:text/html;charset=utf-8,{encoded}");
            f.load_url(Some(&CefString::from(data_url.as_str())));
        }
    }
}

wrap_download_handler! {
    struct CrimsonDownloadHandler {
        store: Arc<BrowserStore>,
    }

    impl DownloadHandler {
        fn can_download(
            &self,
            _browser: Option<&mut Browser>,
            _url: Option<&CefString>,
            _request_method: Option<&CefString>,
        ) -> i32 {
            1
        }

        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            suggested_name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> i32 {
            let name = suggested_name
                .map(|s| s.to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "download.bin".to_string());

            let dl_dir = PathBuf::from(self.store.get_settings().download_dir);
            let _ = std::fs::create_dir_all(&dl_dir);
            let target_path = unique_download_path(&dl_dir, &name);
            let target_str = target_path.to_string_lossy().into_owned();

            if let Some(item) = download_item {
                let rec = DownloadRecord {
                    id: item.id(),
                    filename: target_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or(name),
                    url: CefString::from(&item.url()).to_string(),
                    full_path: target_str.clone(),
                    total_bytes: item.total_bytes(),
                    received_bytes: item.received_bytes(),
                    speed_bps: item.current_speed(),
                    percent: item.percent_complete().max(0),
                    state: DownloadState::InProgress,
                    started_at: Utc::now(),
                };
                self.store.upsert_download(rec);
                self.store
                    .push_ui_command(crate::storage::UiCommand::ShowDownloadsIsland);
            }

            if let Some(cb) = callback {
                cb.cont(Some(&CefString::from(target_str.as_str())), 0);
            }
            1
        }

        fn on_download_updated(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            _callback: Option<&mut DownloadItemCallback>,
        ) {
            let Some(item) = download_item else { return; };
            if item.is_valid() == 0 {
                return;
            }
            let full_path = CefString::from(&item.full_path()).to_string();
            let filename = PathBuf::from(&full_path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| CefString::from(&item.suggested_file_name()).to_string());

            let state = if item.is_complete() != 0 {
                DownloadState::Complete
            } else if item.is_canceled() != 0 {
                DownloadState::Canceled
            } else if item.is_interrupted() != 0 {
                DownloadState::Interrupted
            } else {
                DownloadState::InProgress
            };

            let rec = DownloadRecord {
                id: item.id(),
                filename,
                url: CefString::from(&item.url()).to_string(),
                full_path,
                total_bytes: item.total_bytes(),
                received_bytes: item.received_bytes(),
                speed_bps: item.current_speed(),
                percent: if state == DownloadState::Complete {
                    100
                } else {
                    item.percent_complete().max(0)
                },
                state,
                started_at: Utc::now(),
            };
            self.store.upsert_download(rec);
            self.store
                .push_ui_command(crate::storage::UiCommand::RefreshDownloadsIsland);
        }
    }
}

wrap_request_handler! {
    struct CrimsonRequestHandler {
        tab_id: u64,
        store: Arc<BrowserStore>,
        bus: Arc<EventBus>,
    }

    impl RequestHandler {
        fn on_open_urlfrom_tab(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            target_url: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
        ) -> i32 {
            if let Some(url) = target_url {
                let s = url.to_string();
                if !s.is_empty() {
                    self.bus.send(BrowserEvent::OpenNewTab { url: s });
                    return 1;
                }
            }
            0
        }

        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            is_navigation: i32,
            _is_download: i32,
            _request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut i32>,
        ) -> Option<ResourceRequestHandler> {
            Some(CrimsonResourceRequestHandler::new(
                self.tab_id,
                is_navigation != 0,
                self.store.clone(),
                self.bus.clone(),
            ))
        }
    }
}

wrap_resource_request_handler! {
    struct CrimsonResourceRequestHandler {
        tab_id: u64,
        is_navigation: bool,
        store: Arc<BrowserStore>,
        bus: Arc<EventBus>,
    }

    impl ResourceRequestHandler {
        fn on_before_resource_load(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            let Some(req) = request else {
                return ReturnValue::CONTINUE;
            };
            let url_str = CefString::from(&req.url()).to_string();
            let is_main_nav = self.is_navigation && frame.map(|f| f.is_main() != 0).unwrap_or(false);
            let page_host = browser
                .and_then(|b| b.main_frame())
                .and_then(|mf| crate::adblock::extract_web_host(&CefString::from(&mf.url()).to_string()));

            if self.store.adblocker.should_block(&url_str, page_host.as_deref(), is_main_nav)
                || (!is_main_nav && self.store.extensions.should_block_dnr(&url_str, page_host.as_deref()))
            {
                self.bus.send(BrowserEvent::AdBlocked { tab_id: self.tab_id });
                return ReturnValue::CANCEL;
            }

            if self.store.settings.read().do_not_track {
                req.set_header_by_name(
                    Some(&CefString::from("DNT")),
                    Some(&CefString::from("1")),
                    1,
                );
            }

            ReturnValue::CONTINUE
        }
    }
}

wrap_find_handler! {
    struct CrimsonFindHandler {
        tab_id: u64,
        bus: Arc<EventBus>,
    }

    impl FindHandler {
        fn on_find_result(
            &self,
            _browser: Option<&mut Browser>,
            _identifier: i32,
            count: i32,
            _selection_rect: Option<&Rect>,
            active_match_ordinal: i32,
            _final_update: i32,
        ) {
            self.bus.send(BrowserEvent::FindResult {
                tab_id: self.tab_id,
                count,
                active_ordinal: active_match_ordinal,
            });
        }
    }
}

wrap_context_menu_handler! {
    struct CrimsonContextMenuHandler {
        tab_id: u64,
        bus: Arc<EventBus>,
    }

    impl ContextMenuHandler {
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            // Keep at least one item in MenuModel so CEF always invokes run_context_menu
            // (CEF skips run_context_menu if model.count() == 0).
            if let Some(m) = model {
                if m.count() == 0 {
                    m.add_item(1, Some(&CefString::from("Crimson")));
                }
            }
        }

        fn run_context_menu(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> i32 {
            if let Some(cb) = callback {
                cb.cancel();
            }
            let Some(p) = params else {
                return 1;
            };
            let media_type = p.media_type();
            let source_url = CefString::from(&p.source_url()).to_string();
            let has_image = p.has_image_contents() != 0 || media_type == ContextMenuMediaType::IMAGE;
            let req = ContextMenuRequest {
                tab_id: self.tab_id,
                client_x: p.xcoord(),
                client_y: p.ycoord(),
                link_url: CefString::from(&p.link_url()).to_string(),
                image_url: if has_image { source_url } else { String::new() },
                has_image,
                page_url: CefString::from(&p.page_url()).to_string(),
                page_title: CefString::from(&p.title_text()).to_string(),
                selection_text: CefString::from(&p.selection_text()).to_string(),
                is_editable: p.is_editable() != 0,
                can_go_back: browser.as_ref().map(|b| b.can_go_back() != 0).unwrap_or(false),
                can_go_forward: browser.as_ref().map(|b| b.can_go_forward() != 0).unwrap_or(false),
            };
            self.bus.send(BrowserEvent::ShowContextMenu(req));
            1
        }
    }
}

wrap_download_image_callback! {
    struct CrimsonFaviconCallback {
        tab_id: u64,
        bus: Arc<EventBus>,
    }

    impl DownloadImageCallback {
        fn on_download_image_finished(
            &self,
            _image_url: Option<&CefString>,
            _http_status_code: i32,
            image: Option<&mut Image>,
        ) {
            let Some(img) = image else { return; };
            let mut w = 0i32;
            let mut h = 0i32;
            let Some(bin) = img.as_bitmap(
                1.0,
                ColorType::BGRA_8888,
                AlphaType::POSTMULTIPLIED,
                Some(&mut w),
                Some(&mut h),
            ) else {
                return;
            };
            if w <= 0 || h <= 0 {
                return;
            }
            if let Some(bgra) = binary_value_to_vec(&bin) {
                if bgra.len() >= (w as usize) * (h as usize) * 4 {
                    self.bus.send(BrowserEvent::FaviconLoaded {
                        tab_id: self.tab_id,
                        width: w as u32,
                        height: h as u32,
                        bgra,
                    });
                }
            }
        }
    }
}

fn cef_string_list_to_vec(list: &mut CefStringList) -> Vec<String> {
    let raw: *mut cef::sys::_cef_string_list_t = list.into();
    if raw.is_null() {
        return Vec::new();
    }
    unsafe {
        let count = cef::sys::cef_string_list_size(raw);
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let mut val: cef::sys::_cef_string_utf16_t = std::mem::zeroed();
            if cef::sys::cef_string_list_value(raw, i, &mut val) > 0 {
                let s = CefString::from(&val as *const _).to_string();
                if !s.is_empty() {
                    out.push(s);
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageActionMode {
    CopyToClipboard,
    SaveAs,
}

wrap_download_image_callback! {
    struct CrimsonImageDownloadCallback {
        mode: ImageActionMode,
        en: bool,
    }

    impl DownloadImageCallback {
        fn on_download_image_finished(
            &self,
            image_url: Option<&CefString>,
            _http_status_code: i32,
            image: Option<&mut Image>,
        ) {
            let Some(img) = image else { return; };
            let url_str = image_url.map(|s| s.to_string()).unwrap_or_default();

            match self.mode {
                ImageActionMode::CopyToClipboard => {
                    let mut bw = 0i32;
                    let mut bh = 0i32;
                    let bgra = img
                        .as_bitmap(1.0, ColorType::BGRA_8888, AlphaType::OPAQUE, Some(&mut bw), Some(&mut bh))
                        .and_then(|bin| binary_value_to_vec(&bin));
                    let mut pw = 0i32;
                    let mut ph = 0i32;
                    let png = img
                        .as_png(1.0, 1, Some(&mut pw), Some(&mut ph))
                        .and_then(|bin| binary_value_to_vec(&bin));
                    write_image_to_clipboard(bgra.as_deref(), bw, bh, png.as_deref());
                }
                ImageActionMode::SaveAs => {
                    let mut pw = 0i32;
                    let mut ph = 0i32;
                    let png = img
                        .as_png(1.0, 1, Some(&mut pw), Some(&mut ph))
                        .and_then(|bin| binary_value_to_vec(&bin));
                    let mut jw = 0i32;
                    let mut jh = 0i32;
                    let jpg = img
                        .as_jpeg(1.0, 92, Some(&mut jw), Some(&mut jh))
                        .and_then(|bin| binary_value_to_vec(&bin));
                    let suggested = derive_image_filename(&url_str);
                    let en = self.en;
                    if png.is_some() || jpg.is_some() {
                        std::thread::spawn(move || {
                            save_image_via_dialog(suggested, png, jpg, en);
                        });
                    }
                }
            }
        }
    }
}

pub fn trigger_image_action(browser: &Browser, url: &str, mode: ImageActionMode, en: bool) {
    if let Some(host) = browser.host() {
        let mut cb = CrimsonImageDownloadCallback::new(mode, en);
        host.download_image(Some(&CefString::from(url)), 0, 0, 0, Some(&mut cb));
    }
}

fn binary_value_to_vec(bin: &BinaryValue) -> Option<Vec<u8>> {
    let sz = bin.size();
    if sz == 0 {
        return None;
    }
    let raw = bin.raw_data();
    if raw.is_null() {
        return None;
    }
    let slice = unsafe { std::slice::from_raw_parts(raw as *const u8, sz) };
    Some(slice.to_vec())
}

pub fn write_image_to_clipboard(bgra: Option<&[u8]>, w: i32, h: i32, png: Option<&[u8]>) {
    unsafe {
        if OpenClipboard(None).is_err() {
            return;
        }
        let _ = EmptyClipboard();

        // 1. Standard CF_DIB (bottom-up 32bpp BGRA) — works in Paint, Word, Telegram, Discord, etc.
        if let Some(pixels) = bgra {
            if w > 0 && h > 0 {
                let stride = (w as usize) * 4;
                let expected = stride * (h as usize);
                if pixels.len() >= expected {
                    let hdr_sz = std::mem::size_of::<BITMAPINFOHEADER>();
                    let total = hdr_sz + expected;
                    if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, total) {
                        let ptr = GlobalLock(hmem) as *mut u8;
                        if !ptr.is_null() {
                            let bih = BITMAPINFOHEADER {
                                biSize: hdr_sz as u32,
                                biWidth: w,
                                biHeight: h, // positive = bottom-up DIB
                                biPlanes: 1,
                                biBitCount: 32,
                                biCompression: BI_RGB.0,
                                biSizeImage: expected as u32,
                                biXPelsPerMeter: 0,
                                biYPelsPerMeter: 0,
                                biClrUsed: 0,
                                biClrImportant: 0,
                            };
                            std::ptr::copy_nonoverlapping(
                                &bih as *const BITMAPINFOHEADER as *const u8,
                                ptr,
                                hdr_sz,
                            );
                            let dst = ptr.add(hdr_sz);
                            for row in 0..(h as usize) {
                                let src_row = (h as usize - 1 - row) * stride;
                                std::ptr::copy_nonoverlapping(
                                    pixels.as_ptr().add(src_row),
                                    dst.add(row * stride),
                                    stride,
                                );
                            }
                            let _ = GlobalUnlock(hmem);
                            let _ = SetClipboardData(CF_DIB_VAL, Some(HANDLE(hmem.0)));
                        }
                    }
                }
            }
        }

        // 2. Registered "PNG" format — preserves full alpha transparency in modern apps
        if let Some(png_bytes) = png {
            let fmt = RegisterClipboardFormatW(w!("PNG"));
            if fmt != 0 && !png_bytes.is_empty() {
                if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, png_bytes.len()) {
                    let ptr = GlobalLock(hmem) as *mut u8;
                    if !ptr.is_null() {
                        std::ptr::copy_nonoverlapping(png_bytes.as_ptr(), ptr, png_bytes.len());
                        let _ = GlobalUnlock(hmem);
                        let _ = SetClipboardData(fmt, Some(HANDLE(hmem.0)));
                    }
                }
            }
        }

        let _ = CloseClipboard();
    }
}

fn derive_image_filename(url_str: &str) -> String {
    if let Ok(parsed) = url::Url::parse(url_str) {
        if let Some(seg) = parsed.path_segments().and_then(|s| s.last()) {
            let clean = seg.trim();
            if !clean.is_empty() && clean.len() <= 80 {
                let stem = clean
                    .split('.')
                    .next()
                    .unwrap_or("image")
                    .chars()
                    .map(|c| match c {
                        '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
                        _ => c,
                    })
                    .collect::<String>();
                if !stem.is_empty() {
                    return format!("{stem}.png");
                }
            }
        }
    }
    "crimson-image.png".to_string()
}

fn save_image_via_dialog(
    suggested: String,
    png: Option<Vec<u8>>,
    jpg: Option<Vec<u8>>,
    en: bool,
) {
    let filter_str = if en {
        "PNG Image (*.png)\0*.png\0JPEG Image (*.jpg)\0*.jpg\0\0"
    } else {
        "Изображение PNG (*.png)\0*.png\0Изображение JPEG (*.jpg)\0*.jpg\0\0"
    };
    let filter_wide: Vec<u16> = OsStr::new(filter_str).encode_wide().collect();
    let title_str = if en {
        "Copy image as...\0"
    } else {
        "Копировать изображение как...\0"
    };
    let title_wide: Vec<u16> = OsStr::new(title_str).encode_wide().collect();
    let def_ext: Vec<u16> = OsStr::new("png\0").encode_wide().collect();

    let mut file_buf = vec![0u16; 1024];
    let sug_wide: Vec<u16> = OsStr::new(&suggested).encode_wide().collect();
    let copy_len = sug_wide.len().min(file_buf.len() - 1);
    file_buf[..copy_len].copy_from_slice(&sug_wide[..copy_len]);

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: HWND::default(),
        lpstrFilter: PCWSTR(filter_wide.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title_wide.as_ptr()),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        lpstrDefExt: PCWSTR(def_ext.as_ptr()),
        ..Default::default()
    };

    let ok = unsafe { GetSaveFileNameW(&mut ofn).as_bool() };
    if !ok {
        return;
    }

    let nul_pos = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
    let chosen = String::from_utf16_lossy(&file_buf[..nul_pos]);
    if chosen.is_empty() {
        return;
    }

    let lower = chosen.to_lowercase();
    let want_jpg = ofn.nFilterIndex == 2 || lower.ends_with(".jpg") || lower.ends_with(".jpeg");
    if want_jpg {
        if let Some(bytes) = jpg.or(png) {
            let _ = std::fs::write(&chosen, bytes);
        }
    } else if let Some(bytes) = png.or(jpg) {
        let _ = std::fs::write(&chosen, bytes);
    }
}

wrap_keyboard_handler! {
    struct CrimsonKeyboardHandler {
        bus: Arc<EventBus>,
    }

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            _browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut cef::sys::MSG>,
            is_keyboard_shortcut: Option<&mut i32>,
        ) -> i32 {
            let Some(ev) = event else { return 0; };
            if ev.type_ != KeyEventType::RAWKEYDOWN && ev.type_ != KeyEventType::KEYDOWN {
                return 0;
            }
            let ctrl = (ev.modifiers & 4) != 0; // EVENTFLAG_CONTROL_DOWN
            let shift = (ev.modifiers & 2) != 0; // EVENTFLAG_SHIFT_DOWN
            let alt = (ev.modifiers & 8) != 0; // EVENTFLAG_ALT_DOWN
            let vk = ev.windows_key_code;

            let shortcut = match (ctrl, shift, alt, vk) {
                (true, false, false, 0x54) => Some(BrowserShortcut::NewTab),            // Ctrl+T
                (true, false, false, 0x57) => Some(BrowserShortcut::CloseTab),          // Ctrl+W
                (true, true, false, 0x54) => Some(BrowserShortcut::ReopenTab),          // Ctrl+Shift+T
                (true, false, false, 0x09) => Some(BrowserShortcut::NextTab),           // Ctrl+Tab
                (true, true, false, 0x09) => Some(BrowserShortcut::PrevTab),            // Ctrl+Shift+Tab
                (true, false, false, 0x4C) => Some(BrowserShortcut::FocusOmnibox),      // Ctrl+L
                (false, false, true, 0x44) => Some(BrowserShortcut::FocusOmnibox),      // Alt+D
                (true, false, false, 0x46) => Some(BrowserShortcut::Find),              // Ctrl+F
                (true, false, false, 0x52) => Some(BrowserShortcut::Reload),            // Ctrl+R
                (true, true, false, 0x52) => Some(BrowserShortcut::HardReload),         // Ctrl+Shift+R
                (false, false, false, 0x74) => Some(BrowserShortcut::Reload),           // F5
                (true, false, false, 0x74) => Some(BrowserShortcut::HardReload),        // Ctrl+F5
                (false, false, true, 0x25) => Some(BrowserShortcut::Back),              // Alt+Left
                (false, false, true, 0x27) => Some(BrowserShortcut::Forward),           // Alt+Right
                (true, false, false, 0x48) => Some(BrowserShortcut::History),           // Ctrl+H
                (true, false, false, 0x4A) => Some(BrowserShortcut::Downloads),         // Ctrl+J
                (true, false, false, 0x44) => Some(BrowserShortcut::BookmarkCurrent),   // Ctrl+D
                (true, true, false, 0x42) => Some(BrowserShortcut::ToggleBookmarksBar), // Ctrl+Shift+B
                (true, true, false, 0x49) => Some(BrowserShortcut::DevTools),           // Ctrl+Shift+I
                (false, false, false, 0x7B) => Some(BrowserShortcut::DevTools),         // F12
                (true, false, false, 0xBB) | (true, false, false, 0x6B) => Some(BrowserShortcut::ZoomIn),    // Ctrl++
                (true, false, false, 0xBD) | (true, false, false, 0x6D) => Some(BrowserShortcut::ZoomOut),   // Ctrl+-
                (true, false, false, 0x30) | (true, false, false, 0x60) => Some(BrowserShortcut::ZoomReset), // Ctrl+0
                (true, false, false, 0xBC) => Some(BrowserShortcut::Settings),          // Ctrl+,
                (true, true, false, 0x4E) => Some(BrowserShortcut::NewIncognitoWindow), // Ctrl+Shift+N
                (true, false, false, 0x4D) => Some(BrowserShortcut::ToggleMuteTab),     // Ctrl+M
                (true, true, false, 0x53) => Some(BrowserShortcut::ToggleSplitView),    // Ctrl+Shift+S
                (true, true, false, 0x50) => Some(BrowserShortcut::Screenshot),         // Ctrl+Shift+P
                (false, false, false, 0x1B) => Some(BrowserShortcut::Escape),           // Esc
                (true, false, false, k) if (0x31..=0x39).contains(&k) => {
                    Some(BrowserShortcut::SelectTab((k - 0x31) as usize))               // Ctrl+1..9
                }
                _ => None,
            };

            if let Some(sc) = shortcut {
                if sc == BrowserShortcut::Escape {
                    // Let the webpage also see Escape (e.g. closing modals), while notifying shell
                    self.bus.send(BrowserEvent::Shortcut(sc));
                    return 0;
                }
                if let Some(flag) = is_keyboard_shortcut {
                    *flag = 1;
                }
                self.bus.send(BrowserEvent::Shortcut(sc));
                return 1;
            }
            0
        }
    }
}

/// Spawns a new native Chromium child browser inside `parent_hwnd` for `tab_id`.
pub fn create_tab_browser(
    parent_hwnd: isize,
    bounds: Rect,
    tab_id: u64,
    url: &str,
    store: Arc<BrowserStore>,
    bus: Arc<EventBus>,
) {
    let parent_handle = cef::sys::HWND(parent_hwnd as *mut _);
    let mut window_info = WindowInfo::default().set_as_child(parent_handle, &bounds);
    window_info.runtime_style = RuntimeStyle::ALLOY;

    let mut browser_settings = BrowserSettings::default();
    // Dark crimson-obsidian or amethyst-obsidian background while page loads (eliminates white flash!)
    browser_settings.background_color = if store.is_incognito { 0xFF0B0714 } else { 0xFF0C080B };

    let mut client = CrimsonClient::new(tab_id, store, bus);
    let target_url = if url.is_empty() { URL_NEWTAB } else { url };

    browser_host_create_browser(
        Some(&window_info),
        Some(&mut client),
        Some(&CefString::from(target_url)),
        Some(&browser_settings),
        None,
        None,
    );
}

/// Opens Chromium DevTools in a clean popup window for the given browser.
pub fn open_devtools_window(browser: &Browser, inspect_at: Option<(i32, i32)>) {
    if let Some(host) = browser.host() {
        let mut wi = WindowInfo::default().set_as_popup(
            cef::sys::HWND(std::ptr::null_mut()),
            "Crimson DevTools — Chromium Inspector",
        );
        wi.runtime_style = RuntimeStyle::ALLOY;
        let bs = BrowserSettings::default();
        let pt = inspect_at.map(|(x, y)| Point { x, y });
        host.show_dev_tools(Some(&wi), None, Some(&bs), pt.as_ref());
    }
}

/// Injects imported cookies directly into Crimson Browser's global Chromium CookieManager.
pub fn inject_cookies_into_cef(cookies: &[crate::importer::ImportedCookie]) {
    if cookies.is_empty() {
        return;
    }
    let Some(ctx) = request_context_get_global_context() else {
        return;
    };
    let Some(cm) = ctx.cookie_manager(None) else {
        return;
    };
    const WEBKIT_EPOCH_OFFSET_SECS: i64 = 11_644_473_600;
    for c in cookies {
        let mut cef_cookie = Cookie::default();
        cef_cookie.name = CefString::from(c.name.as_str());
        cef_cookie.value = CefString::from(c.value.as_str());
        // Preserve host-only semantics (and __Host- cookies!) when domain does not start with '.'
        if c.domain.starts_with('.') {
            cef_cookie.domain = CefString::from(c.domain.as_str());
        } else {
            cef_cookie.domain = CefString::default();
        }
        cef_cookie.path = CefString::from(c.path.as_str());
        cef_cookie.secure = if c.secure { 1 } else { 0 };
        cef_cookie.httponly = if c.httponly { 1 } else { 0 };
        if let Some(exp_unix) = c.expires_unix {
            if exp_unix > 0 {
                cef_cookie.has_expires = 1;
                cef_cookie.expires = Basetime {
                    val: (exp_unix + WEBKIT_EPOCH_OFFSET_SECS) * 1_000_000,
                };
            }
        }
        cef_cookie.same_site = match c.same_site {
            0 => CookieSameSite::NO_RESTRICTION,
            1 => CookieSameSite::LAX_MODE,
            2 => CookieSameSite::STRICT_MODE,
            _ => CookieSameSite::UNSPECIFIED,
        };
        cm.set_cookie(Some(&CefString::from(c.url.as_str())), Some(&cef_cookie), None);
    }
    cm.flush_store(None);
}

/// Injects a sleek floating "Install in Crimson Browser" pill on Chrome Web Store extension pages.
fn build_webstore_install_bar_js(en: bool) -> String {
    let lbl_btn = if en { "Install in Crimson" } else { "Установить в Crimson" };
    let lbl_busy = if en { "Downloading .crx..." } else { "Загрузка .crx..." };
    let lbl_done = if en { "Installed! Restart Crimson" } else { "Установлено! Перезапустить" };
    let lbl_err = if en { "Install failed" } else { "Ошибка установки" };
    format!(
        r#"(function(){{
  if (window.__crimsonWsBridge) return;
  window.__crimsonWsBridge = true;
  function findExtId() {{
    const m = location.pathname.match(/\/([a-p]{{32}})(?:\/|$)/);
    return m ? m[1] : null;
  }}
  function syncBar() {{
    const id = findExtId();
    const old = document.getElementById('__crimson_ws_bar');
    if (!id) {{ if (old) old.remove(); return; }}
    if (old && old.dataset.extId === id) return;
    if (old) old.remove();
    const bar = document.createElement('div');
    bar.id = '__crimson_ws_bar';
    bar.dataset.extId = id;
    bar.style.cssText = 'position:fixed;bottom:22px;right:24px;z-index:2147483647;background:linear-gradient(135deg,#1d0c16,#12070e);border:1px solid rgba(244,63,94,0.72);border-radius:16px;padding:12px 16px;box-shadow:0 18px 46px rgba(0,0,0,0.78),0 0 28px rgba(225,29,72,0.28);font:600 13.5px "Segoe UI",system-ui,sans-serif;color:#faf2f6;display:flex;align-items:center;gap:12px;';
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.textContent = '🧩 {lbl_btn}';
    btn.style.cssText = 'background:linear-gradient(135deg,#f43f5e,#be123c);color:#fff;border:none;border-radius:10px;padding:9px 16px;font:700 13.5px "Segoe UI",system-ui,sans-serif;cursor:pointer;box-shadow:0 6px 20px rgba(225,29,72,0.45);';
    btn.onclick = async () => {{
      if (btn.dataset.state === 'done') {{
        fetch('crimson://api/restart').catch(() => {{}});
        return;
      }}
      btn.disabled = true;
      btn.textContent = '⏳ {lbl_busy}';
      try {{
        const r = await fetch('crimson://api/extensions/install_webstore?input=' + encodeURIComponent(id));
        const d = await r.json();
        if (d.ok) {{
          btn.disabled = false;
          btn.dataset.state = 'done';
          btn.style.background = 'linear-gradient(135deg,#10b981,#059669)';
          btn.textContent = '↻ {lbl_done}';
        }} else {{
          btn.disabled = false;
          btn.textContent = '⚠ ' + (d.error || '{lbl_err}');
        }}
      }} catch (e) {{
        btn.disabled = false;
        btn.textContent = '⚠ {lbl_err}';
      }}
    }};
    bar.appendChild(btn);
    document.body.appendChild(bar);
  }}
  syncBar();
  setInterval(syncBar, 1000);
}})();"#
    )
}

/// Generates a lightweight, origin-matched password autofill & save helper for login forms.
fn build_password_autofill_js(creds: &[crate::passwords::SavedPassword], en: bool) -> String {
    let creds_json = serde_json::to_string(
        &creds
            .iter()
            .map(|c| serde_json::json!({ "u": c.username, "p": c.password }))
            .collect::<Vec<_>>(),
    )
    .unwrap_or_else(|_| "[]".to_string());
    let lbl_fill = if en { "Fill login" } else { "Заполнить вход" };
    let lbl_save_q = if en {
        "Save password in Crimson?"
    } else {
        "Сохранить пароль в Crimson?"
    };
    let lbl_save = if en { "Save" } else { "Сохранить" };
    let lbl_no = if en { "Not now" } else { "Не сейчас" };
    format!(
        r#"(function(){{
  if (window.__crimsonPwInstalled) return;
  window.__crimsonPwInstalled = true;
  const CREDS = {creds_json};
  function setVal(el, v) {{
    if (!el) return;
    const desc = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value');
    if (desc && desc.set) desc.set.call(el, v); else el.value = v;
    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
  }}
  function findUserInput(pw) {{
    const form = pw.form || pw.closest('form') || document;
    const inputs = Array.from(form.querySelectorAll('input:not([type=hidden]):not([type=password]):not([type=submit]):not([type=button]):not([type=checkbox]):not([type=radio])'));
    const idx = Array.from(form.querySelectorAll('input')).indexOf(pw);
    for (let i = inputs.length - 1; i >= 0; i--) {{
      const el = inputs[i];
      const t = (el.type || '').toLowerCase();
      if (t === 'email' || t === 'text' || t === 'tel' || t === '') {{
        if (idx < 0 || Array.from(form.querySelectorAll('input')).indexOf(el) < idx) return el;
      }}
    }}
    return inputs[0] || null;
  }}
  function attachAutofill() {{
    if (!CREDS.length) return;
    const pws = document.querySelectorAll('input[type="password"]');
    pws.forEach(pw => {{
      if (pw.dataset.crimsonAf) return;
      pw.dataset.crimsonAf = '1';
      if (!pw.value && CREDS.length === 1) {{
        const uEl = findUserInput(pw);
        if (uEl && !uEl.value && CREDS[0].u) setVal(uEl, CREDS[0].u);
        setVal(pw, CREDS[0].p);
      }}
      pw.addEventListener('focus', () => {{
        if (document.getElementById('__crimson_af_pop')) return;
        const r = pw.getBoundingClientRect();
        const box = document.createElement('div');
        box.id = '__crimson_af_pop';
        box.style.cssText = 'position:fixed;z-index:2147483647;background:#160b12;border:1px solid rgba(244,63,94,0.65);border-radius:11px;padding:6px;box-shadow:0 12px 32px rgba(0,0,0,0.75);font:12.5px "Segoe UI",system-ui,sans-serif;color:#faf2f6;min-width:210px;';
        box.style.left = Math.max(8, Math.min(window.innerWidth - 240, r.left)) + 'px';
        box.style.top = Math.min(window.innerHeight - 120, r.bottom + 6) + 'px';
        CREDS.forEach(c => {{
          const btn = document.createElement('button');
          btn.type = 'button';
          btn.textContent = '🔑 ' + (c.u || '{lbl_fill}');
          btn.style.cssText = 'display:block;width:100%;text-align:left;background:transparent;border:none;color:#faf2f6;padding:7px 10px;border-radius:7px;cursor:pointer;font-size:12.5px;';
          btn.onmouseenter = () => btn.style.background = 'rgba(225,29,72,0.32)';
          btn.onmouseleave = () => btn.style.background = 'transparent';
          btn.onmousedown = (e) => {{
            e.preventDefault();
            const uEl = findUserInput(pw);
            if (uEl && c.u) setVal(uEl, c.u);
            setVal(pw, c.p);
            box.remove();
          }};
          box.appendChild(btn);
        }});
        document.body.appendChild(box);
        const kill = () => {{ box.remove(); document.removeEventListener('mousedown', kill); }};
        setTimeout(() => document.addEventListener('mousedown', kill), 30);
      }});
    }});
  }}
  attachAutofill();
  new MutationObserver(attachAutofill).observe(document.documentElement, {{ childList: true, subtree: true }});

  document.addEventListener('submit', (ev) => {{
    const form = ev.target;
    if (!form || !form.querySelector) return;
    const pw = form.querySelector('input[type="password"]');
    if (!pw || !pw.value) return;
    const uEl = findUserInput(pw);
    const username = uEl ? (uEl.value || '').trim() : '';
    const password = pw.value;
    if (CREDS.some(c => c.u === username && c.p === password)) return;
    const bar = document.createElement('div');
    bar.style.cssText = 'position:fixed;top:14px;right:16px;z-index:2147483647;background:#170b13;border:1px solid rgba(244,63,94,0.65);border-radius:14px;padding:12px 14px;box-shadow:0 16px 40px rgba(0,0,0,0.75);font:13px "Segoe UI",system-ui,sans-serif;color:#faf2f6;display:flex;align-items:center;gap:10px;';
    bar.innerHTML = '<span>🔑 {lbl_save_q}</span>';
    const bSave = document.createElement('button');
    bSave.textContent = '{lbl_save}';
    bSave.style.cssText = 'background:#e11d48;color:#fff;border:none;border-radius:8px;padding:6px 12px;font-weight:600;cursor:pointer;';
    bSave.onclick = () => {{
      fetch('crimson://api/passwords/save', {{
        method: 'POST',
        body: JSON.stringify({{ url: location.href, username, password, source: 'Crimson Browser' }})
      }}).catch(() => {{}});
      bar.remove();
    }};
    const bNo = document.createElement('button');
    bNo.textContent = '{lbl_no}';
    bNo.style.cssText = 'background:rgba(255,255,255,0.08);color:#ccb4c1;border:none;border-radius:8px;padding:6px 10px;cursor:pointer;';
    bNo.onclick = () => bar.remove();
    bar.appendChild(bSave);
    bar.appendChild(bNo);
    document.body.appendChild(bar);
    setTimeout(() => bar.remove(), 12000);
  }}, true);
}})();"#
    )
}

fn unique_download_path(dir: &PathBuf, name: &str) -> PathBuf {
    let sanitized: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            _ => c,
        })
        .collect();
    let candidate = dir.join(&sanitized);
    if !candidate.exists() {
        return candidate;
    }
    let stem = candidate
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let ext = candidate
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for i in 1..1000 {
        let next = dir.join(format!("{stem} ({i}){ext}"));
        if !next.exists() {
            return next;
        }
    }
    candidate
}
