pub mod canvas;
pub mod context_menu;
pub mod downloads_island;
pub mod omnibox_popup;
pub mod shield_island;
pub mod shell;
pub mod theme;

use windows::Win32::UI::WindowsAndMessaging::WM_APP;

pub const WM_CRIMSON_EVENT: u32 = WM_APP + 101;
pub const WM_CRIMSON_COMMAND: u32 = WM_APP + 102;
