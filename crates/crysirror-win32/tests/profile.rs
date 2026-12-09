// SPDX-License-Identifier: MPL-2.0
use crysirror_win32::profile::Document;

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}
#[test]
fn edits_preserve_unmodified_bytes_and_insert_before_c_string_terminator() {
    let doc = Document::new(b";\x81\xad\r\n[s]\na=1\n[t]\nb=2\0".to_vec());
    let bytes = doc.edit(&w("s"), Some(&w("A")), Some(&w("X")));
    assert_eq!(bytes, b";\x81\xad\r\n[s]\na=X\r\n[t]\nb=2\0");
    let bytes = Document::new(bytes).edit(&w("T"), Some(&w("C")), Some(&w("z")));
    assert_eq!(bytes, b";\x81\xad\r\n[s]\na=X\r\n[t]\nb=2\r\nC=z\r\n\0");
    let doc = Document::new(bytes);
    assert_eq!(
        doc.get(Some(&w("T")), Some(&w("c")), &[]).buffer(false, 4),
        (1, b"z\0".to_vec())
    );
}
#[test]
fn section_order_duplicates_empty_values_and_exact_fitting_multisz() {
    let doc = Document::new(b"[xx]\nx =  'Q' \nX=another\nbare\n;ignore=1\n[yy]\nx=9".to_vec());
    let section = w("xx");
    assert_eq!(
        doc.get(Some(&section), Some(&w("x")), &[]).buffer(false, 8),
        (1, b"Q\0".to_vec())
    );
    assert_eq!(
        doc.get(Some(&section), None, &[]).buffer(false, 8),
        (4, b"x\0X\0\0".to_vec())
    );
    assert_eq!(
        doc.get(None, None, &[]).buffer(false, 7),
        (5, b"xx\0yy\0\0".to_vec())
    );
    assert_eq!(doc.get(None, None, &[]).buffer(false, 1), (0, vec![0]));
    assert_eq!(doc.get(None, None, &[]).buffer(false, 0), (0, vec![]));
}
#[test]
fn edits_preserve_utf16_byte_order_and_utf8_bom() {
    let a = w("[空]\r\n場所=玄関\r\n");
    let b = w("[空]\r\n場所=外\r\n");
    let le = |s: &[u16]| {
        [
            vec![255, 254],
            s.iter().flat_map(|u| u.to_le_bytes()).collect(),
        ]
        .concat()
    };
    let be = |s: &[u16]| {
        [
            vec![254, 255],
            s.iter().flat_map(|u| u.to_be_bytes()).collect(),
        ]
        .concat()
    };
    let utf8 = |s: &[u16]| {
        [
            vec![239, 187, 191],
            String::from_utf16(s).unwrap().into_bytes(),
        ]
        .concat()
    };
    for (first, second) in [(le(&a), le(&b)), (be(&a), be(&b)), (utf8(&a), utf8(&b))] {
        let changed = Document::new(first).edit(&w("空"), Some(&w("場所")), Some(&w("外")));
        assert_eq!(changed, second);
    }
}
