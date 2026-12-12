fn main() {
    println!("cargo:rerun-if-changed=native");
    if std::env::var_os("CARGO_FEATURE_NATIVE").is_none() {
        return;
    }
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
    let mut b = cc::Build::new();
    match os.as_str() {
        "macos" => {
            b.file("native/macos.m").flag("-fobjc-arc");
            println!("cargo:rustc-link-lib=framework=AppKit");
        }
        "windows" => {
            b.file("native/windows.c");
            println!("cargo:rustc-link-lib=user32");
            println!("cargo:rustc-link-lib=gdi32");
            println!("cargo:rustc-link-lib=comctl32");
        }
        "linux" => {
            for p in pkg_config::probe_library("gtk+-3.0")
                .expect("native settings requires GTK 3 development files")
                .include_paths
            {
                b.include(p);
            }
            b.file("native/linux.c");
        }
        _ => return,
    }
    b.compile("crysirror_settings_widgets");
}
