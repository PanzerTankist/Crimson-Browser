use crate::passwords::dpapi_unprotect;
use crate::storage::{BrowserStore, UiCommand};
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use chrono::{DateTime, TimeZone, Utc};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedProfile {
    pub id: String,
    pub browser: String,
    pub browser_kind: String,
    pub engine: String, // "chromium" | "firefox"
    pub profile_name: String,
    pub profile_dir: String,
    pub user_data_dir: String,
    pub has_bookmarks: bool,
    pub has_history: bool,
    pub has_passwords: bool,
    pub has_cookies: bool,
    pub has_extensions: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportOptions {
    pub bookmarks: bool,
    pub history: bool,
    pub passwords: bool,
    pub cookies: bool,
    pub extensions: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            bookmarks: true,
            history: true,
            passwords: true,
            cookies: true,
            extensions: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedCookie {
    pub url: String,
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub httponly: bool,
    pub expires_unix: Option<i64>,
    pub same_site: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ImportReport {
    pub ok: bool,
    pub browser: String,
    pub profile: String,
    pub bookmarks_imported: usize,
    pub history_imported: usize,
    pub passwords_imported: usize,
    pub passwords_skipped_protected: usize,
    pub cookies_imported: usize,
    pub cookies_skipped_protected: usize,
    pub cookies_db_locked: bool,
    pub extensions_imported: usize,
    pub warnings: Vec<String>,
}

/// Scans standard Windows user data directories for installed browsers and their profiles.
pub fn detect_browsers() -> Vec<DetectedProfile> {
    let local_app = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let roaming_app = std::env::var("APPDATA").unwrap_or_default();
    let mut out = Vec::new();

    if !local_app.is_empty() {
        let local = PathBuf::from(&local_app);
        let chromium_roots: &[(&str, &str, PathBuf)] = &[
            ("Google Chrome", "chrome", local.join("Google\\Chrome\\User Data")),
            ("Microsoft Edge", "edge", local.join("Microsoft\\Edge\\User Data")),
            ("Yandex Browser", "yandex", local.join("Yandex\\YandexBrowser\\User Data")),
            ("Brave Browser", "brave", local.join("BraveSoftware\\Brave-Browser\\User Data")),
            ("Vivaldi", "vivaldi", local.join("Vivaldi\\User Data")),
            ("Chromium", "chromium", local.join("Chromium\\User Data")),
        ];
        for (label, kind, root) in chromium_roots {
            scan_chromium_profiles(label, kind, root, &mut out);
        }
    }

    if !roaming_app.is_empty() {
        let roaming = PathBuf::from(&roaming_app);
        let opera_roots: &[(&str, &str, PathBuf)] = &[
            ("Opera", "opera", roaming.join("Opera Software\\Opera Stable")),
            ("Opera GX", "operagx", roaming.join("Opera Software\\Opera GX Stable")),
        ];
        for (label, kind, root) in opera_roots {
            if root.exists() {
                push_chromium_profile(label, kind, "Default", root, root, &mut out);
            }
        }

        // Mozilla Firefox profiles
        let ff_profiles = roaming.join("Mozilla\\Firefox\\Profiles");
        if let Ok(rd) = std::fs::read_dir(&ff_profiles) {
            for entry in rd.flatten() {
                let p = entry.path();
                if !p.is_dir() {
                    continue;
                }
                let has_places = p.join("places.sqlite").exists();
                let has_cookies = p.join("cookies.sqlite").exists();
                if !has_places && !has_cookies {
                    continue;
                }
                let pname = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "default".to_string());
                out.push(DetectedProfile {
                    id: format!("firefox::{pname}"),
                    browser: "Mozilla Firefox".to_string(),
                    browser_kind: "firefox".to_string(),
                    engine: "firefox".to_string(),
                    profile_name: pname,
                    profile_dir: p.to_string_lossy().into_owned(),
                    user_data_dir: ff_profiles.to_string_lossy().into_owned(),
                    has_bookmarks: has_places,
                    has_history: has_places,
                    has_passwords: false,
                    has_cookies,
                    has_extensions: false,
                });
            }
        }
    }

    out
}

fn scan_chromium_profiles(label: &str, kind: &str, root: &Path, out: &mut Vec<DetectedProfile>) {
    if !root.exists() {
        return;
    }
    let default_dir = root.join("Default");
    if default_dir.is_dir() {
        push_chromium_profile(label, kind, "Default", &default_dir, root, out);
    }
    if let Ok(rd) = std::fs::read_dir(root) {
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if name.starts_with("Profile ") {
                push_chromium_profile(label, kind, &name, &p, root, out);
            }
        }
    }
}

fn push_chromium_profile(
    label: &str,
    kind: &str,
    profile_name: &str,
    profile_dir: &Path,
    user_data_dir: &Path,
    out: &mut Vec<DetectedProfile>,
) {
    let has_bookmarks = profile_dir.join("Bookmarks").exists();
    let has_history = profile_dir.join("History").exists();
    let has_passwords = profile_dir.join("Login Data").exists()
        || profile_dir.join("Login Data For Account").exists();
    let has_cookies = profile_dir.join("Network\\Cookies").exists() || profile_dir.join("Cookies").exists();
    let has_extensions = profile_dir.join("Extensions").is_dir();

    if !has_bookmarks && !has_history && !has_passwords && !has_cookies && !has_extensions {
        return;
    }

    let display_name = read_chromium_profile_display_name(user_data_dir, profile_name)
        .map(|friendly| {
            if friendly.eq_ignore_ascii_case(profile_name) {
                profile_name.to_string()
            } else {
                format!("{friendly} ({profile_name})")
            }
        })
        .unwrap_or_else(|| profile_name.to_string());

    out.push(DetectedProfile {
        id: format!("{kind}::{profile_name}"),
        browser: label.to_string(),
        browser_kind: kind.to_string(),
        engine: "chromium".to_string(),
        profile_name: display_name,
        profile_dir: profile_dir.to_string_lossy().into_owned(),
        user_data_dir: user_data_dir.to_string_lossy().into_owned(),
        has_bookmarks,
        has_history,
        has_passwords,
        has_cookies,
        has_extensions,
    });
}

fn read_chromium_profile_display_name(user_data_dir: &Path, dir_name: &str) -> Option<String> {
    let raw = std::fs::read_to_string(user_data_dir.join("Local State")).ok()?;
    let json: serde_json::Value = serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()?;
    let name = json
        .get("profile")?
        .get("info_cache")?
        .get(dir_name)?
        .get("name")?
        .as_str()?
        .trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// Runs a full import from the selected detected browser profile into Crimson Browser.
pub fn run_import(
    profile_id: &str,
    opts: &ImportOptions,
    store: &Arc<BrowserStore>,
) -> ImportReport {
    let profiles = detect_browsers();
    let Some(profile) = profiles.into_iter().find(|p| p.id == profile_id) else {
        return ImportReport {
            ok: false,
            warnings: vec!["Selected browser profile was not found.".to_string()],
            ..Default::default()
        };
    };

    let mut report = ImportReport {
        ok: true,
        browser: profile.browser.clone(),
        profile: profile.profile_name.clone(),
        ..Default::default()
    };

    let profile_dir = PathBuf::from(&profile.profile_dir);
    let user_data_dir = PathBuf::from(&profile.user_data_dir);

    if profile.engine == "firefox" {
        if opts.bookmarks || opts.history {
            import_firefox_places(&profile_dir, opts.bookmarks, opts.history, store, &mut report);
        }
        if opts.cookies {
            let cookies = read_firefox_cookies(&profile_dir, &mut report);
            if !cookies.is_empty() {
                report.cookies_imported = cookies.len();
                store.push_ui_command(UiCommand::InjectCookies(cookies));
            }
        }
        return report;
    }

    // Chromium-based browser
    if opts.bookmarks {
        import_chromium_bookmarks(&profile_dir, store, &mut report);
    }
    if opts.history {
        import_chromium_history(&profile_dir, store, &mut report);
    }

    let master_key = if opts.passwords || opts.cookies {
        read_chromium_master_key(&user_data_dir)
    } else {
        None
    };

    if opts.passwords {
        import_chromium_passwords(
            &profile_dir,
            &profile.browser,
            master_key.as_deref(),
            store,
            &mut report,
        );
    }
    if opts.cookies {
        let cookies = read_chromium_cookies(&profile_dir, master_key.as_deref(), &mut report);
        if !cookies.is_empty() {
            report.cookies_imported = cookies.len();
            store.push_ui_command(UiCommand::InjectCookies(cookies));
        }
    }
    if opts.extensions {
        let ext_dir = profile_dir.join("Extensions");
        if ext_dir.is_dir() {
            let imported = store.extensions.import_from_chromium_dir(&ext_dir);
            report.extensions_imported = imported;
            if imported > 0 {
                store.push_ui_command(UiCommand::SyncChrome);
            }
        }
    }

    report
}

// ---------------------------------------------------------------------------
// Chromium Bookmarks
// ---------------------------------------------------------------------------

fn import_chromium_bookmarks(
    profile_dir: &Path,
    store: &Arc<BrowserStore>,
    report: &mut ImportReport,
) {
    let path = profile_dir.join("Bookmarks");
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return;
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(raw.trim_start_matches('\u{feff}')) else {
        return;
    };
    let mut items: Vec<(String, String)> = Vec::new();
    if let Some(roots) = json.get("roots").and_then(|v| v.as_object()) {
        for (_k, node) in roots {
            collect_chromium_bookmark_node(node, &mut items);
        }
    }
    let mut count = 0usize;
    let mut seen: HashSet<String> = store
        .list_bookmarks()
        .into_iter()
        .map(|b| b.url.trim_end_matches('/').to_lowercase())
        .collect();
    for (title, url) in items {
        if !url.starts_with("http://") && !url.starts_with("https://") {
            continue;
        }
        let norm = url.trim_end_matches('/').to_lowercase();
        if seen.insert(norm) {
            store.add_bookmark_silent(title, url);
            count += 1;
        }
    }
    if count > 0 {
        store.save_bookmarks();
        store.push_ui_command(UiCommand::SyncChrome);
    }
    report.bookmarks_imported = count;
}

fn collect_chromium_bookmark_node(node: &serde_json::Value, out: &mut Vec<(String, String)>) {
    let kind = node.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if kind == "url" {
        let name = node.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let url = node.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if !url.is_empty() {
            out.push((name, url));
        }
    }
    if let Some(children) = node.get("children").and_then(|v| v.as_array()) {
        for ch in children {
            collect_chromium_bookmark_node(ch, out);
        }
    }
}

// ---------------------------------------------------------------------------
// Chromium History
// ---------------------------------------------------------------------------

fn import_chromium_history(
    profile_dir: &Path,
    store: &Arc<BrowserStore>,
    report: &mut ImportReport,
) {
    let src = profile_dir.join("History");
    let Some(tmp) = copy_sqlite_to_temp(&src) else {
        return;
    };
    if let Ok(conn) = Connection::open_with_flags(&tmp.db_path, OpenFlags::SQLITE_OPEN_READ_ONLY) {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT url, title, last_visit_time FROM urls WHERE url LIKE 'http%' ORDER BY last_visit_time DESC LIMIT 1000",
        ) {
            let rows = stmt.query_map([], |row| {
                let url: String = row.get(0)?;
                let title: String = row.get(1).unwrap_or_default();
                let webkit_us: i64 = row.get(2).unwrap_or(0);
                Ok((url, title, webkit_us))
            });
            if let Ok(iter) = rows {
                let mut entries = Vec::new();
                for item in iter.flatten() {
                    let dt = webkit_micros_to_utc(item.2);
                    entries.push((item.1, item.0, dt));
                }
                report.history_imported = store.merge_imported_history(entries);
            }
        }
    }
    tmp.cleanup();
}

// ---------------------------------------------------------------------------
// Chromium Master Key & Decryption (DPAPI + AES-256-GCM)
// ---------------------------------------------------------------------------

fn read_chromium_master_key(user_data_dir: &Path) -> Option<Vec<u8>> {
    let local_state = user_data_dir.join("Local State");
    let raw = std::fs::read_to_string(&local_state).ok()?;
    let json: serde_json::Value = serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()?;
    let enc_b64 = json.get("os_crypt")?.get("encrypted_key")?.as_str()?;
    let mut decoded = base64::engine::general_purpose::STANDARD.decode(enc_b64).ok()?;
    if decoded.starts_with(b"DPAPI") {
        decoded.drain(0..5);
    }
    dpapi_unprotect(&decoded)
}

enum DecryptResult {
    Plain(Vec<u8>),
    AppBoundProtected,
    Failed,
}

fn decrypt_chromium_secret(blob: &[u8], master_key: Option<&[u8]>) -> DecryptResult {
    if blob.is_empty() {
        return DecryptResult::Plain(Vec::new());
    }
    if blob.starts_with(b"v20") {
        // Windows App-Bound Encryption (Chrome 127+ / Edge 130+) is bound to the originating browser binary by Windows OS.
        return DecryptResult::AppBoundProtected;
    }
    if (blob.starts_with(b"v10") || blob.starts_with(b"v11")) && blob.len() > 15 {
        let Some(key) = master_key else {
            return DecryptResult::Failed;
        };
        let Ok(cipher) = Aes256Gcm::new_from_slice(key) else {
            return DecryptResult::Failed;
        };
        let nonce = Nonce::from_slice(&blob[3..15]);
        return match cipher.decrypt(nonce, &blob[15..]) {
            Ok(plain) => DecryptResult::Plain(plain),
            Err(_) => DecryptResult::Failed,
        };
    }
    // Legacy DPAPI blob
    match dpapi_unprotect(blob) {
        Some(plain) => DecryptResult::Plain(plain),
        None => DecryptResult::Failed,
    }
}

// ---------------------------------------------------------------------------
// Chromium Passwords (Login Data)
// ---------------------------------------------------------------------------

fn import_chromium_passwords(
    profile_dir: &Path,
    browser_label: &str,
    master_key: Option<&[u8]>,
    store: &Arc<BrowserStore>,
    report: &mut ImportReport,
) {
    let db_names = ["Login Data", "Login Data For Account"];
    for db_name in db_names {
        let src = profile_dir.join(db_name);
        if !src.exists() {
            continue;
        }
        let Some(tmp) = copy_sqlite_to_temp(&src) else {
            report.warnings.push(format!(
                "Could not read {db_name} from {browser_label} (file may be locked)."
            ));
            continue;
        };

        if let Ok(conn) = Connection::open_with_flags(&tmp.db_path, OpenFlags::SQLITE_OPEN_READ_ONLY) {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT origin_url, action_url, username_value, password_value FROM logins",
            ) {
                let rows = stmt.query_map([], |row| {
                    let origin: String = row.get(0).unwrap_or_default();
                    let action: String = row.get(1).unwrap_or_default();
                    let username: String = row.get(2).unwrap_or_default();
                    let pw_blob: Vec<u8> = row.get(3).unwrap_or_default();
                    Ok((origin, action, username, pw_blob))
                });
                if let Ok(iter) = rows {
                    for (origin, action, username, pw_blob) in iter.flatten() {
                        let target_url = if !origin.is_empty() { origin } else { action };
                        if target_url.is_empty() || pw_blob.is_empty() {
                            continue;
                        }
                        match decrypt_chromium_secret(&pw_blob, master_key) {
                            DecryptResult::Plain(bytes) => {
                                if let Ok(pw_str) = String::from_utf8(bytes) {
                                    if !pw_str.is_empty()
                                        && store
                                            .passwords
                                            .upsert(target_url, username, pw_str, browser_label.to_string())
                                            .is_some()
                                    {
                                        report.passwords_imported += 1;
                                    }
                                }
                            }
                            DecryptResult::AppBoundProtected => {
                                report.passwords_skipped_protected += 1;
                            }
                            DecryptResult::Failed => {}
                        }
                    }
                }
            }
        }
        tmp.cleanup();
    }
    if report.passwords_skipped_protected > 0 {
        report.warnings.push(format!(
            "{} passwords in {browser_label} use Windows App-Bound Encryption (v20) and are restricted by Windows to {browser_label}.",
            report.passwords_skipped_protected
        ));
    }
}

// ---------------------------------------------------------------------------
// Chromium Cookies (Network/Cookies or Cookies)
// ---------------------------------------------------------------------------

fn read_chromium_cookies(
    profile_dir: &Path,
    master_key: Option<&[u8]>,
    report: &mut ImportReport,
) -> Vec<ImportedCookie> {
    let primary = profile_dir.join("Network\\Cookies");
    let fallback = profile_dir.join("Cookies");
    let src = if primary.exists() { primary } else { fallback };
    if !src.exists() {
        return Vec::new();
    }
    let Some(tmp) = copy_sqlite_to_temp(&src) else {
        report.cookies_db_locked = true;
        report.warnings.push(format!(
            "Close {} before importing Cookies (its cookie database is currently locked by the running browser).",
            report.browser
        ));
        return Vec::new();
    };

    let mut out = Vec::new();
    if let Ok(conn) = Connection::open_with_flags(&tmp.db_path, OpenFlags::SQLITE_OPEN_READ_ONLY) {
        let db_version: i64 = conn
            .query_row("SELECT value FROM meta WHERE key = 'version'", [], |r| {
                let s: String = r.get(0)?;
                Ok(s.parse::<i64>().unwrap_or(0))
            })
            .unwrap_or(0);

        if let Ok(mut stmt) = conn.prepare(
            "SELECT host_key, name, value, encrypted_value, path, expires_utc, is_secure, is_httponly, samesite FROM cookies ORDER BY last_access_utc DESC LIMIT 4000",
        ) {
            let rows = stmt.query_map([], |row| {
                let host: String = row.get(0).unwrap_or_default();
                let name: String = row.get(1).unwrap_or_default();
                let plain_val: String = row.get(2).unwrap_or_default();
                let enc_val: Vec<u8> = row.get(3).unwrap_or_default();
                let path: String = row.get(4).unwrap_or_else(|_| "/".to_string());
                let expires_utc: i64 = row.get(5).unwrap_or(0);
                let is_secure: i64 = row.get(6).unwrap_or(0);
                let is_httponly: i64 = row.get(7).unwrap_or(0);
                let samesite: i32 = row.get(8).unwrap_or(-1);
                Ok((host, name, plain_val, enc_val, path, expires_utc, is_secure, is_httponly, samesite))
            });

            if let Ok(iter) = rows {
                for (host, name, plain_val, enc_val, path, expires_utc, is_secure, is_httponly, samesite) in
                    iter.flatten()
                {
                    if host.is_empty() || name.is_empty() {
                        continue;
                    }
                    let final_val = if !plain_val.is_empty() {
                        plain_val
                    } else if !enc_val.is_empty() {
                        match decrypt_chromium_secret(&enc_val, master_key) {
                            DecryptResult::Plain(mut bytes) => {
                                // Chromium DB v24+ prepends a 32-byte SHA-256 host hash before the UTF-8 cookie value
                                if db_version >= 24 && bytes.len() >= 32 {
                                    if String::from_utf8(bytes[32..].to_vec()).is_ok() {
                                        bytes.drain(0..32);
                                    }
                                }
                                match String::from_utf8(bytes) {
                                    Ok(s) => s,
                                    Err(_) => continue,
                                }
                            }
                            DecryptResult::AppBoundProtected => {
                                report.cookies_skipped_protected += 1;
                                continue;
                            }
                            DecryptResult::Failed => continue,
                        }
                    } else {
                        String::new()
                    };

                    let clean_host = host.trim_start_matches('.');
                    let scheme = if is_secure != 0 { "https" } else { "http" };
                    let clean_path = if path.starts_with('/') { path } else { "/".to_string() };
                    let url = format!("{scheme}://{clean_host}{clean_path}");
                    let expires_unix = if expires_utc > 0 {
                        Some(webkit_micros_to_unix(expires_utc))
                    } else {
                        None
                    };
                    out.push(ImportedCookie {
                        url,
                        name,
                        value: final_val,
                        domain: host,
                        path: clean_path,
                        secure: is_secure != 0,
                        httponly: is_httponly != 0,
                        expires_unix,
                        same_site: samesite,
                    });
                }
            }
        }
    }
    tmp.cleanup();

    if report.cookies_skipped_protected > 0 {
        report.warnings.push(format!(
            "{} cookies in {} use Windows App-Bound Encryption (v20) and are restricted by Windows to that browser.",
            report.cookies_skipped_protected, report.browser
        ));
    }

    out
}

// ---------------------------------------------------------------------------
// Mozilla Firefox (places.sqlite + cookies.sqlite)
// ---------------------------------------------------------------------------

fn import_firefox_places(
    profile_dir: &Path,
    do_bookmarks: bool,
    do_history: bool,
    store: &Arc<BrowserStore>,
    report: &mut ImportReport,
) {
    let src = profile_dir.join("places.sqlite");
    let Some(tmp) = copy_sqlite_to_temp(&src) else {
        return;
    };

    if let Ok(conn) = Connection::open_with_flags(&tmp.db_path, OpenFlags::SQLITE_OPEN_READ_ONLY) {
        if do_bookmarks {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT COALESCE(b.title, p.title, p.url), p.url FROM moz_bookmarks b JOIN moz_places p ON b.fk = p.id WHERE b.type = 1 AND p.url LIKE 'http%'",
            ) {
                let mut seen: HashSet<String> = store
                    .list_bookmarks()
                    .into_iter()
                    .map(|b| b.url.trim_end_matches('/').to_lowercase())
                    .collect();
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((r.get::<_, String>(0).unwrap_or_default(), r.get::<_, String>(1).unwrap_or_default()))
                }) {
                    let mut count = 0usize;
                    for (title, url) in rows.flatten() {
                        let norm = url.trim_end_matches('/').to_lowercase();
                        if seen.insert(norm) {
                            store.add_bookmark_silent(title, url);
                            count += 1;
                        }
                    }
                    if count > 0 {
                        store.save_bookmarks();
                        store.push_ui_command(UiCommand::SyncChrome);
                    }
                    report.bookmarks_imported = count;
                }
            }
        }

        if do_history {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT url, COALESCE(title, url), COALESCE(last_visit_date, 0) FROM moz_places WHERE last_visit_date IS NOT NULL AND url LIKE 'http%' ORDER BY last_visit_date DESC LIMIT 1000",
            ) {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0).unwrap_or_default(),
                        r.get::<_, String>(1).unwrap_or_default(),
                        r.get::<_, i64>(2).unwrap_or(0),
                    ))
                }) {
                    let mut entries = Vec::new();
                    for (url, title, pr_us) in rows.flatten() {
                        let secs = pr_us / 1_000_000;
                        let dt = Utc.timestamp_opt(secs, 0).single().unwrap_or_else(Utc::now);
                        entries.push((title, url, dt));
                    }
                    report.history_imported = store.merge_imported_history(entries);
                }
            }
        }
    }

    tmp.cleanup();
}

fn read_firefox_cookies(profile_dir: &Path, report: &mut ImportReport) -> Vec<ImportedCookie> {
    let src = profile_dir.join("cookies.sqlite");
    if !src.exists() {
        return Vec::new();
    }
    let Some(tmp) = copy_sqlite_to_temp(&src) else {
        report.cookies_db_locked = true;
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Ok(conn) = Connection::open_with_flags(&tmp.db_path, OpenFlags::SQLITE_OPEN_READ_ONLY) {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT host, name, value, path, expiry, isSecure, isHttpOnly, COALESCE(sameSite, 0) FROM moz_cookies LIMIT 4000",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0).unwrap_or_default(),
                    r.get::<_, String>(1).unwrap_or_default(),
                    r.get::<_, String>(2).unwrap_or_default(),
                    r.get::<_, String>(3).unwrap_or_else(|_| "/".to_string()),
                    r.get::<_, i64>(4).unwrap_or(0),
                    r.get::<_, i64>(5).unwrap_or(0),
                    r.get::<_, i64>(6).unwrap_or(0),
                    r.get::<_, i32>(7).unwrap_or(0),
                ))
            }) {
                for (host, name, value, path, expiry, secure, httponly, same_site) in rows.flatten() {
                    if host.is_empty() || name.is_empty() {
                        continue;
                    }
                    let clean_host = host.trim_start_matches('.');
                    let scheme = if secure != 0 { "https" } else { "http" };
                    let clean_path = if path.starts_with('/') { path } else { "/".to_string() };
                    out.push(ImportedCookie {
                        url: format!("{scheme}://{clean_host}{clean_path}"),
                        name,
                        value,
                        domain: host,
                        path: clean_path,
                        secure: secure != 0,
                        httponly: httponly != 0,
                        expires_unix: if expiry > 0 { Some(expiry) } else { None },
                        same_site,
                    });
                }
            }
        }
    }
    tmp.cleanup();
    out
}

// ---------------------------------------------------------------------------
// Temp SQLite Copy Helper (handles open browser locks safely)
// ---------------------------------------------------------------------------

struct TempSqliteCopy {
    dir: PathBuf,
    db_path: PathBuf,
}

impl TempSqliteCopy {
    fn cleanup(self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn copy_sqlite_to_temp(src: &Path) -> Option<TempSqliteCopy> {
    if !src.exists() {
        return None;
    }
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let ts = Utc::now().timestamp_millis();
    let dir = std::env::temp_dir().join(format!("crimson_import_{ts}_{id}"));
    std::fs::create_dir_all(&dir).ok()?;
    let db_path = dir.join("data.sqlite");
    if std::fs::copy(src, &db_path).is_err() {
        let _ = std::fs::remove_dir_all(&dir);
        return None;
    }
    // Copy -wal and -shm sidecars if present so recent uncommitted transactions are visible
    let wal = PathBuf::from(format!("{}-wal", src.to_string_lossy()));
    let shm = PathBuf::from(format!("{}-shm", src.to_string_lossy()));
    if wal.exists() {
        let _ = std::fs::copy(&wal, dir.join("data.sqlite-wal"));
    }
    if shm.exists() {
        let _ = std::fs::copy(&shm, dir.join("data.sqlite-shm"));
    }
    Some(TempSqliteCopy { dir, db_path })
}

fn webkit_micros_to_unix(webkit_us: i64) -> i64 {
    const WEBKIT_EPOCH_OFFSET_SECS: i64 = 11_644_473_600;
    (webkit_us / 1_000_000) - WEBKIT_EPOCH_OFFSET_SECS
}

fn webkit_micros_to_utc(webkit_us: i64) -> DateTime<Utc> {
    if webkit_us <= 0 {
        return Utc::now();
    }
    let unix = webkit_micros_to_unix(webkit_us);
    Utc.timestamp_opt(unix, 0).single().unwrap_or_else(Utc::now)
}
