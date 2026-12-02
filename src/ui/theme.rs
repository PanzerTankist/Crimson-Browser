use windows::Win32::Foundation::COLORREF;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    pub const fn to_colorref(self) -> COLORREF {
        COLORREF((self.r as u32) | ((self.g as u32) << 8) | ((self.b as u32) << 16))
    }

    pub const fn to_bgra_u32(self) -> u32 {
        (self.b as u32) | ((self.g as u32) << 8) | ((self.r as u32) << 16) | ((self.a as u32) << 24)
    }
}

// Crimson Obsidian Velvet Palette (rich deep wine-obsidian + luminous ruby accents)
pub const BG_FRAME_TOP: Rgba = Rgba::rgb(19, 10, 15);       // #130A0F
pub const BG_FRAME_BOT: Rgba = Rgba::rgb(26, 13, 20);       // #1A0D14
pub const BG_TOOLBAR_TOP: Rgba = Rgba::rgb(27, 14, 21);     // #1B0E15
pub const BG_TOOLBAR_BOT: Rgba = Rgba::rgb(22, 11, 17);     // #160B11

pub const BG_TAB_ACTIVE_TOP: Rgba = Rgba::rgb(52, 22, 36);  // #341624
pub const BG_TAB_ACTIVE_BOT: Rgba = Rgba::rgb(37, 17, 27);  // #25111B
pub const BG_TAB_HOVER: Rgba = Rgba::new(255, 210, 225, 18);
pub const BG_TAB_BORDER: Rgba = Rgba::new(244, 63, 94, 95);

pub const BG_OMNIBOX: Rgba = Rgba::rgb(14, 8, 12);          // #0E080C
pub const BG_OMNIBOX_HOVER: Rgba = Rgba::rgb(17, 10, 14);
pub const BORDER_OMNIBOX: Rgba = Rgba::new(255, 180, 200, 36);
pub const BORDER_OMNIBOX_FOCUS: Rgba = Rgba::rgb(225, 29, 72); // #E11D48

pub const BG_BOOKMARKS: Rgba = Rgba::rgb(20, 10, 16);
pub const BG_FINDBAR: Rgba = Rgba::rgb(24, 12, 18);

pub const BG_BTN_HOVER: Rgba = Rgba::new(255, 205, 220, 24);
pub const BG_BTN_CLOSE_HOVER: Rgba = Rgba::rgb(225, 29, 72);
pub const BG_SHIELD_ON: Rgba = Rgba::new(225, 29, 72, 42);

pub const BORDER_HAIRLINE: Rgba = Rgba::new(255, 190, 210, 22);

pub const ACCENT_CRIMSON: Rgba = Rgba::rgb(225, 29, 72);    // #E11D48
pub const ACCENT_BRIGHT: Rgba = Rgba::rgb(244, 63, 94);     // #F43F5E
pub const ACCENT_GLOW: Rgba = Rgba::rgb(251, 113, 133);     // #FB7185
pub const ACCENT_DEEP: Rgba = Rgba::rgb(159, 18, 57);       // #9F1239

pub const TEXT_PRIMARY: Rgba = Rgba::rgb(248, 239, 243);
pub const TEXT_SECONDARY: Rgba = Rgba::rgb(198, 174, 185);
pub const TEXT_MUTED: Rgba = Rgba::rgb(142, 118, 130);
pub const TEXT_DISABLED: Rgba = Rgba::rgb(82, 66, 74);

pub const SEC_HTTPS: Rgba = Rgba::rgb(52, 211, 153);
pub const SEC_WARN: Rgba = Rgba::rgb(251, 191, 36);

// Ultra-clean compact logical dimensions (at 96 DPI)
pub const TAB_BAR_H: i32 = 40;
pub const TOOLBAR_H: i32 = 42;
pub const BOOKMARKS_BAR_H: i32 = 30;
pub const FIND_BAR_H: i32 = 38;
