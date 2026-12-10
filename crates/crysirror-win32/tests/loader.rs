// SPDX-License-Identifier: MPL-2.0
//! PE mapping of the RGSS native-DLL fixture (built by its build.sh).
use crysirror_win32::loader::{self, Export, Symbol};

const DLL: &[u8] = include_bytes!("../../crysirror-rgss/tests/fixtures/native/testdll.dll");

#[test]
fn maps_relocates_and_lists_tables() {
    let layout = loader::parse(DLL).unwrap();
    assert!(layout.dll);
    assert_eq!(layout.image_base, 0x1000_0000);
    let mut image = layout.map(DLL).unwrap();
    assert_eq!(image.len() as u32, layout.size_of_image);
    let before = image.clone();
    layout.relocate(&mut image, 0x0200_0000).unwrap();
    assert_ne!(before, image);

    let imports = layout.imports(&image).unwrap();
    let names: Vec<&str> = imports.iter().map(|i| i.dll.as_str()).collect();
    assert_eq!(names, ["kernel32.dll", "msvcrt.dll", "dep.dll"]);
    assert!(imports[1].entries.iter().any(|(_, s)| *s == Symbol::Name("_except_handler3".into())));

    let exports = layout.exports(&image).unwrap();
    assert!(matches!(exports.find(&Symbol::Name("add".into())), Some(Export::Rva(_))));
    assert_eq!(exports.find(&Symbol::Name("fwd_len".into())), Some(Export::Forward("kernel32.lstrlenA".into())));
    assert_eq!(exports.find(&Symbol::Name("nope".into())), None);

    let tls = layout.tls(&image, 0x0200_0000).unwrap().unwrap();
    assert_eq!(tls.callbacks.len(), 1);
    assert!((0x0200_0000..0x0200_0000 + layout.size_of_image).contains(&tls.index_address));
    assert!(tls.template.windows(4).any(|w| w == 40i32.to_le_bytes()), "tls_counter initial value");
}

#[test]
fn rejects_non_i386_images() {
    let mut bad = DLL.to_vec();
    let pe = u32::from_le_bytes(bad[0x3c..0x40].try_into().unwrap()) as usize;
    bad[pe + 4] = 0x64; // AMD64 machine
    bad[pe + 5] = 0x86;
    assert_eq!(loader::parse(&bad).unwrap_err(), loader::BAD_FORMAT);
}
