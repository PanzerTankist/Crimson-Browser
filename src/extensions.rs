use crate::config::{cef_cache_dir, data_dir};
use chrono::{DateTime, Utc};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::io::{Cursor, Read};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use url::Url;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContentScriptDef {
    pub matches: Vec<String>,
    #[serde(default)]
    pub exclude_matches: Vec<String>,
    #[serde(default)]
    pub js: Vec<String>,
    #[serde(default)]
    pub css: Vec<String>,
    #[serde(default = "default_run_at")]
    pub run_at: String,
    #[serde(default)]
    pub all_frames: bool,
}

fn default_run_at() -> String {
    "document_idle".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DnrBlockRule {
    pub url_filter: String,
    #[serde(default)]
    pub excluded_domains: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledExtension {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub manifest_version: u32,
    pub enabled: bool,
    pub dir: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub popup: Option<String>,
    #[serde(default)]
    pub options_page: Option<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub content_scripts: Vec<ContentScriptDef>,
    #[serde(default)]
    pub dnr_rules: Vec<DnrBlockRule>,
    #[serde(default)]
    pub source: String,
    pub installed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionSummary {
    pub id: String,
    pub chrome_id: Option<String>,
    pub name: String,
    pub version: String,
    pub description: String,
    pub manifest_version: u32,
    pub enabled: bool,
    pub native_loaded: bool,
    pub icon_url: Option<String>,
    pub popup_url: Option<String>,
    pub options_url: Option<String>,
    pub permissions: Vec<String>,
    pub content_script_count: usize,
    pub dnr_rule_count: usize,
    pub source: String,
}

impl InstalledExtension {
    pub fn to_summary(&self, native_loaded: bool, chrome_id: Option<String>) -> ExtensionSummary {
        let base_scheme = if native_loaded {
            if let Some(ref cid) = chrome_id {
                format!("chrome-extension://{cid}")
            } else {
                format!("crimson-ext://{}", self.id)
            }
        } else {
            format!("crimson-ext://{}", self.id)
        };
        ExtensionSummary {
            id: self.id.clone(),
            chrome_id,
            name: self.name.clone(),
            version: self.version.clone(),
            description: self.description.clone(),
            manifest_version: self.manifest_version,
            enabled: self.enabled,
            native_loaded,
            icon_url: self
                .icon
                .as_ref()
                .map(|p| format!("crimson-ext://{}/{}", self.id, p.trim_start_matches('/'))),
            popup_url: self
                .popup
                .as_ref()
                .map(|p| format!("{base_scheme}/{}", p.trim_start_matches('/'))),
            options_url: self
                .options_page
                .as_ref()
                .map(|p| format!("{base_scheme}/{}", p.trim_start_matches('/'))),
            permissions: self.permissions.clone(),
            content_script_count: self.content_scripts.len(),
            dnr_rule_count: self.dnr_rules.len(),
            source: self.source.clone(),
        }
    }
}

pub struct ExtensionManager {
    extensions: RwLock<Vec<InstalledExtension>>,
    native_loaded_ids: RwLock<HashSet<String>>,
}

impl ExtensionManager {
    pub fn load() -> Self {
        let _ = std::fs::create_dir_all(extensions_root_dir());
        let _ = std::fs::create_dir_all(ext_storage_dir());
        let list = std::fs::read_to_string(extensions_registry_path())
            .ok()
            .and_then(|s| {
                serde_json::from_str::<Vec<InstalledExtension>>(s.trim_start_matches('\u{feff}'))
                    .ok()
            })
            .unwrap_or_default()
            .into_iter()
            .filter(|e| Path::new(&e.dir).join("manifest.json").exists())
            .collect();
        Self {
            extensions: RwLock::new(list),
            native_loaded_ids: RwLock::new(HashSet::new()),
        }
    }

    /// Returns all enabled extension directories for Chromium's native `--load-extension` switch
    /// and marks them as natively loaded so content scripts are not double-injected.
    pub fn enabled_dirs_for_chromium(&self) -> Vec<String> {
        let guard = self.extensions.read();
        let mut native = self.native_loaded_ids.write();
        native.clear();
        let mut dirs = Vec::new();
        for ext in guard.iter() {
            if ext.enabled && Path::new(&ext.dir).join("manifest.json").is_file() {
                // Clean _metadata folder if present so Chromium --load-extension never warns/rejects
                let meta = Path::new(&ext.dir).join("_metadata");
                if meta.is_dir() {
                    let _ = std::fs::remove_dir_all(&meta);
                }
                dirs.push(ext.dir.clone());
                native.insert(ext.id.clone());
            }
        }
        dirs
    }

    /// True if extensions were installed, toggled, or removed since startup and a quick restart
    /// will activate/deactivate them inside Chromium's native extension engine.
    pub fn needs_restart(&self) -> bool {
        let guard = self.extensions.read();
        let native = self.native_loaded_ids.read();
        let current_enabled: HashSet<&str> = guard
            .iter()
            .filter(|e| e.enabled)
            .map(|e| e.id.as_str())
            .collect();
        if current_enabled.len() != native.len() {
            return true;
        }
        current_enabled.iter().any(|id| !native.contains(*id))
    }

    pub fn list(&self) -> Vec<ExtensionSummary> {
        let native = self.native_loaded_ids.read();
        let chrome_map = read_chromium_extension_id_map();
        self.extensions
            .read()
            .iter()
            .map(|e| {
                let is_native = native.contains(&e.id);
                let norm_dir = normalize_win_path(&e.dir);
                let cid = chrome_map.get(&norm_dir).cloned();
                e.to_summary(is_native, cid)
            })
            .collect()
    }

    pub fn enabled_count(&self) -> usize {
        self.extensions.read().iter().filter(|e| e.enabled).count()
    }

    pub fn get(&self, id: &str) -> Option<InstalledExtension> {
        self.extensions.read().iter().find(|e| e.id == id).cloned()
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> bool {
        let mut list = self.extensions.write();
        if let Some(ext) = list.iter_mut().find(|e| e.id == id) {
            ext.enabled = enabled;
            drop(list);
            self.save();
            return true;
        }
        false
    }

    pub fn remove(&self, id: &str) -> bool {
        let mut list = self.extensions.write();
        let dir_to_delete = list.iter().find(|e| e.id == id).map(|e| PathBuf::from(&e.dir));
        let before = list.len();
        list.retain(|e| e.id != id);
        let removed = list.len() != before;
        drop(list);
        if removed {
            self.save();
            if let Some(d) = dir_to_delete {
                if d.starts_with(extensions_root_dir()) {
                    let _ = std::fs::remove_dir_all(d);
                }
            }
            let _ = std::fs::remove_file(ext_storage_file(id));
        }
        removed
    }

    /// Installs an unpacked extension directory containing `manifest.json`.
    pub fn install_from_folder(
        &self,
        src_dir: &Path,
        preferred_id: Option<&str>,
        source: &str,
        lang: &str,
    ) -> Result<ExtensionSummary, String> {
        let actual_src = find_manifest_root(src_dir)
            .ok_or_else(|| "Selected folder does not contain a valid manifest.json".to_string())?;

        let raw_manifest = std::fs::read_to_string(actual_src.join("manifest.json"))
            .map_err(|e| format!("Failed to read manifest.json: {e}"))?;
        let manifest_json: serde_json::Value =
            serde_json::from_str(raw_manifest.trim_start_matches('\u{feff}'))
                .map_err(|e| format!("Invalid manifest.json: {e}"))?;

        let ext_id = preferred_id
            .map(sanitize_ext_id)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| derive_ext_id(&actual_src, &manifest_json));

        let dest_dir = extensions_root_dir().join(&ext_id);
        if dest_dir.exists() {
            let _ = std::fs::remove_dir_all(&dest_dir);
        }
        copy_dir_recursive(&actual_src, &dest_dir)
            .map_err(|e| format!("Failed to copy extension files: {e}"))?;
        // Remove _metadata (Chrome Web Store verification folder) so Chromium --load-extension loads cleanly
        let meta_dir = dest_dir.join("_metadata");
        if meta_dir.is_dir() {
            let _ = std::fs::remove_dir_all(&meta_dir);
        }

        let ext = parse_installed_extension(&ext_id, &dest_dir, source, lang)?;
        let summary = ext.to_summary(false, None);
        self.upsert_extension(ext);
        Ok(summary)
    }

    /// Installs a `.crx` (CRX2 / CRX3) or `.zip` archive.
    pub fn install_from_archive_bytes(
        &self,
        bytes: &[u8],
        preferred_id: Option<&str>,
        source: &str,
        lang: &str,
    ) -> Result<ExtensionSummary, String> {
        let zip_slice = extract_zip_slice_from_crx_or_zip(bytes)?;
        let tmp_dir = std::env::temp_dir().join(format!(
            "crimson_ext_unpack_{}",
            Utc::now().timestamp_millis()
        ));
        let _ = std::fs::create_dir_all(&tmp_dir);

        let unpack_res = unpack_zip_bytes(zip_slice, &tmp_dir);
        if let Err(e) = unpack_res {
            let _ = std::fs::remove_dir_all(&tmp_dir);
            return Err(e);
        }

        let res = self.install_from_folder(&tmp_dir, preferred_id, source, lang);
        let _ = std::fs::remove_dir_all(&tmp_dir);
        res
    }

    pub fn install_from_archive_file(
        &self,
        path: &Path,
        source: &str,
        lang: &str,
    ) -> Result<ExtensionSummary, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("Cannot read archive: {e}"))?;
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let pref = if stem.len() == 32 && stem.chars().all(|c| ('a'..='p').contains(&c)) {
            Some(stem.as_str())
        } else {
            None
        };
        self.install_from_archive_bytes(&bytes, pref, source, lang)
    }

    /// Downloads and installs an extension from a Chrome Web Store URL or 32-char extension ID.
    pub fn install_from_webstore(&self, input: &str, lang: &str) -> Result<ExtensionSummary, String> {
        let ext_id = extract_webstore_id(input).ok_or_else(|| {
            "Enter a valid Chrome Web Store URL or 32-character Extension ID.".to_string()
        })?;
        let crx_bytes = download_crx_from_webstore(&ext_id)?;
        self.install_from_archive_bytes(&crx_bytes, Some(&ext_id), "Chrome Web Store", lang)
    }

    /// Imports extensions already installed in another Chromium browser's `Extensions/` directory.
    pub fn import_from_chromium_dir(&self, chromium_ext_dir: &Path) -> usize {
        let Ok(rd) = std::fs::read_dir(chromium_ext_dir) else {
            return 0;
        };
        let mut count = 0usize;
        for entry in rd.flatten() {
            let ext_id_dir = entry.path();
            if !ext_id_dir.is_dir() {
                continue;
            }
            let ext_id = ext_id_dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if ext_id.len() != 32 || !ext_id.chars().all(|c| ('a'..='p').contains(&c)) {
                continue;
            }
            // Skip built-in Chrome component helpers (e.g. Google Docs Offline)
            if matches!(
                ext_id.as_str(),
                "ghbmnnjooekpmoecnnnilnnbdlolhkhi" | "nmmhkkegccagdldgiimedpiccmgmieda" | "pkedcjkdefgpdelpbcmbmeomcjbeemfm"
            ) {
                continue;
            }
            // Pick latest version subfolder that contains manifest.json
            let mut versions: Vec<PathBuf> = std::fs::read_dir(&ext_id_dir)
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir() && p.join("manifest.json").exists())
                .collect();
            versions.sort();
            if let Some(latest) = versions.pop() {
                if self
                    .install_from_folder(&latest, Some(&ext_id), "Imported", "en")
                    .is_ok()
                {
                    count += 1;
                }
            }
        }
        count
    }

    /// Checks whether any enabled extension's DeclarativeNetRequest rules block `req_url`
    /// (for extensions not yet loaded natively in Chromium).
    pub fn should_block_dnr(&self, req_url: &str, page_host: Option<&str>) -> bool {
        let lower_url = req_url.to_lowercase();
        let guard = self.extensions.read();
        let native = self.native_loaded_ids.read();
        for ext in guard.iter() {
            if !ext.enabled || native.contains(&ext.id) || ext.dnr_rules.is_empty() {
                continue;
            }
            for rule in &ext.dnr_rules {
                if !rule.url_filter.is_empty() && lower_url.contains(&rule.url_filter) {
                    if let Some(ph) = page_host {
                        let ph_lc = ph.to_lowercase();
                        if rule
                            .excluded_domains
                            .iter()
                            .any(|d| ph_lc == *d || ph_lc.ends_with(&format!(".{d}")))
                        {
                            continue;
                        }
                    }
                    return true;
                }
            }
        }
        false
    }

    /// Builds executable JS payloads (CSS injection + `chrome.*` bridge + content scripts)
    /// for all enabled extensions matching `page_url` at the requested `stage` (`start` or `end`).
    pub fn build_injection_scripts(
        &self,
        page_url: &str,
        is_main_frame: bool,
        stage_start: bool,
    ) -> Vec<(String, String)> {
        if !page_url.starts_with("http://") && !page_url.starts_with("https://") {
            return Vec::new();
        }
        let guard = self.extensions.read();
        let native = self.native_loaded_ids.read();
        let mut out = Vec::new();

        for ext in guard.iter() {
            if !ext.enabled || native.contains(&ext.id) || ext.content_scripts.is_empty() {
                continue;
            }
            let base = PathBuf::from(&ext.dir);
            for cs in &ext.content_scripts {
                if !is_main_frame && !cs.all_frames {
                    continue;
                }
                let is_start = cs.run_at == "document_start";
                if stage_start != is_start {
                    continue;
                }
                if !matches_any_pattern(page_url, &cs.matches) {
                    continue;
                }
                if matches_any_pattern(page_url, &cs.exclude_matches) {
                    continue;
                }

                let mut css_bundle = String::new();
                for css_rel in &cs.css {
                    if let Ok(content) = std::fs::read_to_string(base.join(css_rel)) {
                        css_bundle.push_str(&content);
                        css_bundle.push('\n');
                    }
                }

                let mut js_bundle = String::new();
                for js_rel in &cs.js {
                    if let Ok(content) = std::fs::read_to_string(base.join(js_rel)) {
                        js_bundle.push_str("\n// --- ");
                        js_bundle.push_str(js_rel);
                        js_bundle.push_str(" ---\n");
                        js_bundle.push_str(&content);
                        js_bundle.push('\n');
                    }
                }

                if css_bundle.is_empty() && js_bundle.is_empty() {
                    continue;
                }

                let manifest_raw = std::fs::read_to_string(base.join("manifest.json"))
                    .unwrap_or_else(|_| "{}".to_string());
                let storage_json = self.read_storage_json(&ext.id);
                let locales_json = load_locales_map_json(&base);

                let css_js = if css_bundle.is_empty() {
                    String::new()
                } else {
                    let css_lit = serde_json::to_string(&css_bundle).unwrap_or_else(|_| "\"\"".to_string());
                    let ext_id_lit = serde_json::to_string(&ext.id).unwrap_or_else(|_| "\"\"".to_string());
                    format!(
                        r#"try {{
  const __st = document.createElement('style');
  __st.setAttribute('data-crimson-ext', {ext_id_lit});
  __st.textContent = {css_lit};
  (document.head || document.documentElement).appendChild(__st);
}} catch(e) {{}};"#
                    )
                };

                let shim = build_chrome_api_shim(&ext.id, &manifest_raw, &storage_json, &locales_json);
                let combined = format!(
                    "(function(){{\n{shim}\n{css_js}\ntry {{\n{js_bundle}\n}} catch(__crimsonExtErr) {{ console.warn('[Crimson Extension: {}]', __crimsonExtErr); }}\n}})();",
                    ext.name.replace('\'', "")
                );
                let script_url = format!("crimson-ext://{}/content_script.js", ext.id);
                out.push((script_url, combined));
            }
        }
        out
    }

    /// Serves a file from `crimson-ext://<ext_id>/<path>` (for popups, options pages, icons, resources).
    pub fn serve_resource(&self, url_str: &str) -> Option<(i32, String, Vec<u8>)> {
        let parsed = Url::parse(url_str).ok()?;
        let ext_id = parsed.host_str()?.to_string();
        let ext = self.get(&ext_id)?;
        let rel = parsed.path().trim_start_matches('/');
        if rel.is_empty() || rel.contains("..") {
            return None;
        }
        let base = PathBuf::from(&ext.dir);
        let full = base.join(rel.replace('/', "\\"));
        if !full.is_file() {
            return None;
        }
        let mut body = std::fs::read(&full).ok()?;
        let mime = guess_mime(&full).to_string();

        // Inject chrome.* WebExtension API bridge into extension HTML pages (popup / options)!
        if mime == "text/html" {
            let manifest_raw = std::fs::read_to_string(base.join("manifest.json"))
                .unwrap_or_else(|_| "{}".to_string());
            let storage_json = self.read_storage_json(&ext.id);
            let locales_json = load_locales_map_json(&base);
            let shim = build_chrome_api_shim(&ext.id, &manifest_raw, &storage_json, &locales_json);
            let inject_tag = format!("<script>(function(){{\n{shim}\nwindow.chrome=chrome;window.browser=browser;\n}})();</script>");
            let html_str = String::from_utf8_lossy(&body).into_owned();
            let patched = if let Some(idx) = html_str.to_lowercase().find("<head>") {
                let pos = idx + 6;
                format!("{}{}{}", &html_str[..pos], inject_tag, &html_str[pos..])
            } else {
                format!("{inject_tag}{html_str}")
            };
            body = patched.into_bytes();
        }

        Some((200, mime, body))
    }

    pub fn read_storage_json(&self, ext_id: &str) -> String {
        std::fs::read_to_string(ext_storage_file(ext_id))
            .ok()
            .filter(|s| serde_json::from_str::<serde_json::Value>(s).is_ok())
            .unwrap_or_else(|| "{}".to_string())
    }

    pub fn update_storage(&self, ext_id: &str, patch: &serde_json::Value) {
        let mut current: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&self.read_storage_json(ext_id)).unwrap_or_default();
        if let Some(obj) = patch.as_object() {
            for (k, v) in obj {
                if v.is_null() {
                    current.remove(k);
                } else {
                    current.insert(k.clone(), v.clone());
                }
            }
        }
        if let Ok(text) = serde_json::to_string_pretty(&serde_json::Value::Object(current)) {
            let _ = std::fs::write(ext_storage_file(ext_id), text);
        }
    }

    fn upsert_extension(&self, ext: InstalledExtension) {
        let mut list = self.extensions.write();
        if let Some(existing) = list.iter_mut().find(|e| e.id == ext.id) {
            *existing = ext;
        } else {
            list.insert(0, ext);
        }
        drop(list);
        self.save();
    }

    fn save(&self) {
        let list = self.extensions.read().clone();
        if let Ok(json) = serde_json::to_string_pretty(&list) {
            let _ = std::fs::write(extensions_registry_path(), json);
        }
    }
}

// ---------------------------------------------------------------------------
// Manifest & Locale Parsing
// ---------------------------------------------------------------------------

fn parse_installed_extension(
    ext_id: &str,
    dir: &Path,
    source: &str,
    lang: &str,
) -> Result<InstalledExtension, String> {
    let raw = std::fs::read_to_string(dir.join("manifest.json"))
        .map_err(|e| format!("Missing manifest.json: {e}"))?;
    let m: serde_json::Value = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("Invalid manifest.json: {e}"))?;

    let default_locale = m.get("default_locale").and_then(|v| v.as_str()).unwrap_or("en");
    let messages = load_locale_messages(dir, lang, default_locale);

    let resolve = |s: &str| resolve_i18n_msg(s, &messages);

    let name = m
        .get("name")
        .and_then(|v| v.as_str())
        .map(resolve)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| ext_id.to_string());
    let version = m
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("1.0.0")
        .to_string();
    let description = m
        .get("description")
        .and_then(|v| v.as_str())
        .map(resolve)
        .unwrap_or_default();
    let manifest_version = m
        .get("manifest_version")
        .and_then(|v| v.as_u64())
        .unwrap_or(3) as u32;

    let icon = pick_manifest_icon(&m);
    let popup = m
        .get("action")
        .or_else(|| m.get("browser_action"))
        .or_else(|| m.get("page_action"))
        .and_then(|a| a.get("default_popup"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let options_page = m
        .get("options_ui")
        .and_then(|o| o.get("page"))
        .and_then(|v| v.as_str())
        .or_else(|| m.get("options_page").and_then(|v| v.as_str()))
        .map(|s| s.to_string());

    let permissions: Vec<String> = m
        .get("permissions")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    let mut content_scripts = Vec::new();
    if let Some(arr) = m.get("content_scripts").and_then(|v| v.as_array()) {
        for item in arr {
            let matches = json_str_array(item.get("matches"));
            let exclude_matches = json_str_array(item.get("exclude_matches"));
            let js = json_str_array(item.get("js"));
            let css = json_str_array(item.get("css"));
            let run_at = item
                .get("run_at")
                .and_then(|v| v.as_str())
                .unwrap_or("document_idle")
                .to_string();
            let all_frames = item
                .get("all_frames")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if !matches.is_empty() && (!js.is_empty() || !css.is_empty()) {
                content_scripts.push(ContentScriptDef {
                    matches,
                    exclude_matches,
                    js,
                    css,
                    run_at,
                    all_frames,
                });
            }
        }
    }

    let dnr_rules = parse_dnr_rules(dir, &m);

    Ok(InstalledExtension {
        id: ext_id.to_string(),
        name,
        version,
        description,
        manifest_version,
        enabled: true,
        dir: dir.to_string_lossy().into_owned(),
        icon,
        popup,
        options_page,
        permissions,
        content_scripts,
        dnr_rules,
        source: source.to_string(),
        installed_at: Utc::now(),
    })
}

fn parse_dnr_rules(dir: &Path, manifest: &serde_json::Value) -> Vec<DnrBlockRule> {
    let mut rules = Vec::new();
    let Some(resources) = manifest
        .get("declarative_net_request")
        .and_then(|d| d.get("rule_resources"))
        .and_then(|r| r.as_array())
    else {
        return rules;
    };
    for res in resources {
        if !res.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false) {
            continue;
        }
        let Some(rel_path) = res.get("path").and_then(|v| v.as_str()) else {
            continue;
        };
        let Ok(raw) = std::fs::read_to_string(dir.join(rel_path)) else {
            continue;
        };
        let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(raw.trim_start_matches('\u{feff}')) else {
            continue;
        };
        for rule in arr.into_iter().take(2000) {
            let act_type = rule
                .get("action")
                .and_then(|a| a.get("type"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if act_type != "block" {
                continue;
            }
            if let Some(filter) = rule
                .get("condition")
                .and_then(|c| c.get("urlFilter"))
                .and_then(|v| v.as_str())
            {
                let clean = filter
                    .trim_start_matches("||")
                    .trim_start_matches('|')
                    .trim_end_matches('^')
                    .to_lowercase();
                if clean.len() >= 4 && !clean.contains('*') {
                    let excluded = rule
                        .get("condition")
                        .and_then(|c| c.get("excludedInitiatorDomains").or_else(|| c.get("excludedDomains")))
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(|s| s.to_lowercase()))
                                .collect()
                        })
                        .unwrap_or_default();
                    rules.push(DnrBlockRule {
                        url_filter: clean,
                        excluded_domains: excluded,
                    });
                }
            }
        }
    }
    rules
}

fn pick_manifest_icon(m: &serde_json::Value) -> Option<String> {
    let icon_obj = m
        .get("icons")
        .or_else(|| m.get("action").and_then(|a| a.get("default_icon")))
        .or_else(|| m.get("browser_action").and_then(|a| a.get("default_icon")));
    if let Some(s) = icon_obj.and_then(|v| v.as_str()) {
        return Some(s.to_string());
    }
    if let Some(map) = icon_obj.and_then(|v| v.as_object()) {
        for pref in ["128", "64", "48", "32", "16"] {
            if let Some(p) = map.get(pref).and_then(|v| v.as_str()) {
                return Some(p.to_string());
            }
        }
        return map.values().next().and_then(|v| v.as_str()).map(|s| s.to_string());
    }
    None
}

fn load_locale_messages(dir: &Path, lang: &str, default_locale: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let candidates = [default_locale, "en", "en_US", lang];
    for loc in candidates {
        let p = dir.join("_locales").join(loc).join("messages.json");
        if let Ok(raw) = std::fs::read_to_string(&p) {
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(raw.trim_start_matches('\u{feff}')) {
                if let Some(obj) = json.as_object() {
                    for (k, v) in obj {
                        if let Some(msg) = v.get("message").and_then(|x| x.as_str()) {
                            map.insert(k.to_lowercase(), msg.to_string());
                        }
                    }
                }
            }
        }
    }
    map
}

fn load_locales_map_json(dir: &Path) -> String {
    let m = load_locale_messages(dir, "en", "en");
    serde_json::to_string(&m).unwrap_or_else(|_| "{}".to_string())
}

fn resolve_i18n_msg(input: &str, messages: &HashMap<String, String>) -> String {
    let trimmed = input.trim();
    if trimmed.starts_with("__MSG_") && trimmed.ends_with("__") && trimmed.len() > 8 {
        let key = &trimmed[6..trimmed.len() - 2].to_lowercase();
        if let Some(val) = messages.get(key) {
            return val.clone();
        }
    }
    input.to_string()
}

fn json_str_array(val: Option<&serde_json::Value>) -> Vec<String> {
    val.and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// WebExtension `chrome.*` / `browser.*` JS Runtime Bridge
// ---------------------------------------------------------------------------

fn build_chrome_api_shim(
    ext_id: &str,
    manifest_raw: &str,
    storage_json: &str,
    locales_json: &str,
) -> String {
    let ext_id_lit = serde_json::to_string(ext_id).unwrap_or_else(|_| "\"\"".to_string());
    let manifest_safe = if serde_json::from_str::<serde_json::Value>(manifest_raw).is_ok() {
        manifest_raw
    } else {
        "{}"
    };
    format!(
        r#"const __EXT_ID = {ext_id_lit};
const __MANIFEST = {manifest_safe};
const __LOCALES = {locales_json};
const __STORE_CACHE = {storage_json};
const __LISTENERS = [];
function __makeStorageArea() {{
  return {{
    get(keys, cb) {{
      let out = {{}};
      if (keys == null) {{
        out = Object.assign({{}}, __STORE_CACHE);
      }} else if (typeof keys === 'string') {{
        if (keys in __STORE_CACHE) out[keys] = __STORE_CACHE[keys];
      }} else if (Array.isArray(keys)) {{
        for (const k of keys) if (k in __STORE_CACHE) out[k] = __STORE_CACHE[k];
      }} else if (typeof keys === 'object') {{
        for (const [k, def] of Object.entries(keys)) out[k] = (k in __STORE_CACHE) ? __STORE_CACHE[k] : def;
      }}
      if (typeof cb === 'function') cb(out);
      return Promise.resolve(out);
    }},
    set(items, cb) {{
      Object.assign(__STORE_CACHE, items || {{}});
      try {{
        fetch('crimson://api/ext/storage?id=' + encodeURIComponent(__EXT_ID), {{
          method: 'POST',
          body: JSON.stringify(items || {{}})
        }}).catch(() => {{}});
      }} catch(e) {{}}
      if (typeof cb === 'function') cb();
      return Promise.resolve();
    }},
    remove(keys, cb) {{
      const arr = Array.isArray(keys) ? keys : [keys];
      const patch = {{}};
      for (const k of arr) {{ delete __STORE_CACHE[k]; patch[k] = null; }}
      try {{
        fetch('crimson://api/ext/storage?id=' + encodeURIComponent(__EXT_ID), {{
          method: 'POST',
          headers: {{ 'Content-Type': 'application/json' }},
          body: JSON.stringify(patch)
        }}).catch(() => {{}});
      }} catch(e) {{}}
      if (typeof cb === 'function') cb();
      return Promise.resolve();
    }},
    clear(cb) {{
      const patch = {{}};
      for (const k of Object.keys(__STORE_CACHE)) {{ delete __STORE_CACHE[k]; patch[k] = null; }}
      try {{
        fetch('crimson://api/ext/storage?id=' + encodeURIComponent(__EXT_ID), {{
          method: 'POST',
          headers: {{ 'Content-Type': 'application/json' }},
          body: JSON.stringify(patch)
        }}).catch(() => {{}});
      }} catch(e) {{}}
      if (typeof cb === 'function') cb();
      return Promise.resolve();
    }}
  }};
}}
const chrome = {{
  runtime: {{
    id: __EXT_ID,
    lastError: null,
    getManifest: () => __MANIFEST,
    getURL: (p) => 'crimson-ext://' + __EXT_ID + '/' + String(p || '').replace(/^\/+/, ''),
    sendMessage: (msg, cb) => {{ if (typeof cb === 'function') cb(undefined); return Promise.resolve(undefined); }},
    onMessage: {{
      addListener: (fn) => __LISTENERS.push(fn),
      removeListener: (fn) => {{ const i = __LISTENERS.indexOf(fn); if (i >= 0) __LISTENERS.splice(i, 1); }},
      hasListener: (fn) => __LISTENERS.includes(fn),
    }},
  }},
  storage: {{
    local: __makeStorageArea(),
    sync: __makeStorageArea(),
    session: __makeStorageArea(),
    onChanged: {{ addListener() {{}}, removeListener() {{}} }},
  }},
  i18n: {{
    getMessage: (k) => __LOCALES[String(k || '').toLowerCase()] || '',
    getUILanguage: () => navigator.language || 'en',
  }},
  tabs: {{
    query: (q, cb) => {{
      const tabs = [{{ id: 1, active: true, url: location.href, title: document.title }}];
      if (typeof cb === 'function') cb(tabs);
      return Promise.resolve(tabs);
    }},
    create: (opts, cb) => {{
      if (opts && opts.url) {{
        fetch('crimson://api/open_tab?url=' + encodeURIComponent(opts.url)).catch(() => {{}});
      }}
      if (typeof cb === 'function') cb({{ id: 2, url: opts && opts.url }});
      return Promise.resolve({{ id: 2, url: opts && opts.url }});
    }},
    reload: () => {{ location.reload(); return Promise.resolve(); }},
    sendMessage: (_id, _msg, cb) => {{ if (typeof cb === 'function') cb(undefined); return Promise.resolve(undefined); }},
  }},
  extension: {{
    getURL: (p) => 'crimson-ext://' + __EXT_ID + '/' + String(p || '').replace(/^\/+/, ''),
  }},
}};
const browser = chrome;"#
    )
}

// ---------------------------------------------------------------------------
// Chrome Match Pattern Engine
// ---------------------------------------------------------------------------

fn matches_any_pattern(url_str: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|p| match_chrome_pattern(url_str, p))
}

fn match_chrome_pattern(url_str: &str, pattern: &str) -> bool {
    let pat = pattern.trim();
    if pat == "<all_urls>" || pat == "*://*/*" {
        return url_str.starts_with("http://") || url_str.starts_with("https://");
    }
    let Some((scheme_pat, rest)) = pat.split_once("://") else {
        return false;
    };
    let Ok(parsed) = Url::parse(url_str) else {
        return false;
    };
    let scheme = parsed.scheme();
    let scheme_ok = match scheme_pat {
        "*" => scheme == "http" || scheme == "https",
        s => s.eq_ignore_ascii_case(scheme),
    };
    if !scheme_ok {
        return false;
    }

    let (host_pat, path_pat) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/*"),
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host_lc = host.to_lowercase();
    let host_pat_lc = host_pat.to_lowercase();
    let host_ok = if host_pat_lc == "*" {
        true
    } else if let Some(suffix) = host_pat_lc.strip_prefix("*.") {
        host_lc == suffix || host_lc.ends_with(&format!(".{suffix}"))
    } else {
        host_lc == host_pat_lc
    };
    if !host_ok {
        return false;
    }

    let mut path_and_q = parsed.path().to_string();
    if let Some(q) = parsed.query() {
        path_and_q.push('?');
        path_and_q.push_str(q);
    }
    wildcard_match(path_pat, &path_and_q)
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    if pattern == "/*" || pattern == "*" {
        return true;
    }
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let mut pos = 0usize;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 {
            if !text.starts_with(part) {
                return false;
            }
            pos = part.len();
        } else if i == parts.len() - 1 {
            return text[pos..].ends_with(part);
        } else if let Some(found) = text[pos..].find(part) {
            pos += found + part.len();
        } else {
            return false;
        }
    }
    true
}

// ---------------------------------------------------------------------------
// CRX2 / CRX3 / ZIP Unpacker & Chrome Web Store Downloader
// ---------------------------------------------------------------------------

fn extract_zip_slice_from_crx_or_zip(bytes: &[u8]) -> Result<&[u8], String> {
    if bytes.len() < 4 {
        return Err("Archive file is too small".to_string());
    }
    // Plain ZIP starts with PK\x03\x04
    if &bytes[..4] == b"PK\x03\x04" {
        return Ok(bytes);
    }
    // CRX2 / CRX3 starts with Cr24
    if &bytes[..4] == b"Cr24" && bytes.len() >= 16 {
        let ver = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        if ver == 3 {
            let hdr_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
            let zip_start = 12 + hdr_len;
            if zip_start < bytes.len() {
                return Ok(&bytes[zip_start..]);
            }
        } else if ver == 2 {
            let pk_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
            let sig_len = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
            let zip_start = 16 + pk_len + sig_len;
            if zip_start < bytes.len() {
                return Ok(&bytes[zip_start..]);
            }
        }
    }
    // Fallback: locate PK\x03\x04 header
    if let Some(pos) = bytes.windows(4).position(|w| w == b"PK\x03\x04") {
        return Ok(&bytes[pos..]);
    }
    Err("File is not a valid .crx or .zip extension archive".to_string())
}

fn unpack_zip_bytes(zip_bytes: &[u8], dest: &Path) -> Result<(), String> {
    let reader = Cursor::new(zip_bytes);
    let mut archive = zip::ZipArchive::new(reader).map_err(|e| format!("Invalid ZIP archive: {e}"))?;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| format!("ZIP entry error: {e}"))?;
        let Some(rel_path) = file.enclosed_name().map(|p| p.to_path_buf()) else {
            continue;
        };
        let out_path = dest.join(rel_path);
        if file.is_dir() {
            let _ = std::fs::create_dir_all(&out_path);
        } else {
            if let Some(parent) = out_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let mut buf = Vec::new();
            file.read_to_end(&mut buf)
                .map_err(|e| format!("Failed reading archive entry: {e}"))?;
            std::fs::write(&out_path, &buf)
                .map_err(|e| format!("Failed writing extension file: {e}"))?;
        }
    }
    Ok(())
}

pub fn extract_webstore_id(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.len() == 32 && s.chars().all(|c| ('a'..='p').contains(&c)) {
        return Some(s.to_string());
    }
    // Scan path segments for a 32-char Chrome extension ID ([a-p]{32})
    if let Ok(parsed) = Url::parse(s) {
        if let Some(segs) = parsed.path_segments() {
            for seg in segs {
                let clean = seg.trim();
                if clean.len() == 32 && clean.chars().all(|c| ('a'..='p').contains(&c)) {
                    return Some(clean.to_string());
                }
            }
        }
    }
    // Fallback token scan
    for tok in s.split(|c: char| !c.is_ascii_alphanumeric()) {
        if tok.len() == 32 && tok.chars().all(|c| ('a'..='p').contains(&c)) {
            return Some(tok.to_string());
        }
    }
    None
}

fn download_crx_from_webstore(ext_id: &str) -> Result<Vec<u8>, String> {
    let path = format!(
        "/service/update2/crx?response=redirect&prodversion=134.0.6998.89&acceptformat=crx2,crx3&x=id%3D{ext_id}%26uc"
    );
    winhttp_https_get("clients2.google.com", &path)
}

fn winhttp_https_get(host: &str, path: &str) -> Result<Vec<u8>, String> {
    unsafe {
        let ua: Vec<u16> = OsStr::new(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36\0",
        )
        .encode_wide()
        .collect();
        let h_session = WinHttpOpen(
            PCWSTR(ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if h_session.is_null() {
            return Err("WinHttpOpen failed".to_string());
        }

        let host_w: Vec<u16> = OsStr::new(&format!("{host}\0")).encode_wide().collect();
        let h_connect = WinHttpConnect(h_session, PCWSTR(host_w.as_ptr()), 443, 0);
        if h_connect.is_null() {
            let _ = WinHttpCloseHandle(h_session);
            return Err("WinHttpConnect failed".to_string());
        }

        let verb_w: Vec<u16> = OsStr::new("GET\0").encode_wide().collect();
        let path_w: Vec<u16> = OsStr::new(&format!("{path}\0")).encode_wide().collect();
        let h_req = WinHttpOpenRequest(
            h_connect,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if h_req.is_null() {
            let _ = WinHttpCloseHandle(h_connect);
            let _ = WinHttpCloseHandle(h_session);
            return Err("WinHttpOpenRequest failed".to_string());
        }

        // Allow redirects to Google's CDN download host
        let policy: u32 = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
        let _ = WinHttpSetOption(
            Some(h_req),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&policy.to_le_bytes()),
        );

        let sent = WinHttpSendRequest(h_req, None, None, 0, 0, 0);
        if sent.is_err() || WinHttpReceiveResponse(h_req, std::ptr::null_mut()).is_err() {
            let _ = WinHttpCloseHandle(h_req);
            let _ = WinHttpCloseHandle(h_connect);
            let _ = WinHttpCloseHandle(h_session);
            return Err("Failed to reach Chrome Web Store (check internet connection)".to_string());
        }

        let mut status_code: u32 = 0;
        let mut status_len: u32 = std::mem::size_of::<u32>() as u32;
        let _ = WinHttpQueryHeaders(
            h_req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status_code as *mut u32 as *mut _),
            &mut status_len,
            std::ptr::null_mut(),
        );

        let mut body = Vec::new();
        loop {
            let mut avail: u32 = 0;
            if WinHttpQueryDataAvailable(h_req, &mut avail).is_err() || avail == 0 {
                break;
            }
            let mut chunk = vec![0u8; avail as usize];
            let mut read: u32 = 0;
            if WinHttpReadData(h_req, chunk.as_mut_ptr() as *mut _, avail, &mut read).is_err()
                || read == 0
            {
                break;
            }
            body.extend_from_slice(&chunk[..read as usize]);
            if body.len() > 64 * 1024 * 1024 {
                break;
            }
        }

        let _ = WinHttpCloseHandle(h_req);
        let _ = WinHttpCloseHandle(h_connect);
        let _ = WinHttpCloseHandle(h_session);

        if status_code != 200 || body.is_empty() {
            return Err(format!(
                "Chrome Web Store returned HTTP {status_code} (extension may not be publicly downloadable)"
            ));
        }
        Ok(body)
    }
}

// ---------------------------------------------------------------------------
// Native Windows Pickers (Folder & .CRX/.ZIP File)
// ---------------------------------------------------------------------------

pub fn pick_extension_folder_dialog(en: bool, owner_hwnd: isize) -> Option<PathBuf> {
    // Run COM IFileOpenDialog on a dedicated STA thread so it never hits RPC_E_CHANGED_MODE on CEF's MTA IO thread
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dialog: IFileOpenDialog = match CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL) {
            Ok(d) => d,
            Err(_) => {
                CoUninitialize();
                return None;
            }
        };
        let title_str = if en {
            "Select unpacked extension folder (manifest.json)\0"
        } else {
            "Выберите папку распакованного расширения (manifest.json)\0"
        };
        let title_w: Vec<u16> = OsStr::new(title_str).encode_wide().collect();
        let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));
        if let Ok(opts) = dialog.GetOptions() {
            let _ = dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM);
        }
        let owner = if owner_hwnd != 0 {
            Some(HWND(owner_hwnd as *mut _))
        } else {
            None
        };
        let mut picked = None;
        if dialog.Show(owner).is_ok() {
            if let Ok(item) = dialog.GetResult() {
                if let Ok(pwstr) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                    if let Ok(s) = pwstr.to_string() {
                        picked = Some(PathBuf::from(s));
                    }
                    CoTaskMemFree(Some(pwstr.0 as *const _));
                }
            }
        }
        CoUninitialize();
        picked
    })
    .join()
    .ok()
    .flatten()
}

pub fn pick_extension_archive_dialog(en: bool, owner_hwnd: isize) -> Option<PathBuf> {
    std::thread::spawn(move || {
        let filter_str = if en {
            "Chrome Extensions (*.crx;*.zip)\0*.crx;*.zip\0All Files (*.*)\0*.*\0\0"
        } else {
            "Расширения Chrome (*.crx;*.zip)\0*.crx;*.zip\0Все файлы (*.*)\0*.*\0\0"
        };
        let filter_w: Vec<u16> = OsStr::new(filter_str).encode_wide().collect();
        let title_str = if en {
            "Install Extension (.crx / .zip)\0"
        } else {
            "Установить расширение (.crx / .zip)\0"
        };
        let title_w: Vec<u16> = OsStr::new(title_str).encode_wide().collect();
        let mut file_buf = vec![0u16; 1024];

        let mut ofn = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: if owner_hwnd != 0 {
                HWND(owner_hwnd as *mut _)
            } else {
                HWND::default()
            },
            lpstrFilter: PCWSTR(filter_w.as_ptr()),
            nFilterIndex: 1,
            lpstrFile: PWSTR(file_buf.as_mut_ptr()),
            nMaxFile: file_buf.len() as u32,
            lpstrTitle: PCWSTR(title_w.as_ptr()),
            Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
            ..Default::default()
        };

        let ok = unsafe { GetOpenFileNameW(&mut ofn).as_bool() };
        if !ok {
            return None;
        }
        let nul = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
        let chosen = String::from_utf16_lossy(&file_buf[..nul]);
        if chosen.is_empty() {
            None
        } else {
            Some(PathBuf::from(chosen))
        }
    })
    .join()
    .ok()
    .flatten()
}

fn normalize_win_path(p: &str) -> String {
    p.trim()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

/// Reads Chromium's `Default/Preferences` to map unpacked extension folder paths -> real Chromium extension IDs.
fn read_chromium_extension_id_map() -> HashMap<String, String> {
    let mut map = HashMap::new();
    let prefs_path = cef_cache_dir().join("Default").join("Preferences");
    let Ok(raw) = std::fs::read_to_string(&prefs_path) else {
        return map;
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(raw.trim_start_matches('\u{feff}')) else {
        return map;
    };
    if let Some(settings) = json
        .get("extensions")
        .and_then(|e| e.get("settings"))
        .and_then(|s| s.as_object())
    {
        for (chrome_id, entry) in settings {
            if let Some(path) = entry.get("path").and_then(|v| v.as_str()) {
                map.insert(normalize_win_path(path), chrome_id.clone());
            }
        }
    }
    map
}

// ---------------------------------------------------------------------------
// Helpers & Paths
// ---------------------------------------------------------------------------

fn find_manifest_root(dir: &Path) -> Option<PathBuf> {
    if dir.join("manifest.json").is_file() {
        return Some(dir.to_path_buf());
    }
    if let Ok(rd) = std::fs::read_dir(dir) {
        let subdirs: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        if subdirs.len() == 1 && subdirs[0].join("manifest.json").is_file() {
            return Some(subdirs[0].clone());
        }
    }
    None
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if ty.is_file() {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn derive_ext_id(src: &Path, manifest: &serde_json::Value) -> String {
    let raw_name = manifest
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.starts_with("__MSG_"))
        .map(|s| s.to_string())
        .or_else(|| src.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "extension".to_string());
    let slug = sanitize_ext_id(&raw_name);
    let mut hash: u64 = 14695981039346656037;
    for b in format!("{raw_name}-{}", Utc::now().timestamp_millis()).bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(1099511628211);
    }
    if slug.is_empty() {
        format!("ext-{hash:08x}")
    } else {
        format!("{slug}-{:06x}", hash & 0xFFFFFF)
    }
}

fn sanitize_ext_id(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(36)
        .collect()
}

fn guess_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html",
        "js" | "mjs" => "application/javascript",
        "css" => "text/css",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        _ => "application/octet-stream",
    }
}

pub fn extensions_root_dir() -> PathBuf {
    data_dir().join("extensions")
}

fn ext_storage_dir() -> PathBuf {
    data_dir().join("ext_storage")
}

fn ext_storage_file(ext_id: &str) -> PathBuf {
    ext_storage_dir().join(format!("{}.json", sanitize_ext_id(ext_id)))
}

fn extensions_registry_path() -> PathBuf {
    data_dir().join("extensions.json")
}
