// SPDX-License-Identifier: MPL-2.0
use crysirror_win32::nls::{collate, convert, ctype, locale};

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

#[test]
fn code_pages_round_trip_and_report_defaults() {
    assert_eq!(convert::multi_byte_to_wide(1252, 0, &[0x80]).unwrap(), [0x20ac]);
    assert_eq!(convert::multi_byte_to_wide(950, 0, &[0xa4, 0x40]).unwrap(), [0x4e00]);
    assert_eq!(convert::multi_byte_to_wide(949, 0, &[0xb0, 0xa1]).unwrap(), [0xac00]);
    let n = convert::wide_to_multi_byte(1252, 0, &w("日"), None, true).unwrap();
    assert_eq!((n.bytes.as_slice(), n.used_default), (&b"?"[..], true));
    let n = convert::wide_to_multi_byte(936, 0, &w("啊"), None, true).unwrap();
    assert_eq!(n.bytes, [0xb0, 0xa1]);
    assert_eq!(convert::multi_byte_to_wide(936, 8, &[0xb0]), Err(1113));
    let utf7 = convert::wide_to_multi_byte(65000, 0, &w("Hi Mom -☺-!"), None, false).unwrap().bytes;
    assert_eq!(convert::multi_byte_to_wide(65000, 0, &utf7).unwrap(), w("Hi Mom -☺-!"));
    let composed = convert::wide_to_multi_byte(1252, 0x200, &[0x65, 0x301], None, false).unwrap();
    assert_eq!(composed.bytes, [0xe9]);
}

#[test]
fn comparison_levels_and_sort_keys_agree() {
    let words = ["a", "A", "ab", "Ab", "co-op", "coop", "cop", "é", "e", "9", "あ", "ア", "か", "が"];
    for a in words {
        for b in words {
            let order = collate::compare(&w(a), &w(b), 0);
            let keys = collate::sort_key(&w(a), 0).cmp(&collate::sort_key(&w(b), 0));
            assert_eq!(order, keys as i32 as u32 + 2, "{a} {b}");
        }
    }
    assert_eq!(collate::map(&w("abcé\0"), collate::LCMAP_UPPERCASE), w("ABCÉ\0"));
}

#[test]
fn locale_values_and_types() {
    assert_eq!(locale::info(locale::JAPANESE, 0x1f).as_deref(), Some("yyyy/MM/dd"));
    assert_eq!(locale::number(locale::JAPANESE, 0x1004), Some(932));
    assert_eq!(ctype::string_type(1, &w("A1 ")).unwrap(), [0x381, 0x284, 0x248]);
}
