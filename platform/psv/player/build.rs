// SPDX-License-Identifier: MPL-2.0
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("vita") {
        return;
    }
    println!("cargo:rerun-if-changed=native/cmvs_yuv.c");
    // The Rust adapter references this symbol from a later static archive.
    // Pass the object itself so resolution does not depend on archive order.
    let objects = cc::Build::new()
        .file("native/cmvs_yuv.c")
        .flag("-mcpu=cortex-a9")
        .flag("-mfpu=neon")
        .flag("-mfloat-abi=hard")
        .compile_intermediates();
    for object in objects {
        println!("cargo:rustc-link-arg={}", object.display());
    }

    // Published VitaSDK packages only; vita2d carries precompiled shaders,
    // so no runtime shader compiler module is needed on the device.
    for library in [
        "vita2d", "SceGxm_stub", "SceDisplay_stub", "SceSysmodule_stub", "SceCommonDialog_stub",
        "SceAppUtil_stub", "SceAppMgr_stub", "SceSysmem_stub", "m",
    ] {
        println!("cargo:rustc-link-lib=static={library}");
    }
    // Room for vita-elf-create's SCE tables before the data segment.
    println!("cargo:rustc-link-arg=-Wl,--defsym=__sce_headroom=0x4000");
}
