// SPDX-License-Identifier: MPL-2.0
//! Translate a WebGL filter fragment shader file and print the WGSL program
//! and its parameter layout: `cargo run --release -p crysirror-shaders --example glsl_filter -- <file>`.
fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).ok_or_else(|| anyhow::anyhow!("usage: glsl_filter <fragment.glsl>"))?;
    let program = crysirror_shaders::glsl_filter::translate(&std::fs::read_to_string(path)?)?;
    for u in &program.uniforms {
        eprintln!("{} {:?}x{} [{}] @{} stride {}", u.name, u.ty, u.components, u.count, u.offset, u.stride);
    }
    eprintln!("block {} bytes, samplers {:?}", program.block_size, program.samplers);
    println!("{}", program.wgsl);
    Ok(())
}
