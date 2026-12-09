// SPDX-License-Identifier: MPL-2.0
//! Windows 10 defaults at 96 DPI for system metrics, frame geometry and the
//! classic system colors. Screen sizes come from the host display.
pub const CAPTION: i32 = 23;
pub const FIXED_FRAME: i32 = 3;
pub const SIZE_FRAME: i32 = 4;
pub const PADDED_BORDER: i32 = 4;
pub const MENU: i32 = 20;

pub const WS_BORDER: u32 = 0x0080_0000;
pub const WS_DLGFRAME: u32 = 0x0040_0000;
pub const WS_CAPTION: u32 = 0x00c0_0000;
pub const WS_THICKFRAME: u32 = 0x0004_0000;
pub const WS_CHILD: u32 = 0x4000_0000;
pub const WS_VISIBLE: u32 = 0x1000_0000;
pub const WS_DISABLED: u32 = 0x0800_0000;
pub const WS_EX_TOPMOST: u32 = 0x0000_0008;
pub const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
pub const WS_MINIMIZE: u32 = 0x2000_0000;
pub const WS_MAXIMIZE: u32 = 0x0100_0000;
pub const WS_EX_DLGMODALFRAME: u32 = 0x1;
pub const WS_EX_TOOLWINDOW: u32 = 0x80;
pub const WS_EX_CLIENTEDGE: u32 = 0x200;
pub const WS_EX_STATICEDGE: u32 = 0x2_0000;

/// AdjustWindowRectEx frame insets [left, top, right, bottom].
pub fn frame(style: u32, ex: u32, menu: bool) -> [i32; 4] {
    let mut n = if style & WS_THICKFRAME != 0 {
        SIZE_FRAME + PADDED_BORDER
    } else if style & WS_DLGFRAME != 0 || ex & WS_EX_DLGMODALFRAME != 0 {
        FIXED_FRAME
    } else if style & WS_BORDER != 0 {
        1
    } else {
        0
    };
    if ex & WS_EX_CLIENTEDGE != 0 {
        n += 2;
    }
    if ex & WS_EX_STATICEDGE != 0 {
        n += 1;
    }
    let mut top = n;
    if style & WS_CAPTION == WS_CAPTION {
        top += if ex & WS_EX_TOOLWINDOW != 0 { 17 } else { CAPTION };
    }
    if menu {
        top += MENU;
    }
    [n, top, n, n]
}

/// GetSystemMetrics for the guest's single monitor.
pub fn system_metric(index: u32, screen: [u32; 2], work: [i32; 4]) -> i32 {
    let (w, h) = (screen[0] as i32, screen[1] as i32);
    match index {
        0 | 78 | 16 => if index == 16 { work[2] - work[0] } else { w },
        1 | 79 => h,
        17 => work[3] - work[1] - CAPTION,
        2 | 3 => 17,  // SM_CXVSCROLL, SM_CYHSCROLL
        4 => CAPTION,
        5 | 6 => 1,   // SM_CXBORDER, SM_CYBORDER
        7 | 8 => FIXED_FRAME,
        9 | 10 => 17, // thumb sizes
        11 | 12 => 32, // SM_CXICON
        13 | 14 => 32, // SM_CXCURSOR
        15 => 19,
        19 => 1,      // SM_MOUSEPRESENT
        20 | 21 => 17,
        22 => 0,      // SM_DEBUG
        23 => 0,      // SM_SWAPBUTTON
        28 => 136,    // SM_CXMIN
        29 => 39,
        30 => 36,     // SM_CXSIZE
        31 => 22,
        32 | 33 => SIZE_FRAME,
        34 => 136,
        35 => 39,
        36 | 37 => 4, // double-click rectangle
        38 => 75,     // SM_CXICONSPACING
        39 => 75,
        40 => 0,      // SM_MENUDROPALIGNMENT
        41 => 0,      // SM_PENWINDOWS
        42 => 1,      // SM_DBCSENABLED (Japanese guest)
        43 => 5,      // SM_CMOUSEBUTTONS
        44 => 0,      // SM_SECURE
        45 | 46 => 2, // SM_CXEDGE
        47 | 48 => 2,
        49 | 50 => 16, // SM_CXSMICON
        51 => 17,
        52 | 53 => 17, // SM_CXSMSIZE
        54 | 55 => 19, // SM_CXMENUSIZE
        56 => 8,      // SM_ARRANGE
        57 | 58 => 160, // minimized size
        59 => w + 2 * (SIZE_FRAME + PADDED_BORDER),
        60 => h + 2 * (SIZE_FRAME + PADDED_BORDER),
        61 => work[2] - work[0] + 2 * (SIZE_FRAME + PADDED_BORDER),
        62 => work[3] - work[1] + 2 * (SIZE_FRAME + PADDED_BORDER),
        63 => 3,      // SM_NETWORK
        67 => 0,      // SM_CLEANBOOT
        68 | 69 => 4, // SM_CXDRAG
        70 => 0,      // SM_SHOWSOUNDS
        71 | 72 => 13, // SM_CXMENUCHECK
        73 => 0,      // SM_SLOWMACHINE
        74 => 0,      // SM_MIDEASTENABLED
        75 => 1,      // SM_MOUSEWHEELPRESENT
        76 | 77 => 0, // virtual screen origin
        80 => 1,      // SM_CMONITORS
        81 => 1,      // SM_SAMEDISPLAYFORMAT
        82 => 1,      // SM_IMMENABLED
        83 | 84 => 2, // SM_CXFOCUSBORDER
        86 => 0,      // SM_TABLETPC
        87 => 0,      // SM_MEDIACENTER
        88 => 0,      // SM_STARTER
        89 => 0,      // SM_SERVERR2
        91 => 0,      // SM_MOUSEHORIZONTALWHEELPRESENT
        92 => PADDED_BORDER,
        94 => 0,      // SM_DIGITIZER
        95 => 0,      // SM_MAXIMUMTOUCHES
        0x1000 => 0,  // SM_REMOTESESSION
        0x2000 => 0,  // SM_SHUTTINGDOWN
        0x2001 => 0,  // SM_REMOTECONTROL
        0x2003 => 1,  // SM_CONVERTIBLESLATEMODE
        0x2004 => 0,  // SM_SYSTEMDOCKED
        _ => 0,
    }
}

/// GetSysColor as COLORREF (0x00BBGGRR), Windows 10 defaults.
pub fn sys_color(index: u32) -> u32 {
    const COLORS: [u32; 31] = [
        0xc8c8c8, 0x000000, 0xd1b499, 0xdbcdbf, 0xf0f0f0, 0xffffff, 0x646464, 0x000000,
        0x000000, 0x000000, 0xb4b4b4, 0xfcf7f4, 0xababab, 0xd77800, 0xffffff, 0xf0f0f0,
        0xa0a0a0, 0x6d6d6d, 0x000000, 0x000000, 0xffffff, 0x696969, 0xe3e3e3, 0x000000,
        0xe1ffff, 0x000000, 0xcc6600, 0xead1b9, 0xf2e4d7, 0xff9933, 0xf0f0f0,
    ];
    COLORS.get(index as usize).copied().unwrap_or(0)
}
