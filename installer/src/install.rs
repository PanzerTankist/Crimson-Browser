use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_LocalAppData, FOLDERID_Programs, FileOpenDialog, IFileOpenDialog,
    IShellLinkW, SHGetKnownFolderPath, ShellLink, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS,
    KF_FLAG_DEFAULT, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDYES, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO,
};

pub const SFX_MAGIC: &[u8; 8] = b"CRMSFX01";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Ru,
    En,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::Ru => "ru",
            Lang::En => "en",
        }
    }
    pub fn pick<'a>(self, ru: &'a str, en: &'a str) -> &'a str {
        match self {
            Lang::Ru => ru,
            Lang::En => en,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowControlsStyle {
    Windows,
    MacOs,
}

impl WindowControlsStyle {
    pub fn code(self) -> &'static str {
        match self {
            WindowControlsStyle::Windows => "windows",
            WindowControlsStyle::MacOs => "macos",
        }
    }
}

#[derive(Debug, Clone)]
pub struct InstallConfig {
    pub lang: Lang,
    pub controls_style: WindowControlsStyle,
    pub install_dir: PathBuf,
    pub desktop_shortcut: bool,
    pub start_menu_shortcut: bool,
}

#[derive(Debug, Clone)]
pub struct InstallProgress {
    pub percent: f32,
    pub status: String,
    pub done: bool,
    pub error: Option<String>,
}

impl Default for InstallProgress {
    fn default() -> Self {
        Self {
            percent: 0.0,
            status: String::new(),
            done: false,
            error: None,
        }
    }
}

pub fn default_install_dir() -> PathBuf {
    known_folder(&FOLDERID_LocalAppData)
        .unwrap_or_else(|| PathBuf::from(r"C:\Users\Public"))
        .join("CrimsonBrowser")
        .join("App")
}

pub fn browser_data_dir() -> PathBuf {
    known_folder(&FOLDERID_LocalAppData)
        .unwrap_or_else(|| PathBuf::from(r"C:\Users\Public"))
        .join("CrimsonBrowser")
        .join("CrimsonBrowser")
        .join("data")
}

fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok()?;
        CoTaskMemFree(Some(p.0 as *const _));
        Some(PathBuf::from(s))
    }
}

/// Opens the modern Windows 11 Folder Picker dialog (`IFileOpenDialog` + `FOS_PICKFOLDERS`).
pub fn browse_for_folder(owner: HWND, title: &str) -> Option<PathBuf> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| -> Option<PathBuf> {
            let dlg: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let mut opts = dlg.GetOptions().ok()?;
            opts |= FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM;
            dlg.SetOptions(opts).ok()?;
            let title_w = to_wide(title);
            dlg.SetTitle(PCWSTR(title_w.as_ptr())).ok()?;
            dlg.Show(Some(owner)).ok()?;
            let item = dlg.GetResult().ok()?;
            let display = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = display.to_string().ok()?;
            CoTaskMemFree(Some(display.0 as *const _));
            Some(PathBuf::from(path))
        })();
        CoUninitialize();
        result
    }
}

/// A Seek+Read slice over an underlying File, allowing zip::ZipArchive to read
/// a ZIP payload appended to the tail of our SFX executable without loading it into RAM.
struct SectionReader {
    file: File,
    start: u64,
    len: u64,
    pos: u64,
}

impl SectionReader {
    fn new(mut file: File, start: u64, len: u64) -> io::Result<Self> {
        file.seek(SeekFrom::Start(start))?;
        Ok(Self {
            file,
            start,
            len,
            pos: 0,
        })
    }
}

impl Read for SectionReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len {
            return Ok(0);
        }
        let max_read = (self.len - self.pos).min(buf.len() as u64) as usize;
        let n = self.file.read(&mut buf[..max_read])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for SectionReader {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let new_pos: i64 = match style {
            SeekFrom::Start(off) => off as i64,
            SeekFrom::End(off) => self.len as i64 + off,
            SeekFrom::Current(off) => self.pos as i64 + off,
        };
        if new_pos < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid seek before section start",
            ));
        }
        let clamped = (new_pos as u64).min(self.len);
        self.file.seek(SeekFrom::Start(self.start + clamped))?;
        self.pos = clamped;
        Ok(self.pos)
    }
}

/// Checks if the current executable has an appended SFX payload footer `[u64 LE offset][b"CRMSFX01"]`.
fn detect_sfx_payload(exe_path: &Path) -> io::Result<Option<(u64, u64)>> {
    let mut f = File::open(exe_path)?;
    let total = f.metadata()?.len();
    if total < 16 {
        return Ok(None);
    }
    f.seek(SeekFrom::Start(total - 16))?;
    let mut footer = [0u8; 16];
    f.read_exact(&mut footer)?;
    if &footer[8..16] != SFX_MAGIC {
        return Ok(None);
    }
    let offset = u64::from_le_bytes(footer[0..8].try_into().unwrap());
    if offset >= total - 16 {
        return Ok(None);
    }
    let payload_len = (total - 16) - offset;
    Ok(Some((offset, payload_len)))
}

pub fn run_installation(cfg: InstallConfig, prog: Arc<Mutex<InstallProgress>>) {
    let set_prog = |pct: f32, msg: String| {
        if let Ok(mut g) = prog.lock() {
            g.percent = pct.clamp(0.0, 1.0);
            g.status = msg;
        }
    };

    let result = (|| -> Result<(), String> {
        set_prog(
            0.03,
            cfg.lang
                .pick("Подготовка папки установки...", "Preparing installation folder...")
                .to_string(),
        );
        fs::create_dir_all(&cfg.install_dir)
            .map_err(|e| format!("Failed to create install folder: {e}"))?;

        let exe_path = std::env::current_exe().map_err(|e| e.to_string())?;
        let sfx = detect_sfx_payload(&exe_path).map_err(|e| e.to_string())?;

        if let Some((offset, payload_len)) = sfx {
            let f = File::open(&exe_path).map_err(|e| e.to_string())?;
            let section = SectionReader::new(f, offset, payload_len).map_err(|e| e.to_string())?;
            let mut archive =
                zip::ZipArchive::new(section).map_err(|e| format!("Invalid installer archive: {e}"))?;

            let count = archive.len().max(1);
            let mut total_uncomp: u64 = 0;
            for i in 0..archive.len() {
                if let Ok(entry) = archive.by_index(i) {
                    total_uncomp += entry.size().max(1);
                }
            }
            let total_uncomp = total_uncomp.max(1);
            let mut extracted_bytes: u64 = 0;

            for i in 0..count {
                let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
                let Some(rel_path) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
                    continue;
                };
                let dest = cfg.install_dir.join(&rel_path);
                let display_name = rel_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| rel_path.to_string_lossy().into_owned());

                if entry.is_dir() {
                    fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
                    continue;
                }
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }

                set_prog(
                    0.05 + 0.82 * (extracted_bytes as f32 / total_uncomp as f32),
                    format!(
                        "{} {}",
                        cfg.lang.pick("Распаковка:", "Extracting:"),
                        display_name
                    ),
                );

                let mut out = File::create(&dest)
                    .map_err(|e| format!("Cannot write {}: {e}", dest.display()))?;
                let mut buf = [0u8; 65536];
                loop {
                    let n = entry.read(&mut buf).map_err(|e| e.to_string())?;
                    if n == 0 {
                        break;
                    }
                    io::Write::write_all(&mut out, &buf[..n]).map_err(|e| e.to_string())?;
                    extracted_bytes += n as u64;
                    if extracted_bytes % (2 * 1024 * 1024) < 65536 {
                        set_prog(
                            0.05 + 0.82 * (extracted_bytes as f32 / total_uncomp as f32),
                            format!(
                                "{} {}",
                                cfg.lang.pick("Распаковка:", "Extracting:"),
                                display_name
                            ),
                        );
                    }
                }
            }

            // Copy ONLY the small setup stub (0..offset) as UninstallCrimson.exe (~600 KB)
            set_prog(
                0.89,
                cfg.lang
                    .pick("Создание деинсталлятора...", "Installing uninstaller...")
                    .to_string(),
            );
            let uninst_path = cfg.install_dir.join("UninstallCrimson.exe");
            let mut src = File::open(&exe_path).map_err(|e| e.to_string())?;
            let mut dst = File::create(&uninst_path).map_err(|e| e.to_string())?;
            let mut remaining = offset;
            let mut buf = [0u8; 65536];
            while remaining > 0 {
                let to_read = remaining.min(buf.len() as u64) as usize;
                let n = src.read(&mut buf[..to_read]).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                io::Write::write_all(&mut dst, &buf[..n]).map_err(|e| e.to_string())?;
                remaining -= n as u64;
            }
        } else {
            // Dev fallback: copy from sibling target/release if running unpacked stub
            let fallback = PathBuf::from(r"F:\Files\Projects\Crimson_Browser\target\release");
            if !fallback.join("crimson-browser.exe").exists() {
                return Err(cfg
                    .lang
                    .pick(
                        "Встроенный архив не найден. Запустите CrimsonBrowserSetup.exe.",
                        "Embedded payload not found. Please run CrimsonBrowserSetup.exe.",
                    )
                    .to_string());
            }
            copy_dev_runtime(&fallback, &cfg.install_dir, cfg.lang, &set_prog)?;
            let _ = fs::copy(&exe_path, cfg.install_dir.join("UninstallCrimson.exe"));
        }

        // Write chosen language & window button style to settings.json (preserving existing fields if present)
        set_prog(
            0.92,
            cfg.lang
                .pick("Сохранение настроек интерфейса...", "Saving interface preferences...")
                .to_string(),
        );
        apply_initial_settings(cfg.lang, cfg.controls_style);

        let browser_exe = cfg.install_dir.join("crimson-browser.exe");

        // Create Windows shortcuts via pure COM IShellLinkW
        if cfg.desktop_shortcut {
            set_prog(
                0.95,
                cfg.lang
                    .pick("Создание ярлыка на рабочем столе...", "Creating Desktop shortcut...")
                    .to_string(),
            );
            if let Some(desktop) = known_folder(&FOLDERID_Desktop) {
                let _ = create_shortcut(
                    &desktop.join("Crimson Browser.lnk"),
                    &browser_exe,
                    &cfg.install_dir,
                    "Crimson Browser",
                );
            }
        }

        if cfg.start_menu_shortcut {
            set_prog(
                0.97,
                cfg.lang
                    .pick("Добавление в меню «Пуск»...", "Adding Start Menu shortcut...")
                    .to_string(),
            );
            if let Some(programs) = known_folder(&FOLDERID_Programs) {
                let _ = create_shortcut(
                    &programs.join("Crimson Browser.lnk"),
                    &browser_exe,
                    &cfg.install_dir,
                    "Crimson Browser",
                );
            }
        }

        // Register in Windows Installed Apps (HKCU Uninstall)
        set_prog(
            0.99,
            cfg.lang
                .pick("Регистрация в Windows...", "Registering in Windows...")
                .to_string(),
        );
        register_uninstall_entry(&cfg.install_dir, &browser_exe);

        set_prog(
            1.0,
            cfg.lang
                .pick("Установка успешно завершена!", "Installation complete!")
                .to_string(),
        );
        Ok(())
    })();

    if let Ok(mut g) = prog.lock() {
        g.done = true;
        if let Err(e) = result {
            g.error = Some(e);
        } else {
            g.percent = 1.0;
        }
    }
}

fn copy_dev_runtime(
    src_dir: &Path,
    dst_dir: &Path,
    lang: Lang,
    set_prog: &dyn Fn(f32, String),
) -> Result<(), String> {
    let entries: Vec<PathBuf> = fs::read_dir(src_dir)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if p.is_dir() {
                return name.eq_ignore_ascii_case("locales");
            }
            let lower = name.to_lowercase();
            lower.ends_with(".exe")
                || lower.ends_with(".dll")
                || lower.ends_with(".pak")
                || lower.ends_with(".dat")
                || lower.ends_with(".bin")
                || lower.ends_with(".json")
        })
        .collect();

    let total = entries.len().max(1);
    for (idx, p) in entries.into_iter().enumerate() {
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        set_prog(
            0.08 + 0.80 * (idx as f32 / total as f32),
            format!("{} {}", lang.pick("Копирование:", "Copying:"), name),
        );
        if p.is_dir() {
            let sub = dst_dir.join(&name);
            fs::create_dir_all(&sub).map_err(|e| e.to_string())?;
            for f in fs::read_dir(&p).map_err(|e| e.to_string())?.flatten() {
                if f.path().is_file() {
                    let _ = fs::copy(f.path(), sub.join(f.file_name()));
                }
            }
        } else {
            fs::copy(&p, dst_dir.join(&name)).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn apply_initial_settings(lang: Lang, controls_style: WindowControlsStyle) {
    let data = browser_data_dir();
    let _ = fs::create_dir_all(&data);
    let path = data.join("settings.json");

    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(mut val) =
            serde_json::from_str::<serde_json::Value>(raw.trim_start_matches('\u{feff}'))
        {
            if let Some(obj) = val.as_object_mut() {
                obj.insert(
                    "language".to_string(),
                    serde_json::Value::String(lang.code().to_string()),
                );
                obj.insert(
                    "window_controls_style".to_string(),
                    serde_json::Value::String(controls_style.code().to_string()),
                );
                // Show Welcome + Import wizard once after installation
                obj.insert(
                    "onboarding_completed".to_string(),
                    serde_json::Value::Bool(false),
                );
                if let Ok(text) = serde_json::to_string_pretty(&val) {
                    let _ = fs::write(&path, text);
                }
                return;
            }
        }
    }

    let dl_dir = known_folder(&FOLDERID_LocalAppData)
        .and_then(|p| p.parent().and_then(|u| u.parent()).map(|h| h.join("Downloads")))
        .unwrap_or_else(|| PathBuf::from("C:\\Downloads"));

    let initial = serde_json::json!({
        "search_engine": "google",
        "homepage": "crimson://newtab",
        "download_dir": dl_dir.to_string_lossy(),
        "adblock_enabled": true,
        "show_bookmarks_bar": false,
        "restore_session": false,
        "do_not_track": true,
        "onboarding_completed": false,
        "language": lang.code(),
        "window_controls_style": controls_style.code(),
        "custom_blocked_domains": [],
        "adblock_whitelisted_hosts": []
    });
    if let Ok(text) = serde_json::to_string_pretty(&initial) {
        let _ = fs::write(&path, text);
    }
}

fn create_shortcut(
    lnk_path: &Path,
    target_exe: &Path,
    work_dir: &Path,
    description: &str,
) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let res = (|| -> Result<(), String> {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.to_string())?;
            let target_w = to_wide(&target_exe.to_string_lossy());
            let dir_w = to_wide(&work_dir.to_string_lossy());
            let desc_w = to_wide(description);
            link.SetPath(PCWSTR(target_w.as_ptr())).map_err(|e| e.to_string())?;
            link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr())).map_err(|e| e.to_string())?;
            link.SetDescription(PCWSTR(desc_w.as_ptr())).map_err(|e| e.to_string())?;
            link.SetIconLocation(PCWSTR(target_w.as_ptr()), 0).map_err(|e| e.to_string())?;

            let pf: IPersistFile = link.cast().map_err(|e| e.to_string())?;
            let lnk_w = to_wide(&lnk_path.to_string_lossy());
            pf.Save(PCWSTR(lnk_w.as_ptr()), true).map_err(|e| e.to_string())?;
            Ok(())
        })();
        CoUninitialize();
        res
    }
}

fn register_uninstall_entry(install_dir: &Path, browser_exe: &Path) {
    let subkey = w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\CrimsonBrowser");
    unsafe {
        let mut hkey = HKEY::default();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey,
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
        .is_err()
        {
            return;
        }
        let set_sz = |name: &str, val: &str| {
            let nw = to_wide(name);
            let vw = to_wide(val);
            let bytes = std::slice::from_raw_parts(vw.as_ptr() as *const u8, vw.len() * 2);
            let _ = RegSetValueExW(hkey, PCWSTR(nw.as_ptr()), None, REG_SZ, Some(bytes));
        };
        let set_dword = |name: &str, val: u32| {
            let nw = to_wide(name);
            let bytes = val.to_le_bytes();
            let _ = RegSetValueExW(hkey, PCWSTR(nw.as_ptr()), None, REG_DWORD, Some(&bytes));
        };

        let uninst = format!(
            "\"{}\" --uninstall",
            install_dir.join("UninstallCrimson.exe").display()
        );
        set_sz("DisplayName", "Crimson Browser");
        set_sz("DisplayVersion", "1.0.0");
        set_sz("Publisher", "Crimson Labs");
        set_sz("DisplayIcon", &format!("{},0", browser_exe.display()));
        set_sz("InstallLocation", &install_dir.to_string_lossy());
        set_sz("UninstallString", &uninst);
        set_dword("NoModify", 1);
        set_dword("NoRepair", 1);

        let _ = RegCloseKey(hkey);
    }
}

pub fn run_uninstall() {
    unsafe {
        let ans = MessageBoxW(
            None,
            w!("Удалить Crimson Browser с этого компьютера?\nRemove Crimson Browser from this PC?"),
            w!("Crimson Browser — Uninstall"),
            MB_YESNO | MB_ICONQUESTION,
        );
        if ans != IDYES {
            return;
        }
    }

    if let Some(desktop) = known_folder(&FOLDERID_Desktop) {
        let _ = fs::remove_file(desktop.join("Crimson Browser.lnk"));
    }
    if let Some(programs) = known_folder(&FOLDERID_Programs) {
        let _ = fs::remove_file(programs.join("Crimson Browser.lnk"));
    }
    unsafe {
        let _ = RegDeleteTreeW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\CrimsonBrowser"),
        );
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let cmd = format!(
                "ping 127.0.0.1 -n 2 > nul & rmdir /s /q \"{}\"",
                dir.display()
            );
            let _ = std::process::Command::new("cmd")
                .args(["/C", &cmd])
                .spawn();
        }
    }

    unsafe {
        MessageBoxW(
            None,
            w!("Crimson Browser успешно удалён.\nCrimson Browser has been uninstalled."),
            w!("Crimson Browser"),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

pub fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}
