use crate::config::{
    resolve_omnibox_input, BrowserSettings, SearchEngine, APP_NAME, APP_VERSION, CHROMIUM_VERSION,
};
use crate::extensions::{pick_extension_archive_dialog, pick_extension_folder_dialog};
use crate::importer::{detect_browsers, run_import, ImportOptions};
use crate::storage::{BrowserStore, UiCommand};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use url::Url;

pub struct PageResponse {
    pub status_code: i32,
    pub mime_type: String,
    pub body: Vec<u8>,
}

impl PageResponse {
    fn html(content: String) -> Self {
        Self {
            status_code: 200,
            mime_type: "text/html".to_string(),
            body: content.into_bytes(),
        }
    }

    fn json(val: serde_json::Value) -> Self {
        Self {
            status_code: 200,
            mime_type: "application/json".to_string(),
            body: val.to_string().into_bytes(),
        }
    }

    fn not_found(msg: &str) -> Self {
        Self {
            status_code: 404,
            mime_type: "text/plain".to_string(),
            body: msg.as_bytes().to_vec(),
        }
    }
}

pub fn handle_crimson_request(
    url_str: &str,
    method: &str,
    post_body: &[u8],
    store: &Arc<BrowserStore>,
) -> PageResponse {
    if method.eq_ignore_ascii_case("OPTIONS") {
        return PageResponse {
            status_code: 200,
            mime_type: "text/plain".to_string(),
            body: Vec::new(),
        };
    }
    let Ok(parsed) = Url::parse(url_str) else {
        return PageResponse::not_found("Invalid crimson:// URL");
    };

    let host = parsed.host_str().unwrap_or("newtab").to_lowercase();
    let path = parsed.path().trim_matches('/').to_lowercase();
    let query: HashMap<String, String> = parsed
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();

    if host == "logo.png" || path == "logo.png" {
        return PageResponse {
            status_code: 200,
            mime_type: "image/png".to_string(),
            body: include_bytes!("../assets/crimson_logo.png").to_vec(),
        };
    }

    if host == "api" {
        return handle_api(&path, &query, post_body, store);
    }

    let en = store.get_settings().is_english();
    match host.as_str() {
        "welcome" => PageResponse::html(render_shell("welcome", if en { "Welcome" } else { "Добро пожаловать" })),
        "newtab" | "" => PageResponse::html(render_shell("newtab", if en { "New Tab" } else { "Новая вкладка" })),
        "bookmarks" => PageResponse::html(render_shell("bookmarks", if en { "Bookmarks" } else { "Закладки" })),
        "history" => PageResponse::html(render_shell("history", if en { "History" } else { "История" })),
        "downloads" => PageResponse::html(render_shell("downloads", if en { "Downloads" } else { "Загрузки" })),
        "extensions" => PageResponse::html(render_shell("extensions", if en { "Extensions" } else { "Расширения" })),
        "passwords" => PageResponse::html(render_shell("passwords", if en { "Passwords" } else { "Пароли" })),
        "import" => PageResponse::html(render_shell("import", if en { "Import Data" } else { "Импорт данных" })),
        "settings" | "about" => PageResponse::html(render_shell("settings", if en { "Settings" } else { "Настройки" })),
        _ => PageResponse::html(render_shell("newtab", if en { "New Tab" } else { "Новая вкладка" })),
    }
}

fn handle_api(
    path: &str,
    query: &HashMap<String, String>,
    post_body: &[u8],
    store: &Arc<BrowserStore>,
) -> PageResponse {
    match path {
        "state" => {
            let settings = store.get_settings();
            let bookmarks = store.list_bookmarks();
            let pinned_sites = store.list_pinned();
            let history = store.list_history();
            let downloads = store.list_downloads();
            let extensions = store.extensions.list();
            let extensions_needs_restart = store.extensions.needs_restart();
            let passwords_count = store.passwords.count();
            PageResponse::json(json!({
                "is_incognito": store.is_incognito,
                "settings": settings,
                "bookmarks": bookmarks,
                "pinned_sites": pinned_sites,
                "history": history,
                "downloads": downloads,
                "extensions": extensions,
                "extensions_needs_restart": extensions_needs_restart,
                "stats": {
                    "blocked_count": store.adblocker.total_blocked(),
                    "rule_count": store.adblocker.rule_count(),
                    "extensions_count": extensions.iter().filter(|e| e.enabled).count(),
                    "passwords_count": passwords_count,
                    "app_name": APP_NAME,
                    "app_version": APP_VERSION,
                    "chromium_version": CHROMIUM_VERSION,
                }
            }))
        }
        "pinned/add" => {
            let mut title = query.get("title").cloned().unwrap_or_default();
            let mut url = query.get("url").cloned().unwrap_or_default();
            if !post_body.is_empty() {
                if let Ok(val) = serde_json::from_slice::<serde_json::Value>(post_body) {
                    if let Some(t) = val.get("title").and_then(|v| v.as_str()) {
                        title = t.to_string();
                    }
                    if let Some(u) = val.get("url").and_then(|v| v.as_str()) {
                        url = u.to_string();
                    }
                }
            }
            if url.trim().is_empty() {
                return PageResponse::json(json!({ "ok": false, "error": "empty url" }));
            }
            let item = store.add_pinned(title, url);
            PageResponse::json(json!({ "ok": true, "pinned": item }))
        }
        "pinned/delete" => {
            if let Some(id) = query.get("id") {
                store.remove_pinned(id);
            }
            PageResponse::json(json!({ "ok": true }))
        }
        "resolve" => {
            let q = query.get("q").map(|s| s.as_str()).unwrap_or("");
            let settings = store.get_settings();
            let target = resolve_omnibox_input(q, &settings.search_engine);
            PageResponse::json(json!({ "url": target }))
        }
        "bookmarks/add" => {
            let mut title = query.get("title").cloned().unwrap_or_default();
            let mut url = query.get("url").cloned().unwrap_or_default();
            if !post_body.is_empty() {
                if let Ok(val) = serde_json::from_slice::<serde_json::Value>(post_body) {
                    if let Some(t) = val.get("title").and_then(|v| v.as_str()) {
                        title = t.to_string();
                    }
                    if let Some(u) = val.get("url").and_then(|v| v.as_str()) {
                        url = u.to_string();
                    }
                }
            }
            if url.trim().is_empty() {
                return PageResponse::json(json!({ "ok": false, "error": "empty url" }));
            }
            let resolved = if url.contains("://") {
                url
            } else {
                format!("https://{url}")
            };
            let bm = store.add_bookmark(title, resolved);
            PageResponse::json(json!({ "ok": true, "bookmark": bm }))
        }
        "bookmarks/delete" => {
            if let Some(id) = query.get("id") {
                store.remove_bookmark(id);
            }
            PageResponse::json(json!({ "ok": true }))
        }
        "history/delete" => {
            if let Some(id) = query.get("id") {
                store.remove_history_item(id);
            }
            PageResponse::json(json!({ "ok": true }))
        }
        "history/clear" => {
            store.clear_history();
            PageResponse::json(json!({ "ok": true }))
        }
        "downloads/clear" => {
            store.clear_downloads();
            PageResponse::json(json!({ "ok": true }))
        }
        "downloads/open" => {
            if let Some(p) = query.get("path") {
                open_path_in_os(p);
            }
            PageResponse::json(json!({ "ok": true }))
        }
        "downloads/reveal" => {
            if let Some(p) = query.get("path") {
                reveal_in_explorer(p);
            }
            PageResponse::json(json!({ "ok": true }))
        }
        "open_tab" => {
            if let Some(u) = query.get("url") {
                store.push_ui_command(UiCommand::OpenTab(u.clone()));
            }
            PageResponse::json(json!({ "ok": true }))
        }
        "settings/save" => {
            let mut current = store.get_settings();
            if !post_body.is_empty() {
                if let Ok(val) = serde_json::from_slice::<serde_json::Value>(post_body) {
                    apply_settings_json(&mut current, &val);
                }
            } else {
                if let Some(v) = query.get("language") {
                    let lang = if v.eq_ignore_ascii_case("en") { "en" } else { "ru" };
                    current.language = lang.to_string();
                }
                if let Some(v) = query.get("window_controls_style") {
                    let st = if v.eq_ignore_ascii_case("macos") { "macos" } else { "windows" };
                    current.window_controls_style = st.to_string();
                }
                if let Some(v) = query.get("homepage") {
                    current.homepage = v.clone();
                }
                if let Some(v) = query.get("search_engine") {
                    current.search_engine = SearchEngine::from_str(v);
                }
                if let Some(v) = query.get("adblock_enabled") {
                    current.adblock_enabled = v == "true" || v == "1";
                }
                if let Some(v) = query.get("show_bookmarks_bar") {
                    current.show_bookmarks_bar = v == "true" || v == "1";
                }
                if let Some(v) = query.get("restore_session") {
                    current.restore_session = v == "true" || v == "1";
                }
                if let Some(v) = query.get("do_not_track") {
                    current.do_not_track = v == "true" || v == "1";
                }
                if let Some(v) = query.get("onboarding_completed") {
                    current.onboarding_completed = v == "true" || v == "1";
                }
            }
            store.update_settings(current.clone());
            PageResponse::json(json!({ "ok": true, "settings": current }))
        }

        // --- Restart Browser ---
        "restart" => {
            store.push_ui_command(UiCommand::RestartBrowser);
            PageResponse::json(json!({ "ok": true }))
        }
        "toolbar/toggle" => {
            if let Some(key) = query.get("key") {
                let visible = store.toggle_toolbar_button(key);
                return PageResponse::json(json!({ "ok": true, "visible": visible }));
            }
            PageResponse::json(json!({ "ok": false }))
        }
        "toolbar/reset" => {
            store.reset_toolbar_buttons();
            PageResponse::json(json!({ "ok": true }))
        }

        // --- Extensions API ---
        "extensions/list" => {
            PageResponse::json(json!({
                "ok": true,
                "extensions": store.extensions.list(),
                "needs_restart": store.extensions.needs_restart(),
            }))
        }
        "extensions/install_folder" => {
            let settings = store.get_settings();
            let en = settings.is_english();
            let lang = settings.language;
            let owner_hwnd = *store.main_hwnd.read();
            let folder = if let Some(p) = query.get("path").filter(|s| !s.trim().is_empty()) {
                Some(std::path::PathBuf::from(p))
            } else {
                pick_extension_folder_dialog(en, owner_hwnd)
            };
            let Some(dir) = folder else {
                return PageResponse::json(json!({ "ok": false, "canceled": true }));
            };
            match store
                .extensions
                .install_from_folder(&dir, None, "Unpacked", &lang)
            {
                Ok(ext) => {
                    store.push_ui_command(UiCommand::SyncChrome);
                    PageResponse::json(json!({ "ok": true, "extension": ext, "needs_restart": true }))
                }
                Err(err) => PageResponse::json(json!({ "ok": false, "error": err })),
            }
        }
        "extensions/install_archive" => {
            let settings = store.get_settings();
            let en = settings.is_english();
            let lang = settings.language;
            let owner_hwnd = *store.main_hwnd.read();
            let archive = if let Some(p) = query.get("path").filter(|s| !s.trim().is_empty()) {
                Some(std::path::PathBuf::from(p))
            } else {
                pick_extension_archive_dialog(en, owner_hwnd)
            };
            let Some(file_path) = archive else {
                return PageResponse::json(json!({ "ok": false, "canceled": true }));
            };
            match store
                .extensions
                .install_from_archive_file(&file_path, "CRX / ZIP", &lang)
            {
                Ok(ext) => {
                    store.push_ui_command(UiCommand::SyncChrome);
                    PageResponse::json(json!({ "ok": true, "extension": ext, "needs_restart": true }))
                }
                Err(err) => PageResponse::json(json!({ "ok": false, "error": err })),
            }
        }
        "extensions/install_webstore" => {
            let lang = store.get_settings().language;
            let mut input = query.get("input").cloned().unwrap_or_default();
            if !post_body.is_empty() {
                if let Ok(val) = serde_json::from_slice::<serde_json::Value>(post_body) {
                    if let Some(s) = val.get("input").and_then(|v| v.as_str()) {
                        input = s.to_string();
                    }
                }
            }
            match store.extensions.install_from_webstore(&input, &lang) {
                Ok(ext) => {
                    store.push_ui_command(UiCommand::SyncChrome);
                    PageResponse::json(json!({ "ok": true, "extension": ext, "needs_restart": true }))
                }
                Err(err) => PageResponse::json(json!({ "ok": false, "error": err })),
            }
        }
        "extensions/toggle" => {
            let id = query.get("id").map(|s| s.as_str()).unwrap_or("");
            let enabled = query
                .get("enabled")
                .map(|v| v == "true" || v == "1")
                .unwrap_or(true);
            let ok = store.extensions.set_enabled(id, enabled);
            store.push_ui_command(UiCommand::SyncChrome);
            PageResponse::json(json!({ "ok": ok }))
        }
        "extensions/remove" => {
            let id = query.get("id").map(|s| s.as_str()).unwrap_or("");
            let ok = store.extensions.remove(id);
            store.push_ui_command(UiCommand::SyncChrome);
            PageResponse::json(json!({ "ok": ok }))
        }
        "ext/storage" => {
            let id = query.get("id").map(|s| s.as_str()).unwrap_or("");
            if !post_body.is_empty() {
                if let Ok(val) = serde_json::from_slice::<serde_json::Value>(post_body) {
                    store.extensions.update_storage(id, &val);
                }
            }
            let raw = store.extensions.read_storage_json(id);
            let val: serde_json::Value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({}));
            PageResponse::json(val)
        }

        // --- Passwords API ---
        "passwords/list" => {
            PageResponse::json(json!({ "ok": true, "passwords": store.passwords.list() }))
        }
        "passwords/save" => {
            let mut url = query.get("url").cloned().unwrap_or_default();
            let mut username = query.get("username").cloned().unwrap_or_default();
            let mut password = query.get("password").cloned().unwrap_or_default();
            let mut source = query
                .get("source")
                .cloned()
                .unwrap_or_else(|| "Manual".to_string());
            if !post_body.is_empty() {
                if let Ok(val) = serde_json::from_slice::<serde_json::Value>(post_body) {
                    if let Some(s) = val.get("url").and_then(|v| v.as_str()) {
                        url = s.to_string();
                    }
                    if let Some(s) = val.get("username").and_then(|v| v.as_str()) {
                        username = s.to_string();
                    }
                    if let Some(s) = val.get("password").and_then(|v| v.as_str()) {
                        password = s.to_string();
                    }
                    if let Some(s) = val.get("source").and_then(|v| v.as_str()) {
                        source = s.to_string();
                    }
                }
            }
            if let Some(saved) = store.passwords.upsert(url, username, password, source) {
                PageResponse::json(json!({ "ok": true, "entry": saved }))
            } else {
                PageResponse::json(json!({ "ok": false, "error": "Invalid password entry" }))
            }
        }
        "passwords/delete" => {
            if let Some(id) = query.get("id") {
                store.passwords.delete(id);
            }
            PageResponse::json(json!({ "ok": true }))
        }
        "passwords/clear" => {
            store.passwords.clear();
            PageResponse::json(json!({ "ok": true }))
        }

        // --- Browser Data Importer API ---
        "import/detect" => {
            let browsers = detect_browsers();
            PageResponse::json(json!({ "ok": true, "browsers": browsers }))
        }
        "import/run" => {
            let mut profile_id = query.get("profile_id").cloned().unwrap_or_default();
            let mut opts = ImportOptions::default();
            if let Some(v) = query.get("bookmarks") { opts.bookmarks = v == "1" || v == "true"; }
            if let Some(v) = query.get("history") { opts.history = v == "1" || v == "true"; }
            if let Some(v) = query.get("passwords") { opts.passwords = v == "1" || v == "true"; }
            if let Some(v) = query.get("cookies") { opts.cookies = v == "1" || v == "true"; }
            if let Some(v) = query.get("extensions") { opts.extensions = v == "1" || v == "true"; }
            if !post_body.is_empty() {
                if let Ok(val) = serde_json::from_slice::<serde_json::Value>(post_body) {
                    if let Some(id) = val.get("profile_id").and_then(|v| v.as_str()) {
                        profile_id = id.to_string();
                    }
                    if let Some(b) = val.get("bookmarks").and_then(|v| v.as_bool()) {
                        opts.bookmarks = b;
                    }
                    if let Some(b) = val.get("history").and_then(|v| v.as_bool()) {
                        opts.history = b;
                    }
                    if let Some(b) = val.get("passwords").and_then(|v| v.as_bool()) {
                        opts.passwords = b;
                    }
                    if let Some(b) = val.get("cookies").and_then(|v| v.as_bool()) {
                        opts.cookies = b;
                    }
                    if let Some(b) = val.get("extensions").and_then(|v| v.as_bool()) {
                        opts.extensions = b;
                    }
                }
            }
            let report = run_import(&profile_id, &opts, store);
            PageResponse::json(json!(report))
        }

        _ => PageResponse::not_found("Unknown crimson://api endpoint"),
    }
}

fn apply_settings_json(current: &mut BrowserSettings, val: &serde_json::Value) {
    if let Some(v) = val.get("language").and_then(|x| x.as_str()) {
        current.language = if v.eq_ignore_ascii_case("en") {
            "en".to_string()
        } else {
            "ru".to_string()
        };
    }
    if let Some(v) = val.get("window_controls_style").and_then(|x| x.as_str()) {
        current.window_controls_style = if v.eq_ignore_ascii_case("macos") {
            "macos".to_string()
        } else {
            "windows".to_string()
        };
    }
    if let Some(v) = val.get("homepage").and_then(|x| x.as_str()) {
        current.homepage = if v.trim().is_empty() {
            "crimson://newtab".to_string()
        } else {
            v.trim().to_string()
        };
    }
    if let Some(v) = val.get("search_engine").and_then(|x| x.as_str()) {
        current.search_engine = SearchEngine::from_str(v);
    }
    if let Some(v) = val.get("adblock_enabled").and_then(|x| x.as_bool()) {
        current.adblock_enabled = v;
    }
    if let Some(v) = val.get("show_bookmarks_bar").and_then(|x| x.as_bool()) {
        current.show_bookmarks_bar = v;
    }
    if let Some(v) = val.get("restore_session").and_then(|x| x.as_bool()) {
        current.restore_session = v;
    }
    if let Some(v) = val.get("do_not_track").and_then(|x| x.as_bool()) {
        current.do_not_track = v;
    }
    if let Some(v) = val.get("onboarding_completed").and_then(|x| x.as_bool()) {
        current.onboarding_completed = v;
    }
    if let Some(v) = val.get("download_dir").and_then(|x| x.as_str()) {
        if !v.trim().is_empty() {
            current.download_dir = v.trim().to_string();
        }
    }
    if let Some(arr) = val.get("custom_blocked_domains").and_then(|x| x.as_array()) {
        current.custom_blocked_domains = arr
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .collect();
    }
}

fn open_path_in_os(path: &str) {
    if std::path::Path::new(path).exists() {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", path])
            .spawn();
    }
}

fn reveal_in_explorer(path: &str) {
    let _ = std::process::Command::new("explorer.exe")
        .arg(format!("/select,{path}"))
        .spawn();
}

pub fn render_error_page(failed_url: &str, error_code: i32, error_text: &str) -> String {
    let safe_url = html_escape(failed_url);
    let safe_err = html_escape(error_text);
    format!(
        r#"<!DOCTYPE html>
<html lang="ru">
<head>
<meta charset="utf-8">
<title>Ошибка загрузки — Crimson Browser</title>
<style>
  body {{
    margin: 0; min-height: 100vh; display: flex; align-items: center; justify-content: center;
    background: radial-gradient(circle at top, #241018 0%, #0d090c 70%);
    color: #f4ecf0; font-family: 'Segoe UI', system-ui, sans-serif;
  }}
  .card {{
    max-width: 540px; width: 90%; padding: 36px; border-radius: 18px;
    background: rgba(24, 17, 22, 0.92); border: 1px solid rgba(225, 29, 72, 0.35);
    box-shadow: 0 24px 64px rgba(0,0,0,0.6);
  }}
  .icon {{ font-size: 42px; margin-bottom: 12px; color: #f43f5e; }}
  h1 {{ margin: 0 0 10px; font-size: 22px; font-weight: 600; }}
  p {{ margin: 0 0 12px; color: #b9a7b0; line-height: 1.5; word-break: break-all; }}
  code {{
    display: inline-block; padding: 4px 10px; border-radius: 8px;
    background: rgba(225, 29, 72, 0.14); color: #fda4af; font-size: 13px; margin-bottom: 20px;
  }}
  .actions {{ display: flex; gap: 12px; margin-top: 8px; }}
  button {{
    cursor: pointer; border: none; border-radius: 10px; padding: 10px 18px;
    font-size: 14px; font-weight: 600; transition: 0.15s;
  }}
  .primary {{ background: #e11d48; color: #fff; }}
  .primary:hover {{ background: #f43f5e; }}
  .ghost {{ background: rgba(255,255,255,0.07); color: #f4ecf0; }}
  .ghost:hover {{ background: rgba(255,255,255,0.13); }}
</style>
</head>
<body>
  <div class="card">
    <div class="icon">⚠</div>
    <h1>Не удаётся открыть страницу</h1>
    <p>Страница <strong>{safe_url}</strong> временно недоступна или указан неверный адрес.</p>
    <code>{safe_err} ({error_code})</code>
    <div class="actions">
      <button class="primary" onclick="location.reload()">Повторить</button>
      <button class="ghost" onclick="location.href='crimson://newtab'">На главную</button>
    </div>
  </div>
</body>
</html>"#
    )
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn render_shell(page_id: &str, page_title: &str) -> String {
    let template = include_str!("internal_ui.html");
    template
        .replace("__PAGE_ID__", page_id)
        .replace("__PAGE_TITLE__", page_title)
}
