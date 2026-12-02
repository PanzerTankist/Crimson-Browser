#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adblock;
mod cef_engine;
mod config;
mod extensions;
mod importer;
mod internal_pages;
mod passwords;
mod storage;
mod ui;

use crate::cef_engine::{CrimsonApp, EventBus};
use crate::config::{cef_cache_dir, data_dir};
use crate::storage::BrowserStore;
use crate::ui::shell::BrowserShell;
use cef::args::Args;
use cef::{CefString, LogSeverity, Settings};
use std::ptr;

fn main() {
    // 1. Register exact CEF API version hash before any CEF call
    let _ = cef::api_hash(cef::sys::CEF_API_VERSION_LAST, 0);

    let args = Args::new();
    let is_incognito = std::env::args().any(|a| a == "--incognito");
    let store = BrowserStore::load(is_incognito);
    let mut app = CrimsonApp::new(store.clone());

    // 2. Dispatch Chromium helper subprocesses (renderer, GPU, network, utility)
    let exit_code = cef::execute_process(
        Some(args.as_main_args()),
        Some(&mut app),
        ptr::null_mut(),
    );
    if exit_code >= 0 {
        std::process::exit(exit_code);
    }

    // 3. Configure Chromium Engine (CEF) settings
    let cache_dir = cef_cache_dir();
    let cache_str = cache_dir.to_string_lossy().into_owned();
    let log_file = data_dir().join(if is_incognito { "chromium-incognito.log" } else { "chromium.log" });
    let log_str = log_file.to_string_lossy().into_owned();

    let is_en = store.get_settings().is_english();
    let settings = Settings {
        no_sandbox: 1,
        multi_threaded_message_loop: 0,
        external_message_pump: 0,
        // Incognito uses empty cache paths => 100% in-memory isolated Chromium profile!
        cache_path: if is_incognito {
            CefString::default()
        } else {
            CefString::from(cache_str.as_str())
        },
        root_cache_path: if is_incognito {
            CefString::default()
        } else {
            CefString::from(cache_str.as_str())
        },
        persist_session_cookies: if is_incognito { 0 } else { 1 },
        locale: CefString::from(if is_en { "en-US" } else { "ru" }),
        accept_language_list: CefString::from(if is_en {
            "en-US,en,ru-RU,ru"
        } else {
            "ru-RU,ru,en-US,en"
        }),
        background_color: if is_incognito { 0xFF0B0714 } else { 0xFF0C080B },
        log_severity: LogSeverity::WARNING,
        log_file: CefString::from(log_str.as_str()),
        ..Default::default()
    };

    // 4. Initialize Chromium engine
    let init_ok = cef::initialize(
        Some(args.as_main_args()),
        Some(&settings),
        Some(&mut app),
        ptr::null_mut(),
    );
    if init_ok == 0 {
        eprintln!("Failed to initialize Chromium (CEF) engine. Exit code: {}", cef::get_exit_code());
        std::process::exit(1);
    }

    // 5. Launch native Crimson Browser UI shell
    let bus = EventBus::new(store.clone());
    if let Err(err) = BrowserShell::create_and_show(store, bus) {
        eprintln!("Failed to create Crimson Browser window: {err}");
        cef::shutdown();
        std::process::exit(1);
    }

    // 6. Run unified Win32 + Chromium message loop
    cef::run_message_loop();

    // 7. Clean Chromium shutdown
    cef::shutdown();
}
