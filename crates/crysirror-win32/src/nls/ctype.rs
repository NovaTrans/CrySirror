// SPDX-License-Identifier: MPL-2.0
//! GetStringTypeW character classification from Unicode properties.
use unicode_bidi::{BidiClass as B, bidi_class};
use unicode_general_category::{GeneralCategory as G, get_general_category};

pub const CT_CTYPE1: u32 = 1;
pub const CT_CTYPE2: u32 = 2;
pub const CT_CTYPE3: u32 = 4;

fn ctype1(u: u16) -> u16 {
    let Some(c) = char::from_u32(u.into()) else {
        return 0;
    };
    let mut t = 0;
    match get_general_category(c) {
        G::UppercaseLetter => t |= 0x1 | 0x100,
        G::LowercaseLetter => t |= 0x2 | 0x100,
        G::TitlecaseLetter | G::ModifierLetter | G::OtherLetter => t |= 0x100,
        G::DecimalNumber => t |= 0x4,
        G::SpaceSeparator => t |= 0x8 | 0x40,
        G::Control => t |= 0x20,
        G::ConnectorPunctuation | G::DashPunctuation | G::OpenPunctuation | G::ClosePunctuation
        | G::InitialPunctuation | G::FinalPunctuation | G::OtherPunctuation | G::MathSymbol
        | G::CurrencySymbol | G::ModifierSymbol | G::OtherSymbol => t |= 0x10,
        _ => {}
    }
    match u {
        9 => t |= 0x8 | 0x40,
        10..=13 | 0x85 => t |= 0x8,
        0x2028 | 0x2029 => t |= 0x8,
        _ => {}
    }
    if matches!(u, 0x30..=0x39 | 0x41..=0x46 | 0x61..=0x66 | 0xff10..=0xff19 | 0xff21..=0xff26 | 0xff41..=0xff46) {
        t |= 0x80;
    }
    if get_general_category(c) != G::Unassigned {
        t |= 0x200;
    }
    t
}

fn ctype2(u: u16) -> u16 {
    let Some(c) = char::from_u32(u.into()) else {
        return 0;
    };
    match bidi_class(c) {
        B::L | B::LRE | B::LRO | B::LRI => 1,
        B::R | B::AL | B::RLE | B::RLO | B::RLI => 2,
        B::EN => 3,
        B::ES => 4,
        B::ET => 5,
        B::AN => 6,
        B::CS => 7,
        B::B => 8,
        B::S => 9,
        B::WS => 10,
        B::ON => 11,
        _ => 0,
    }
}

fn ctype3(u: u16) -> u16 {
    let mut t = 0;
    match u {
        0xd800..=0xdbff => return 0x800,
        0xdc00..=0xdfff => return 0x1000,
        _ => {}
    }
    let Some(c) = char::from_u32(u.into()) else {
        return 0;
    };
    let cat = get_general_category(c);
    if matches!(cat, G::NonspacingMark | G::EnclosingMark) {
        t |= 0x1;
    }
    if matches!(cat, G::ModifierSymbol) || (0x300..=0x36f).contains(&u) || matches!(u, 0x3099..=0x309c) {
        t |= 0x2;
    }
    if matches!(cat, G::SpacingMark) && !(0x3000..=0x30ff).contains(&u) {
        t |= 0x4;
    }
    if matches!(cat, G::MathSymbol | G::CurrencySymbol | G::ModifierSymbol | G::OtherSymbol) {
        t |= 0x8;
    }
    if (0x30a1..=0x30fa).contains(&u) || (0xff66..=0xff9d).contains(&u) || matches!(u, 0x30fd | 0x30fe) {
        t |= 0x10;
    }
    if (0x3041..=0x3096).contains(&u) || matches!(u, 0x309d | 0x309e) {
        t |= 0x20;
    }
    if (0xff61..=0xffdc).contains(&u) || (0xffe8..=0xffee).contains(&u) || (0x20..=0x7e).contains(&u) {
        t |= 0x40;
    }
    if (0xff01..=0xff60).contains(&u) || (0xffe0..=0xffe6).contains(&u) || (0x3000..=0x30ff).contains(&u)
        || (0x4e00..=0x9fff).contains(&u) || (0x3400..=0x4dbf).contains(&u) || (0xf900..=0xfaff).contains(&u)
    {
        t |= 0x80;
    }
    if (0x4e00..=0x9fff).contains(&u) || (0x3400..=0x4dbf).contains(&u) || (0xf900..=0xfaff).contains(&u)
        || matches!(u, 0x3005..=0x3007)
    {
        t |= 0x100;
    }
    if u == 0x640 {
        t |= 0x200;
    }
    if matches!(u, 0x30fc | 0xff70 | 0x3005) {
        t |= 0x400;
    }
    if matches!(cat, G::UppercaseLetter | G::LowercaseLetter | G::TitlecaseLetter | G::ModifierLetter | G::OtherLetter) {
        t |= 0x8000;
    }
    t
}

/// One classification word per UTF-16 unit; None for an invalid info type.
pub fn string_type(info: u32, units: &[u16]) -> Option<Vec<u16>> {
    let f = match info {
        CT_CTYPE1 => ctype1,
        CT_CTYPE2 => ctype2,
        CT_CTYPE3 => ctype3,
        _ => return None,
    };
    Some(units.iter().map(|&u| f(u)).collect())
}
