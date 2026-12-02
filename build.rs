use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo::rerun-if-changed=assets/crimson.manifest");
    println!("cargo::rerun-if-changed=assets/crimson.ico");
    println!("cargo::rerun-if-changed=assets/crimson_logo.png");
    println!("cargo::rerun-if-env-changed=CEF_PATH");

    #[cfg(target_os = "windows")]
    {
        let mut res = winres::WindowsResource::new();
        res.set_manifest_file("assets/crimson.manifest");
        if Path::new("assets/crimson.ico").exists() {
            res.set_icon("assets/crimson.ico");
        }
        res.set("ProductName", "Crimson Browser");
        res.set("FileDescription", "Crimson Browser (Chromium Engine)");
        res.set("CompanyName", "Crimson Browser");
        if let Err(e) = res.compile() {
            println!("cargo::warning=winres failed: {e}");
        }

        // Automatically deploy Chromium (CEF) runtime files next to crimson-browser.exe
        if let (Ok(out_dir), Ok(profile)) = (std::env::var("OUT_DIR"), std::env::var("PROFILE")) {
            if let Some(target_profile_dir) = find_profile_dir(Path::new(&out_dir), &profile) {
                if let Some(cef_dir) = locate_cef_runtime_dir() {
                    if let Err(e) = sync_cef_runtime(&cef_dir, &target_profile_dir) {
                        println!("cargo::warning=Failed to copy CEF runtime files: {e}");
                    }
                }
            }
        }
    }
}

fn find_profile_dir(out_dir: &Path, profile: &str) -> Option<PathBuf> {
    let mut cur = Some(out_dir);
    while let Some(p) = cur {
        if p.file_name().and_then(|n| n.to_str()) == Some(profile) {
            return Some(p.to_path_buf());
        }
        cur = p.parent();
    }
    None
}

fn locate_cef_runtime_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("DEP_CEF_DLL_WRAPPER_CEF_DIR") {
        let p = PathBuf::from(dir);
        if p.join("libcef.dll").is_file() {
            return Some(p);
        }
    }
    if let Ok(cef_path) = std::env::var("CEF_PATH") {
        let base = PathBuf::from(cef_path);
        if base.join("libcef.dll").is_file() {
            return Some(base);
        }
        if let Ok(entries) = fs::read_dir(&base) {
            for entry in entries.flatten() {
                let candidate = entry.path().join("cef_windows_x86_64");
                if candidate.join("libcef.dll").is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn sync_cef_runtime(cef_dir: &Path, dest_dir: &Path) -> std::io::Result<()> {
    const RUNTIME_FILES: &[&str] = &[
        "libcef.dll",
        "chrome_elf.dll",
        "d3dcompiler_47.dll",
        "dxcompiler.dll",
        "vk_swiftshader.dll",
        "vulkan-1.dll",
        "vk_swiftshader_icd.json",
        "icudtl.dat",
        "v8_context_snapshot.bin",
        "resources.pak",
        "chrome_100_percent.pak",
        "chrome_200_percent.pak",
    ];

    fs::create_dir_all(dest_dir)?;
    for name in RUNTIME_FILES {
        let src = cef_dir.join(name);
        if src.is_file() {
            copy_if_changed(&src, &dest_dir.join(name))?;
        }
    }

    let locales_src = cef_dir.join("locales");
    let locales_dst = dest_dir.join("locales");
    if locales_src.is_dir() {
        fs::create_dir_all(&locales_dst)?;
        for entry in fs::read_dir(&locales_src)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() {
                copy_if_changed(&path, &locales_dst.join(entry.file_name()))?;
            }
        }
    }
    Ok(())
}

fn copy_if_changed(src: &Path, dst: &Path) -> std::io::Result<()> {
    let src_len = fs::metadata(src)?.len();
    if let Ok(dst_meta) = fs::metadata(dst) {
        if dst_meta.len() == src_len {
            return Ok(());
        }
    }
    fs::copy(src, dst)?;
    Ok(())
}
