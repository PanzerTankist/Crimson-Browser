use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=../assets/crimson.ico");
    println!("cargo:rerun-if-changed=../assets/crimson.manifest");
    println!("cargo:rerun-if-changed=../assets/crimson_logo.png");

    let manifest = PathBuf::from("../assets/crimson.manifest");
    let icon = PathBuf::from("../assets/crimson.ico");

    let mut res = winresource::WindowsResource::new();
    if manifest.exists() {
        res.set_manifest_file(manifest.to_string_lossy().as_ref());
    }
    if icon.exists() {
        res.set_icon(icon.to_string_lossy().as_ref());
    }
    res.set("ProductName", "Crimson Browser Setup");
    res.set("FileDescription", "Crimson Browser Installer (Chromium 158)");
    res.set("CompanyName", "Crimson Labs");
    res.set("LegalCopyright", "Copyright (c) Crimson Labs");
    res.set("FileVersion", "1.0.0.0");
    res.set("ProductVersion", "1.0.0.0");
    let _ = res.compile();
}
