// SPDX-License-Identifier: MPL-2.0
//! `cargo run --example translate -- file.dxbc`: print the WGSL of one program.
fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).expect("path");
    let shader = crysirror_dxbc::Shader::parse(&std::fs::read(path)?)?;
    let t = shader.to_wgsl(0, &Default::default())?;
    println!("{}", t.wgsl);
    Ok(())
}
