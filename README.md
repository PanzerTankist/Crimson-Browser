<div align="center">

<img src="assets/crimson_logo.png" width="112" alt="Crimson Browser logo" />

# Crimson Browser

**A fast, private, native Windows browser built in Rust — powered by real Chromium 158, with zero WebView2.**

[![Download Latest](https://img.shields.io/badge/Download-CrimsonBrowserSetup.exe-e11d48?style=for-the-badge&logo=windows&logoColor=white)](https://github.com/PanzerTankist/Crimson-Browser/releases/latest/download/CrimsonBrowserSetup.exe)
[![GitHub Release](https://img.shields.io/github/v/release/PanzerTankist/Crimson-Browser?style=for-the-badge&color=be123c&label=Version)](https://github.com/PanzerTankist/Crimson-Browser/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/PanzerTankist/Crimson-Browser/total?style=for-the-badge&color=9f1239)](https://github.com/PanzerTankist/Crimson-Browser/releases)

![Rust](https://img.shields.io/badge/Rust-2021-18181b?style=flat-square&logo=rust&logoColor=f43f5e)
![Chromium](https://img.shields.io/badge/Chromium-158%20(CEF)-18181b?style=flat-square&logo=googlechrome&logoColor=fb7185)
![Platform](https://img.shields.io/badge/Windows-10%20%7C%2011%20x64-18181b?style=flat-square&logo=windows&logoColor=fda4af)
![Privacy](https://img.shields.io/badge/Telemetry-Zero-18181b?style=flat-square&logo=shield&logoColor=e11d48)

[Website](https://crimson-browser.archiartix2.workers.dev/) · [Download](https://github.com/PanzerTankist/Crimson-Browser/releases/latest/download/CrimsonBrowserSetup.exe) · [Releases](https://github.com/PanzerTankist/Crimson-Browser/releases) · [На русском](#-на-русском)

<br />

<img src="assets/screenshots/hero-splitview.png" width="880" alt="Crimson Browser — Split View and New Tab" />

</div>

---

## Highlights

<table>
  <tr>
    <td width="50%" valign="top">
      <h3>Real Chromium 158, Native Rust UI</h3>
      Full GPU acceleration, WebGL, DevTools, and modern web standards via CEF wrapped in a lightweight Win32 shell written in Rust — <b>zero WebView2</b>, zero Electron overhead.
    </td>
    <td width="50%" valign="top">
      <h3>Split View &amp; Quick Screenshots</h3>
      Open two tabs side-by-side in one window (<code>Ctrl+Shift+S</code>) with a draggable Crimson divider, or capture the current page straight to Downloads &amp; clipboard in one click (<code>Ctrl+Shift+P</code>).
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>Native Chrome Extensions</h3>
      Manifest V2 &amp; V3 extensions run natively in Chromium. Install from a folder, <code>.crx</code> / <code>.zip</code>, or directly from the Chrome Web Store with one click.
    </td>
    <td width="50%" valign="top">
      <h3>Crimson Shield &amp; Incognito</h3>
      Built-in ad &amp; tracker blocker with a floating counter island and per-site whitelist, plus an in-memory Amethyst Incognito mode (<code>Ctrl+Shift+N</code>) that leaves nothing on disk.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>Customizable Obsidian Interface</h3>
      60 FPS custom-rendered chrome, 4 live Canvas themes, Windows or macOS window buttons, and a customizable quick-access toolbar (right-click any toolbar button to pin or unpin).
    </td>
    <td width="50%" valign="top">
      <h3>Seamless Import &amp; Password Vault</h3>
      Pull bookmarks, history, passwords, cookies, and extensions from Chrome, Edge, Yandex, Brave, Opera / GX, Vivaldi, and Firefox into a local DPAPI-encrypted password manager.
    </td>
  </tr>
</table>

<details>
<summary><b>More screenshots</b> (Welcome, Extensions, Import, Incognito)</summary>
<br />

| Welcome Screen | Extensions |
| :---: | :---: |
| <img src="assets/screenshots/welcome.png" alt="Welcome screen" /> | <img src="assets/screenshots/extensions.png" alt="Extensions" /> |

| Browser Import | In-Memory Incognito |
| :---: | :---: |
| <img src="assets/screenshots/import.png" alt="Import" /> | <img src="assets/screenshots/incognito.png" alt="Incognito" /> |

</details>

---

## Installation

1. Download **[CrimsonBrowserSetup.exe](https://github.com/PanzerTankist/Crimson-Browser/releases/latest/download/CrimsonBrowserSetup.exe)** (Windows 10/11 x64, ~191 MB).
2. Run the native Rust installer — pick your language (`English` / `Русский`), window button style (`Windows` or `macOS`), and shortcuts.
3. No administrator rights required (per-user install). Uninstall cleanly anytime from **Windows Settings → Installed apps**.

> [!NOTE]
> Because the executable is not code-signed, Windows SmartScreen may show a warning on first launch. Click **More info → Run anyway** to proceed.

---

## Moving from Another Browser

On first launch, the Welcome Wizard offers a one-step import, or you can open `crimson://import` anytime.

- **Supported browsers:** Chrome, Edge, Yandex Browser, Brave, Vivaldi, Opera / Opera GX, and Firefox.
- **Supported data:** Bookmarks, history, passwords, cookies, and extensions *(Firefox imports bookmarks, history, and cookies)*.

> [!TIP]
> Close your previous browser before importing so its cookie and login databases aren't locked.
> Chrome 127+ and Edge 130+ protect some entries with app-bound encryption (`v20`) that Windows restricts to the original browser — any skipped entries are clearly reported in the summary.

---

## Keyboard Shortcuts & Internal Pages

<details open>
<summary><b>Keyboard Shortcuts</b></summary>
<br />

| Shortcut | Action | Shortcut | Action |
| :--- | :--- | :--- | :--- |
| `Ctrl+T` / `Ctrl+W` | New / close tab | `Ctrl+Shift+S` | Toggle Split View |
| `Ctrl+Shift+T` | Reopen closed tab | `Ctrl+Shift+P` | Quick page screenshot |
| `Ctrl+Tab`, `Ctrl+1…9` | Switch tabs | `Ctrl+Shift+N` | In-memory Incognito window |
| `Ctrl+L` / `Alt+D` | Focus address bar | `Ctrl+Shift+B` | Toggle bookmarks bar |
| `Ctrl+D` | Bookmark page | `Ctrl+F` | Find in page |
| `Ctrl+H` / `Ctrl+J` | History / Downloads | `F12` | Chromium DevTools |
| `Ctrl+M` | Mute / unmute tab | `Ctrl+,` | Settings |

</details>

<details>
<summary><b>Built-in <code>crimson://</code> Pages</b></summary>
<br />

| URL | Description |
| :--- | :--- |
| `crimson://newtab` | Home page with 4 live Canvas themes & quick dials |
| `crimson://settings` | Appearance, toolbar button pins, Shield, privacy & language |
| `crimson://extensions` | Manage installed extensions & load unpacked / `.crx` / `.zip` |
| `crimson://import` | Import data from other installed browsers |
| `crimson://passwords` | DPAPI-encrypted local password vault |
| `crimson://history` | Searchable browsing history |
| `crimson://downloads` | Download manager |

</details>

---

## Build from Source

**Requirements:** Windows 10/11 x64, [Rust](https://rustup.rs) (`stable`, MSVC toolchain), Visual Studio 2022 Build Tools (Desktop C++), CMake, and Ninja.

```powershell
git clone https://github.com/PanzerTankist/Crimson-Browser.git
cd Crimson-Browser

.\scripts\build.ps1 -Release -Run      # build and launch the browser
.\scripts\build_installer.ps1          # package dist\CrimsonBrowserSetup.exe
```

The first build automatically fetches the required CEF binaries (~300 MB) into `cef-cache/`.

```text
Crimson-Browser/
├── src/          # Native Win32 UI, CEF engine, extensions, importer, password vault
├── installer/    # Standalone Rust SFX installer
├── website/      # Landing page (single-file HTML)
├── docs/         # GitHub Pages mirror of the landing page
├── assets/       # App icon, logo, manifest, and screenshots
└── scripts/      # PowerShell build and packaging scripts
```

---

## Privacy & License

- **100% Local:** No telemetry, no analytics, no accounts, no cloud sync. All profile data lives locally in `%LOCALAPPDATA%\CrimsonBrowser`.
- **Encrypted Vault:** Saved passwords are encrypted with Windows DPAPI tied to your local Windows account.
- **Contributions:** Issues and pull requests are welcome — feel free to open an issue first for larger changes.
- **License:** Chromium and CEF are distributed under their respective BSD-style licenses.

---

## 🇷🇺 На русском

**Crimson Browser** — быстрый и приватный браузер для Windows на **Rust** с настоящим движком **Chromium 158 (CEF)**, полностью без WebView2.

### Главные возможности
- **Настоящий Chromium 158 + нативный UI на Rust** — GPU-ускорение, WebGL, DevTools и плавный интерфейс в 60 FPS с 4 живыми Canvas-темами.
- **Split View (`Ctrl+Shift+S`) и быстрый скриншот (`Ctrl+Shift+P`)** — две вкладки рядом в одном окне с перетаскиваемым разделителем и мгновенный скриншот страницы в «Загрузки» + буфер обмена.
- **Настраиваемая панель инструментов** — нажмите ПКМ по любой кнопке справа, чтобы открепить лишние или вернуть их обратно (также доступно в `crimson://settings`).
- **Нативные расширения Chrome (MV2/MV3)** — установка из папки, `.crx` / `.zip` или в 1 клик прямо из Chrome Web Store.
- **Crimson Shield и Инкогнито** — встроенный блокировщик рекламы и трекеров + режим Инкогнито (`Ctrl+Shift+N`), работающий только в оперативной памяти.
- **Перенос данных (`crimson://import`) и менеджер паролей (`crimson://passwords`)** — импорт закладок, истории, паролей, cookies и расширений из Chrome, Edge, Яндекс Браузера, Brave, Opera / GX, Vivaldi и Firefox; шифрование паролей через Windows DPAPI.
- **Стиль кнопок Windows или macOS** — выбирается в установщике и в настройках; полная локализация на русский и английский.

### Установка
1. Скачайте **[CrimsonBrowserSetup.exe](https://github.com/PanzerTankist/Crimson-Browser/releases/latest/download/CrimsonBrowserSetup.exe)** (~191 МБ).
2. Запустите установщик — права администратора не требуются.
3. Если Windows SmartScreen покажет предупреждение о неподписанном файле, нажмите **«Подробнее» → «Выполнить в любом случае»**.

### Сборка из исходников
Потребуются Windows 10/11 x64, Rust (MSVC), Visual Studio 2022 Build Tools (C++), CMake и Ninja:

```powershell
.\scripts\build.ps1 -Release -Run      # сборка и запуск браузера
.\scripts\build_installer.ps1          # сборка установщика dist\CrimsonBrowserSetup.exe
```
