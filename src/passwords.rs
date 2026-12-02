use crate::config::data_dir;
use base64::Engine;
use chrono::{DateTime, Utc};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use url::Url;
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedPasswordDisk {
    id: String,
    origin: String,
    url: String,
    username: String,
    password_dpapi_b64: String,
    created_at: DateTime<Utc>,
    #[serde(default)]
    source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedPassword {
    pub id: String,
    pub origin: String,
    pub url: String,
    pub username: String,
    pub password: String,
    pub created_at: DateTime<Utc>,
    pub source: String,
}

/// Encrypts sensitive bytes for the current Windows user using DPAPI (`CryptProtectData`).
pub fn dpapi_protect(plain: &[u8]) -> Option<Vec<u8>> {
    if plain.is_empty() {
        return Some(Vec::new());
    }
    unsafe {
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: plain.len() as u32,
            pbData: plain.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();
        let ok = CryptProtectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        );
        if ok.is_err() || out_blob.pbData.is_null() {
            return None;
        }
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let result = slice.to_vec();
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData as *mut _)));
        Some(result)
    }
}

/// Decrypts Windows DPAPI-protected bytes for the current user (`CryptUnprotectData`).
pub fn dpapi_unprotect(cipher: &[u8]) -> Option<Vec<u8>> {
    if cipher.is_empty() {
        return Some(Vec::new());
    }
    unsafe {
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: cipher.len() as u32,
            pbData: cipher.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();
        let ok = CryptUnprotectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        );
        if ok.is_err() || out_blob.pbData.is_null() {
            return None;
        }
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let result = slice.to_vec();
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData as *mut _)));
        Some(result)
    }
}

pub fn normalize_origin(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    if let Ok(parsed) = Url::parse(&with_scheme) {
        if let Some(host) = parsed.host_str() {
            let scheme = parsed.scheme().to_lowercase();
            let host_lc = host.to_lowercase();
            if let Some(port) = parsed.port() {
                return format!("{scheme}://{host_lc}:{port}");
            }
            return format!("{scheme}://{host_lc}");
        }
    }
    trimmed.to_lowercase()
}

pub struct PasswordVault {
    entries: RwLock<Vec<SavedPasswordDisk>>,
}

impl PasswordVault {
    pub fn load() -> Self {
        let path = passwords_path();
        let entries = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<SavedPasswordDisk>>(s.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default();
        Self {
            entries: RwLock::new(entries),
        }
    }

    pub fn list(&self) -> Vec<SavedPassword> {
        let guard = self.entries.read();
        guard.iter().filter_map(decrypt_disk_entry).collect()
    }

    pub fn count(&self) -> usize {
        self.entries.read().len()
    }

    pub fn find_for_url(&self, url_str: &str) -> Vec<SavedPassword> {
        let Ok(parsed) = Url::parse(url_str) else {
            return Vec::new();
        };
        let scheme = parsed.scheme();
        if scheme != "http" && scheme != "https" {
            return Vec::new();
        }
        let Some(target_host) = parsed.host_str().map(|h| h.to_lowercase()) else {
            return Vec::new();
        };
        let target_origin = normalize_origin(url_str);
        let guard = self.entries.read();
        let mut matches = Vec::new();
        for item in guard.iter() {
            let exact = item.origin.eq_ignore_ascii_case(&target_origin);
            let host_match = Url::parse(&item.origin)
                .ok()
                .and_then(|u| u.host_str().map(|h| h.to_lowercase()))
                .map(|h| {
                    h == target_host
                        || h.trim_start_matches("www.") == target_host.trim_start_matches("www.")
                })
                .unwrap_or(false);
            if exact || host_match {
                if let Some(dec) = decrypt_disk_entry(item) {
                    matches.push(dec);
                }
            }
        }
        matches
    }

    pub fn upsert(
        &self,
        url_str: String,
        username: String,
        password: String,
        source: String,
    ) -> Option<SavedPassword> {
        let origin = normalize_origin(&url_str);
        if origin.is_empty() || (username.trim().is_empty() && password.is_empty()) {
            return None;
        }
        let encrypted = dpapi_protect(password.as_bytes())?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(encrypted);
        let clean_user = username.trim().to_string();

        let mut list = self.entries.write();
        if let Some(existing) = list
            .iter_mut()
            .find(|e| e.origin.eq_ignore_ascii_case(&origin) && e.username == clean_user)
        {
            existing.password_dpapi_b64 = b64;
            existing.url = url_str;
            if !source.is_empty() {
                existing.source = source;
            }
            let out = decrypt_disk_entry(existing);
            drop(list);
            self.save();
            return out;
        }

        let entry = SavedPasswordDisk {
            id: gen_pw_id(),
            origin: origin.clone(),
            url: url_str,
            username: clean_user,
            password_dpapi_b64: b64,
            created_at: Utc::now(),
            source,
        };
        let out = decrypt_disk_entry(&entry);
        list.insert(0, entry);
        drop(list);
        self.save();
        out
    }

    pub fn delete(&self, id: &str) {
        self.entries.write().retain(|e| e.id != id);
        self.save();
    }

    pub fn clear(&self) {
        self.entries.write().clear();
        self.save();
    }

    fn save(&self) {
        let list = self.entries.read().clone();
        if let Ok(json) = serde_json::to_string_pretty(&list) {
            let _ = std::fs::write(passwords_path(), json);
        }
    }
}

fn decrypt_disk_entry(d: &SavedPasswordDisk) -> Option<SavedPassword> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(&d.password_dpapi_b64)
        .ok()?;
    let plain = dpapi_unprotect(&raw)?;
    let password = String::from_utf8(plain).ok()?;
    Some(SavedPassword {
        id: d.id.clone(),
        origin: d.origin.clone(),
        url: d.url.clone(),
        username: d.username.clone(),
        password,
        created_at: d.created_at,
        source: d.source.clone(),
    })
}

fn passwords_path() -> PathBuf {
    data_dir().join("passwords.json")
}

fn gen_pw_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let ts = Utc::now().timestamp_millis();
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("pw-{ts:x}-{seq:x}")
}
