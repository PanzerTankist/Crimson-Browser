use crate::adblock::AdBlocker;
use crate::config::{data_dir, BrowserSettings, URL_NEWTAB};
use crate::extensions::ExtensionManager;
use crate::importer::ImportedCookie;
use crate::passwords::PasswordVault;
use chrono::{DateTime, Utc};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bookmark {
    pub id: String,
    pub title: String,
    pub url: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PinnedSite {
    pub id: String,
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    pub title: String,
    pub url: String,
    pub visited_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DownloadState {
    InProgress,
    Complete,
    Canceled,
    Interrupted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadRecord {
    pub id: u32,
    pub filename: String,
    pub url: String,
    pub full_path: String,
    pub total_bytes: i64,
    pub received_bytes: i64,
    pub speed_bps: i64,
    pub percent: i32,
    pub state: DownloadState,
    pub started_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SavedSession {
    pub urls: Vec<String>,
    pub active_index: usize,
}

#[derive(Debug, Clone)]
pub enum UiCommand {
    OpenTab(String),
    SyncChrome,
    ApplySettings,
    ShowDownloadsIsland,
    RefreshDownloadsIsland,
    InjectCookies(Vec<ImportedCookie>),
    RestartBrowser,
}

pub struct BrowserStore {
    pub is_incognito: bool,
    pub settings: RwLock<BrowserSettings>,
    pub bookmarks: RwLock<Vec<Bookmark>>,
    pub pinned_sites: RwLock<Vec<PinnedSite>>,
    pub history: RwLock<Vec<HistoryEntry>>,
    pub downloads: RwLock<Vec<DownloadRecord>>,
    pub closed_tabs: RwLock<Vec<String>>,
    pub adblocker: AdBlocker,
    pub passwords: PasswordVault,
    pub extensions: ExtensionManager,
    pub pending_commands: RwLock<Vec<UiCommand>>,
    pub main_hwnd: RwLock<isize>,
    pub open_browsers: AtomicUsize,
    pub is_closing: AtomicBool,
}

impl BrowserStore {
    pub fn load(is_incognito: bool) -> Arc<Self> {
        let settings = load_json::<BrowserSettings>(&settings_path()).unwrap_or_default();
        let bookmarks = load_json::<Vec<Bookmark>>(&bookmarks_path()).unwrap_or_default();
        let pinned_sites = load_json::<Vec<PinnedSite>>(&pinned_path()).unwrap_or_default();
        let history = if is_incognito {
            Vec::new()
        } else {
            load_json::<Vec<HistoryEntry>>(&history_path()).unwrap_or_default()
        };
        let mut downloads = if is_incognito {
            Vec::new()
        } else {
            load_json::<Vec<DownloadRecord>>(&downloads_path()).unwrap_or_default()
        };
        // Any download that was still marked in-progress from a previous crash becomes interrupted
        for d in &mut downloads {
            if d.state == DownloadState::InProgress {
                d.state = DownloadState::Interrupted;
            }
        }

        let adblocker = AdBlocker::new(
            settings.adblock_enabled,
            &settings.custom_blocked_domains,
            &settings.adblock_whitelisted_hosts,
        );
        let passwords = PasswordVault::load();
        let extensions = ExtensionManager::load();

        let store = Arc::new(Self {
            is_incognito,
            settings: RwLock::new(settings),
            bookmarks: RwLock::new(bookmarks),
            pinned_sites: RwLock::new(pinned_sites),
            history: RwLock::new(history),
            downloads: RwLock::new(downloads),
            closed_tabs: RwLock::new(Vec::new()),
            adblocker,
            passwords,
            extensions,
            pending_commands: RwLock::new(Vec::new()),
            main_hwnd: RwLock::new(0),
            open_browsers: AtomicUsize::new(0),
            is_closing: AtomicBool::new(false),
        });

        // Ensure starter files exist on first launch (only in normal mode)
        if !is_incognito {
            if !bookmarks_path().exists() {
                store.save_bookmarks();
            }
            if !settings_path().exists() {
                store.save_settings();
            }
        }

        store
    }

    pub fn set_main_hwnd(&self, hwnd: isize) {
        *self.main_hwnd.write() = hwnd;
    }

    pub fn inc_browsers(&self) -> usize {
        self.open_browsers.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn dec_browsers(&self) -> usize {
        let prev = self.open_browsers.fetch_sub(1, Ordering::SeqCst);
        prev.saturating_sub(1)
    }

    pub fn browser_count(&self) -> usize {
        self.open_browsers.load(Ordering::SeqCst)
    }

    pub fn set_closing(&self, closing: bool) {
        self.is_closing.store(closing, Ordering::SeqCst);
    }

    pub fn is_closing(&self) -> bool {
        self.is_closing.load(Ordering::SeqCst)
    }

    pub fn push_ui_command(&self, cmd: UiCommand) {
        self.pending_commands.write().push(cmd);
        let hwnd = *self.main_hwnd.read();
        if hwnd != 0 {
            unsafe {
                use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
                use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
                let _ = PostMessageW(
                    Some(HWND(hwnd as *mut _)),
                    crate::ui::WM_CRIMSON_COMMAND,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    pub fn drain_ui_commands(&self) -> Vec<UiCommand> {
        let mut guard = self.pending_commands.write();
        std::mem::take(&mut *guard)
    }

    // --- Settings ---
    pub fn get_settings(&self) -> BrowserSettings {
        self.settings.read().clone()
    }

    pub fn update_settings(&self, new_settings: BrowserSettings) {
        self.adblocker.set_enabled(new_settings.adblock_enabled);
        self.adblocker
            .set_custom_domains(&new_settings.custom_blocked_domains);
        *self.settings.write() = new_settings;
        self.save_settings();
        self.push_ui_command(UiCommand::ApplySettings);
    }

    pub fn toggle_adblock(&self) -> bool {
        let mut s = self.settings.write();
        s.adblock_enabled = !s.adblock_enabled;
        let enabled = s.adblock_enabled;
        self.adblocker.set_enabled(enabled);
        drop(s);
        self.save_settings();
        self.push_ui_command(UiCommand::SyncChrome);
        enabled
    }

    pub fn toggle_site_shield(&self, host: &str) -> bool {
        let active = self.adblocker.toggle_site_whitelist(host);
        {
            let mut s = self.settings.write();
            s.adblock_whitelisted_hosts = self.adblocker.list_whitelisted_hosts();
        }
        self.save_settings();
        self.push_ui_command(UiCommand::SyncChrome);
        active
    }

    pub fn toggle_bookmarks_bar(&self) -> bool {
        let mut s = self.settings.write();
        s.show_bookmarks_bar = !s.show_bookmarks_bar;
        let visible = s.show_bookmarks_bar;
        drop(s);
        self.save_settings();
        visible
    }

    pub fn toggle_toolbar_button(&self, key: &str) -> bool {
        let k = key.trim().to_lowercase();
        if k.is_empty() {
            return true;
        }
        let mut s = self.settings.write();
        let now_visible = if let Some(pos) = s
            .hidden_toolbar_buttons
            .iter()
            .position(|x| x.eq_ignore_ascii_case(&k))
        {
            s.hidden_toolbar_buttons.remove(pos);
            true
        } else {
            s.hidden_toolbar_buttons.push(k);
            false
        };
        drop(s);
        self.save_settings();
        self.push_ui_command(UiCommand::SyncChrome);
        now_visible
    }

    pub fn reset_toolbar_buttons(&self) {
        {
            let mut s = self.settings.write();
            s.hidden_toolbar_buttons.clear();
        }
        self.save_settings();
        self.push_ui_command(UiCommand::SyncChrome);
    }

    pub fn save_settings(&self) {
        let s = self.settings.read().clone();
        save_json(&settings_path(), &s);
    }

    // --- Bookmarks ---
    pub fn list_bookmarks(&self) -> Vec<Bookmark> {
        self.bookmarks.read().clone()
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        let norm = normalize_url(url);
        self.bookmarks
            .read()
            .iter()
            .any(|b| normalize_url(&b.url) == norm)
    }

    pub fn add_bookmark(&self, title: String, url: String) -> Bookmark {
        let clean_title = if title.trim().is_empty() {
            url.clone()
        } else {
            title.trim().to_string()
        };
        let norm = normalize_url(&url);
        let mut list = self.bookmarks.write();
        if let Some(existing) = list.iter_mut().find(|b| normalize_url(&b.url) == norm) {
            existing.title = clean_title;
            let ret = existing.clone();
            drop(list);
            self.save_bookmarks();
            self.push_ui_command(UiCommand::SyncChrome);
            return ret;
        }
        let bm = Bookmark {
            id: gen_id(),
            title: clean_title,
            url,
            created_at: Utc::now(),
        };
        list.push(bm.clone());
        drop(list);
        self.save_bookmarks();
        self.push_ui_command(UiCommand::SyncChrome);
        bm
    }

    pub fn toggle_bookmark(&self, title: String, url: String) -> bool {
        if url.is_empty() || url.starts_with("crimson://") {
            return false;
        }
        if self.is_bookmarked(&url) {
            let norm = normalize_url(&url);
            self.bookmarks
                .write()
                .retain(|b| normalize_url(&b.url) != norm);
            self.save_bookmarks();
            self.push_ui_command(UiCommand::SyncChrome);
            false
        } else {
            self.add_bookmark(title, url);
            true
        }
    }

    pub fn remove_bookmark(&self, id: &str) {
        self.bookmarks.write().retain(|b| b.id != id);
        self.save_bookmarks();
        self.push_ui_command(UiCommand::SyncChrome);
    }

    pub fn save_bookmarks(&self) {
        let list = self.bookmarks.read().clone();
        save_json(&bookmarks_path(), &list);
    }

    pub fn add_bookmark_silent(&self, title: String, url: String) {
        let clean_title = if title.trim().is_empty() {
            url.clone()
        } else {
            title.trim().to_string()
        };
        let norm = normalize_url(&url);
        let mut list = self.bookmarks.write();
        if list.iter().any(|b| normalize_url(&b.url) == norm) {
            return;
        }
        list.push(Bookmark {
            id: gen_id(),
            title: clean_title,
            url,
            created_at: Utc::now(),
        });
    }

    // --- Pinned Sites (Home Page Quick Dial) ---
    pub fn list_pinned(&self) -> Vec<PinnedSite> {
        self.pinned_sites.read().clone()
    }

    pub fn add_pinned(&self, title: String, url: String) -> PinnedSite {
        let resolved = if url.contains("://") {
            url.trim().to_string()
        } else {
            format!("https://{}", url.trim())
        };
        let clean_title = if title.trim().is_empty() {
            url::Url::parse(&resolved)
                .ok()
                .and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string()))
                .unwrap_or_else(|| resolved.clone())
        } else {
            title.trim().to_string()
        };
        let norm = normalize_url(&resolved);
        let mut list = self.pinned_sites.write();
        if let Some(existing) = list.iter_mut().find(|p| normalize_url(&p.url) == norm) {
            existing.title = clean_title;
            let ret = existing.clone();
            drop(list);
            self.save_pinned();
            return ret;
        }
        let item = PinnedSite {
            id: gen_id(),
            title: clean_title,
            url: resolved,
        };
        list.push(item.clone());
        drop(list);
        self.save_pinned();
        item
    }

    pub fn remove_pinned(&self, id: &str) {
        self.pinned_sites.write().retain(|p| p.id != id);
        self.save_pinned();
    }

    pub fn save_pinned(&self) {
        let list = self.pinned_sites.read().clone();
        save_json(&pinned_path(), &list);
    }

    // --- History ---
    pub fn record_history(&self, title: String, url: String) {
        if self.is_incognito
            || url.is_empty()
            || url.starts_with("crimson://")
            || url.starts_with("about:")
            || url.starts_with("data:")
        {
            return;
        }
        let clean_title = if title.trim().is_empty() {
            url.clone()
        } else {
            title.trim().to_string()
        };
        let mut list = self.history.write();
        // Avoid immediate duplicate back-to-back entry
        if let Some(first) = list.first_mut() {
            if first.url == url {
                first.title = clean_title;
                first.visited_at = Utc::now();
                drop(list);
                self.save_history();
                return;
            }
        }
        list.insert(
            0,
            HistoryEntry {
                id: gen_id(),
                title: clean_title,
                url,
                visited_at: Utc::now(),
            },
        );
        if list.len() > 2000 {
            list.truncate(2000);
        }
        drop(list);
        self.save_history();
    }

    pub fn list_history(&self) -> Vec<HistoryEntry> {
        self.history.read().clone()
    }

    pub fn remove_history_item(&self, id: &str) {
        self.history.write().retain(|h| h.id != id);
        self.save_history();
    }

    pub fn clear_history(&self) {
        self.history.write().clear();
        self.save_history();
    }

    pub fn save_history(&self) {
        let list = self.history.read().clone();
        save_json(&history_path(), &list);
    }

    pub fn merge_imported_history(&self, entries: Vec<(String, String, DateTime<Utc>)>) -> usize {
        if self.is_incognito || entries.is_empty() {
            return 0;
        }
        let mut list = self.history.write();
        let mut existing: std::collections::HashSet<String> =
            list.iter().map(|h| normalize_url(&h.url)).collect();
        let mut added = 0usize;
        for (title, url, visited_at) in entries {
            if url.is_empty() || !url.starts_with("http") {
                continue;
            }
            let norm = normalize_url(&url);
            if existing.insert(norm) {
                let clean_title = if title.trim().is_empty() {
                    url.clone()
                } else {
                    title.trim().to_string()
                };
                list.push(HistoryEntry {
                    id: gen_id(),
                    title: clean_title,
                    url,
                    visited_at,
                });
                added += 1;
            }
        }
        list.sort_by(|a, b| b.visited_at.cmp(&a.visited_at));
        if list.len() > 2500 {
            list.truncate(2500);
        }
        drop(list);
        if added > 0 {
            self.save_history();
        }
        added
    }

    // --- Downloads ---
    pub fn upsert_download(&self, record: DownloadRecord) {
        let mut list = self.downloads.write();
        if let Some(existing) = list.iter_mut().find(|d| d.id == record.id) {
            *existing = record;
        } else {
            list.insert(0, record);
            if list.len() > 300 {
                list.truncate(300);
            }
        }
        drop(list);
        self.save_downloads();
        self.push_ui_command(UiCommand::SyncChrome);
    }

    pub fn list_downloads(&self) -> Vec<DownloadRecord> {
        self.downloads.read().clone()
    }

    pub fn active_downloads_count(&self) -> usize {
        self.downloads
            .read()
            .iter()
            .filter(|d| d.state == DownloadState::InProgress)
            .count()
    }

    pub fn clear_downloads(&self) {
        self.downloads
            .write()
            .retain(|d| d.state == DownloadState::InProgress);
        self.save_downloads();
        self.push_ui_command(UiCommand::SyncChrome);
    }

    pub fn save_downloads(&self) {
        if self.is_incognito {
            return;
        }
        let list = self.downloads.read().clone();
        save_json(&downloads_path(), &list);
    }

    // --- Closed Tabs & Session ---
    pub fn push_closed_tab(&self, url: String) {
        if url.is_empty() || url == URL_NEWTAB {
            return;
        }
        let mut stack = self.closed_tabs.write();
        stack.push(url);
        if stack.len() > 50 {
            stack.remove(0);
        }
    }

    pub fn pop_closed_tab(&self) -> Option<String> {
        self.closed_tabs.write().pop()
    }

    pub fn save_session(&self, urls: Vec<String>, active_index: usize) {
        if self.is_incognito {
            return;
        }
        let session = SavedSession { urls, active_index };
        save_json(&session_path(), &session);
    }

    pub fn load_session(&self) -> Option<SavedSession> {
        let s = load_json::<SavedSession>(&session_path())?;
        if s.urls.is_empty() {
            None
        } else {
            Some(s)
        }
    }
}

fn normalize_url(u: &str) -> String {
    u.trim().trim_end_matches('/').to_lowercase()
}

fn gen_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let ts = Utc::now().timestamp_millis();
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{ts:x}-{seq:x}")
}

fn settings_path() -> PathBuf {
    data_dir().join("settings.json")
}
fn bookmarks_path() -> PathBuf {
    data_dir().join("bookmarks.json")
}
fn pinned_path() -> PathBuf {
    data_dir().join("pinned_sites.json")
}
fn history_path() -> PathBuf {
    data_dir().join("history.json")
}
fn downloads_path() -> PathBuf {
    data_dir().join("downloads.json")
}
fn session_path() -> PathBuf {
    data_dir().join("session.json")
}

fn load_json<T: for<'de> Deserialize<'de>>(path: &PathBuf) -> Option<T> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()
}

fn save_json<T: Serialize>(path: &PathBuf, data: &T) {
    if let Ok(json) = serde_json::to_string_pretty(data) {
        let _ = std::fs::write(path, json);
    }
}
