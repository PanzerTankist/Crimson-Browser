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
use std::time::Duration;

fn wait_for_restarting_parent() {
    let is_cef_subprocess = std::env::args().any(|a| a.starts_with("--type="));
    if is_cef_subprocess {
        return;
    }
    let Some(pid) = std::env::args().find_map(|a| {
        a.strip_prefix("--restart-wait-pid=")
            .and_then(|s| s.parse::<u32>().ok())
    }) else {
        return;
    };

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> *mut std::ffi::c_void;
        fn WaitForSingleObject(handle: *mut std::ffi::c_void, millis: u32) -> u32;
        fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
    }

    const SYNCHRONIZE: u32 = 0x0010_0000;
    unsafe {
        let handle = OpenProcess(SYNCHRONIZE, 0, pid);
        if !handle.is_null() {
            let _ = WaitForSingleObject(handle, 10_000);
            let _ = CloseHandle(handle);
        }
    }
    // Brief grace window so Chromium helper processes release the profile lock cleanly
    std::thread::sleep(Duration::from_millis(250));
}

fn main() {
    wait_for_restarting_parent();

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
