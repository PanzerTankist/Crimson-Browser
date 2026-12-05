use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use url::Url;

pub const APP_NAME: &str = "Crimson Browser";
pub const APP_VERSION: &str = "3.0.0";
pub const CHROMIUM_VERSION: &str = "158";

pub const URL_NEWTAB: &str = "crimson://newtab";
pub const URL_WELCOME: &str = "crimson://welcome";
pub const URL_BOOKMARKS: &str = "crimson://bookmarks";
pub const URL_HISTORY: &str = "crimson://history";
pub const URL_DOWNLOADS: &str = "crimson://downloads";
pub const URL_SETTINGS: &str = "crimson://settings";
pub const URL_EXTENSIONS: &str = "crimson://extensions";
#[allow(dead_code)]
pub const URL_PASSWORDS: &str = "crimson://passwords";
#[allow(dead_code)]
pub const URL_IMPORT: &str = "crimson://import";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SearchEngine {
    Google,
    DuckDuckGo,
    Yandex,
    Bing,
    Brave,
}

impl Default for SearchEngine {
    fn default() -> Self {
        Self::Google
    }
}

impl SearchEngine {
    pub fn from_str(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "duckduckgo" | "ddg" => Self::DuckDuckGo,
            "yandex" => Self::Yandex,
            "bing" => Self::Bing,
            "brave" => Self::Brave,
            _ => Self::Google,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Yandex => "Яндекс",
            Self::Bing => "Bing",
            Self::Brave => "Brave",
        }
    }

    pub fn search_url(&self, query: &str) -> String {
        let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
        match self {
            Self::Google => format!("https://www.google.com/search?q={encoded}"),
            Self::DuckDuckGo => format!("https://duckduckgo.com/?q={encoded}"),
            Self::Yandex => format!("https://yandex.ru/search/?text={encoded}"),
            Self::Bing => format!("https://www.bing.com/search?q={encoded}"),
            Self::Brave => format!("https://search.brave.com/search?q={encoded}"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BrowserSettings {
    pub language: String,
    pub window_controls_style: String,
    pub homepage: String,
    pub search_engine: SearchEngine,
    pub adblock_enabled: bool,
    pub show_bookmarks_bar: bool,
    pub restore_session: bool,
    pub download_dir: String,
    pub custom_blocked_domains: Vec<String>,
    pub adblock_whitelisted_hosts: Vec<String>,
    pub hidden_toolbar_buttons: Vec<String>,
    pub do_not_track: bool,
    pub onboarding_completed: bool,
}

impl Default for BrowserSettings {
    fn default() -> Self {
        let download_dir = directories::UserDirs::new()
            .and_then(|u| u.download_dir().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| data_dir().join("Downloads"))
            .to_string_lossy()
            .into_owned();

        Self {
            language: "ru".to_string(),
            window_controls_style: "windows".to_string(),
            homepage: URL_NEWTAB.to_string(),
            search_engine: SearchEngine::Google,
            adblock_enabled: true,
            show_bookmarks_bar: false,
            restore_session: false,
            download_dir,
            custom_blocked_domains: Vec::new(),
            adblock_whitelisted_hosts: Vec::new(),
            hidden_toolbar_buttons: Vec::new(),
            do_not_track: true,
            onboarding_completed: false,
        }
    }
}

impl BrowserSettings {
    pub fn is_english(&self) -> bool {
        self.language.eq_ignore_ascii_case("en")
    }

    pub fn is_macos_controls(&self) -> bool {
        self.window_controls_style.eq_ignore_ascii_case("macos")
    }

    pub fn is_toolbar_button_visible(&self, key: &str) -> bool {
        !self
            .hidden_toolbar_buttons
            .iter()
            .any(|k| k.eq_ignore_ascii_case(key))
    }
}

pub fn data_dir() -> PathBuf {
    let dir = ProjectDirs::from("org", "CrimsonBrowser", "CrimsonBrowser")
        .map(|p| p.data_local_dir().to_path_buf())
        .unwrap_or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("crimson_data")))
                .unwrap_or_else(|| PathBuf::from("crimson_data"))
        });
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn cef_cache_dir() -> PathBuf {
    let dir = data_dir().join("chromium_profile");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Resolves user omnibox input into a valid URL or search engine query URL.
pub fn resolve_omnibox_input(raw: &str, engine: &SearchEngine) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return URL_NEWTAB.to_string();
    }

    // Internal crimson://, crimson-ext://, chrome://, chrome-extension://, or standard web URLs
    let lower = trimmed.to_lowercase();
    if lower.starts_with("crimson://")
        || lower.starts_with("crimson-ext://")
        || lower.starts_with("chrome://")
        || lower.starts_with("chrome-extension://")
        || lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("file://")
        || lower.starts_with("data:")
        || lower.starts_with("about:")
        || lower.starts_with("view-source:")
        || lower.starts_with("javascript:")
    {
        return trimmed.to_string();
    }

    // Check if it looks like a hostname, IP, or localhost[:port][/path] without spaces
    if !trimmed.contains(' ') {
        if lower == "localhost"
            || lower.starts_with("localhost:")
            || lower.starts_with("localhost/")
            || lower.starts_with("127.0.0.1")
            || lower.starts_with("[::1]")
        {
            return format!("http://{trimmed}");
        }

        // Check for domain.tld pattern (e.g. github.com, rust-lang.org/learn)
        let candidate = format!("https://{trimmed}");
        if let Ok(parsed) = Url::parse(&candidate) {
            if let Some(host) = parsed.host_str() {
                if host.contains('.') && !host.starts_with('.') && !host.ends_with('.') {
                    let tld = host.rsplit('.').next().unwrap_or("");
                    if tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphanumeric()) {
                        return candidate;
                    }
                }
            }
        }
    }

    engine.search_url(trimmed)
}

/// Returns a display-friendly title for internal crimson:// pages.
pub fn internal_page_title(url: &str, en: bool) -> Option<&'static str> {
    let lower = url.to_lowercase();
    if lower.starts_with("crimson://welcome") {
        Some(if en { "Welcome — Crimson" } else { "Добро пожаловать — Crimson" })
    } else if lower.starts_with("crimson://newtab") {
        Some(if en { "New Tab — Crimson" } else { "Новая вкладка — Crimson" })
    } else if lower.starts_with("crimson://bookmarks") {
        Some(if en { "Bookmarks — Crimson" } else { "Закладки — Crimson" })
    } else if lower.starts_with("crimson://history") {
        Some(if en { "History — Crimson" } else { "История — Crimson" })
    } else if lower.starts_with("crimson://downloads") {
        Some(if en { "Downloads — Crimson" } else { "Загрузки — Crimson" })
    } else if lower.starts_with("crimson://extensions") {
        Some(if en { "Extensions — Crimson" } else { "Расширения — Crimson" })
    } else if lower.starts_with("crimson://passwords") {
        Some(if en { "Passwords — Crimson" } else { "Пароли — Crimson" })
    } else if lower.starts_with("crimson://import") {
        Some(if en { "Import Data — Crimson" } else { "Импорт данных — Crimson" })
    } else if lower.starts_with("crimson://settings") {
        Some(if en { "Settings — Crimson" } else { "Настройки — Crimson" })
    } else {
        None
    }
}
