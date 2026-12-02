<div align="center">

<img src="assets/crimson_logo.png" width="120" alt="Crimson Browser logo">

# Crimson Browser

**A fast, private, native browser written in Rust — powered by real Chromium 158, with zero WebView2.**

[![Download](https://img.shields.io/badge/Download-CrimsonBrowserSetup.exe-e11d48?style=for-the-badge&logo=windows&logoColor=white)](https://github.com/PanzerTankist/Crimson-Browser/releases/download/v1.0.0/CrimsonBrowserSetup.exe)
[![Release](https://img.shields.io/github/v/release/PanzerTankist/Crimson-Browser?style=for-the-badge&color=be123c)](https://github.com/PanzerTankist/Crimson-Browser/releases)
![Rust](https://img.shields.io/badge/Rust-2021-f43f5e?style=for-the-badge&logo=rust&logoColor=white)
![Chromium](https://img.shields.io/badge/Chromium-158-fb7185?style=for-the-badge&logo=googlechrome&logoColor=white)
![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-9f1239?style=for-the-badge&logo=windows&logoColor=white)

[🌐 Website](https://panzertankist.github.io/Crimson-Browser/) · [⬇️ Download](https://github.com/PanzerTankist/Crimson-Browser/releases/download/v1.0.0/CrimsonBrowserSetup.exe) · [🇷🇺 Русская версия](#-на-русском)

<img src="assets/screenshots/browser.png" alt="Crimson Browser" width="900">

</div>

---

## ✨ Features

| | |
|---|---|
| ⚡ **Real Chromium 158 (CEF)** | GPU acceleration, WebGL, DevTools, modern JS/CSS — native Win32 shell in Rust, **no WebView2**. |
| 🎨 **Crimson Obsidian UI** | Custom anti-aliased chrome at 60 FPS, smooth animations, 4 live Canvas themes on the home page. |
| 🛡️ **Crimson Shield** | Built-in ad & tracker blocker with a floating island, live counters and per-site whitelist. |
| 🕶️ **In-memory Incognito** | `Ctrl+Shift+N` — a separate amethyst-themed window that never touches the disk. |
| 🧩 **Extensions** | Install from a folder, `.crx` / `.zip`, or the Chrome Web Store. Manifest V2 & V3: content scripts, CSS, DNR rules, popup/options pages, `chrome.storage`. |
| ⇄ **Import from other browsers** | Bookmarks, history, passwords, cookies and extensions from Chrome, Edge, Yandex, Brave, Vivaldi, Opera / Opera GX and Firefox. |
| 🔑 **Password manager** | Vault encrypted with Windows DPAPI, origin-matched autofill and a "save password" prompt. |
| 🧭 **Smart Omnibox & tabs** | Suggestions from tabs, bookmarks and history; real favicons; drag & drop, pinning, 1-click mute. |
| 🖼️ **Custom context menu** | Dark Crimson menu with **Copy image** and **Copy image as…** (PNG / JPEG). |
| 🪟 **Windows or macOS buttons** | Right-side Windows controls or left-side macOS traffic lights — in the browser **and** the installer. |
| 🌍 **English / Русский** | Full localization, selectable at first launch and in Settings. |
| 📦 **Native installer** | Single-file Rust installer: language, window-button style, shortcuts, install folder, clean uninstall. |

<details>
<summary>📸 More screenshots</summary>

<img src="assets/screenshots/welcome.png" width="780" alt="Welcome screen">
<img src="assets/screenshots/extensions.png" width="780" alt="Extensions">
<img src="assets/screenshots/import.png" width="780" alt="Import">
<img src="assets/screenshots/incognito.png" width="780" alt="Incognito">

</details>

## 📥 Install

1. Download **[CrimsonBrowserSetup.exe](https://github.com/PanzerTankist/Crimson-Browser/releases/download/v1.0.0/CrimsonBrowserSetup.exe)** (~190 MB).
2. Run it, pick your language, window-button style and shortcuts.
3. Done — no admin rights required (per-user install). Uninstall any time from *Windows → Installed apps*.

> Windows SmartScreen may warn about an unsigned app: click **More info → Run anyway**.

## 🔄 Moving from another browser

Open `crimson://import`, choose a browser profile, tick what you need and press **Import**.

- Close the source browser first so its cookie database isn't locked.
- Chrome 127+ / Edge 130+ protect part of their passwords and cookies with app-bound encryption (`v20`). Windows only lets that browser read them, so those items are skipped and listed in the report.
- Firefox: bookmarks, history and cookies are imported (not passwords or extensions).

## ⌨️ Shortcuts

| Shortcut | Action | Shortcut | Action |
|---|---|---|---|
| `Ctrl+T` / `Ctrl+W` | New / close tab | `Ctrl+Shift+N` | Incognito window |
| `Ctrl+Shift+T` | Reopen closed tab | `Ctrl+L` / `Alt+D` | Focus address bar |
| `Ctrl+Tab`, `Ctrl+1…9` | Switch tabs | `Ctrl+F` | Find in page |
| `Ctrl+D` | Bookmark page | `Ctrl+Shift+B` | Bookmarks bar |
| `Ctrl+H` / `Ctrl+J` | History / Downloads | `F12` | DevTools |
| `Ctrl+M` | Mute tab | `Ctrl+,` | Settings |

## 🛠️ Build from source

Requirements: Windows 10/11 x64, [Rust](https://rustup.rs) (stable, MSVC), Visual Studio 2022 Build Tools (C++), CMake + Ninja.

```powershell
git clone https://github.com/PanzerTankist/Crimson-Browser.git
cd Crimson-Browser

.\scripts\build.ps1 -Release -Run      # build & launch the browser
.\scripts\build_installer.ps1          # build dist\CrimsonBrowserSetup.exe
```

The first build downloads the CEF binaries (~300 MB) into `cef-cache/`.

```
src/            browser: CEF engine, native UI, extensions, importer, password vault
installer/      standalone Rust SFX installer
website/        landing page (single index.html)
docs/           copy of the landing page served by GitHub Pages
assets/         logo and screenshots
scripts/        build scripts
```

## 🔐 Privacy

No telemetry, no accounts, no cloud. Everything is stored locally in `%LOCALAPPDATA%\CrimsonBrowser`. Saved passwords are encrypted with Windows DPAPI for your user account.

## 🤝 Contributing

Issues and pull requests are welcome. Please open an issue first for large changes.

## 📄 License

Add your license here (for example MIT). Chromium and CEF are distributed under their own BSD-style licenses.

---

## 🇷🇺 На русском

**Crimson Browser** — быстрый и приватный браузер на **Rust** с настоящим движком **Chromium 158** (CEF), без WebView2.

**Возможности:** живой интерфейс на 60 FPS, блокировщик рекламы Crimson Shield, Инкогнито только в памяти, расширения Chrome (MV2/MV3, `.crx`, `.zip`, Chrome Web Store), перенос закладок, истории, паролей, cookies и расширений из Chrome / Edge / Яндекс / Brave / Opera / Firefox, менеджер паролей на Windows DPAPI, свои контекстные меню, кнопки окна Windows или macOS, русский и английский язык, собственный установщик.

**Установка:** скачайте [CrimsonBrowserSetup.exe](https://github.com/PanzerTankist/Crimson-Browser/releases/download/v1.0.0/CrimsonBrowserSetup.exe), запустите и выберите язык, стиль кнопок и ярлыки. Права администратора не нужны. Если SmartScreen предупреждает — «Подробнее → Выполнить в любом случае».

**Перенос данных:** откройте `crimson://import`, выберите профиль браузера и нужные данные. Предварительно закройте исходный браузер. Часть паролей и cookies Chrome 127+ / Edge 130+ защищена шифрованием, привязанным к самому браузеру, — они пропускаются и показываются в отчёте.

**Сборка:** `.\scripts\build.ps1 -Release -Run` и `.\scripts\build_installer.ps1` (нужны Rust, VS 2022 Build Tools, CMake, Ninja).
