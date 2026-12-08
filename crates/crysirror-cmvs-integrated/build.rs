// SPDX-License-Identifier: MPL-2.0
//! Build wiring for the retained PS Vita GXM compositor (offline GXP shaders).
//! Never compiles Cg or touches host GPU devices.
#[cfg(feature = "vita-gxm")]
#[path = "../../platform/psv/native_build.rs"]
mod vita_build;

fn main() {
    #[cfg(feature = "vita-gxm")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("vita") {
        build_vita_gpu();
    }
}

#[cfg(feature = "vita-gxm")]
fn build_vita_gpu() {
    use std::{fmt::Write, path::PathBuf};
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let mut header = String::new();
    for (symbol, file) in [("cmvs_scene_v", "scene_v.gxp"), ("cmvs_scene_f", "scene_f.gxp")] {
        let path = format!("native/vita/shaders/{file}");
        println!("cargo:rerun-if-changed={path}");
        write!(
            header,
            "static const unsigned char {symbol}[] __attribute__((aligned(16))) = {{"
        )
        .unwrap();
        for byte in std::fs::read(&path).expect("embedded CMVS GXP shader") {
            write!(header, "{byte},").unwrap();
        }
        header.push_str("};\n");
    }
    std::fs::write(out.join("shaders.h"), header).expect("generated CMVS GXP header");
    println!("cargo:rerun-if-changed=../../platform/psv/native_build.rs");
    vita_build::compile(
        "crysirror_cmvs_vita_gpu",
        &["native/vita/gpu.c"],
        &["native/vita".into(), out],
    );
}
