// SPDX-License-Identifier: MPL-2.0
//! Compare authored character material uniforms with the generated material.
use anyhow::{Context, Result};
use crysirror_core::service::MemoryAssetReader;
use crysirror_naughty_dog::{mesh, package::Directory, scene};
fn main() -> Result<()> {
    let path = std::env::args().nth(1).context("PAK")?;
    let source = MemoryAssetReader(std::fs::read(&path)?.into());
    let dir = Directory::read(&source)?;
    let p = mesh::Loaded::read(&source, 256 << 20)?;
    let ms = scene::meshes_of(&p, &dir)?;
    let doc = scene::document_lit(&path, &ms, &source, &dir, 32, None, None)?;
    for m in &doc.materials {
        let Some(g) = ms
            .iter()
            .flat_map(|m| &m.groups)
            .find(|g| g.material.name == m.name)
        else {
            continue;
        };
        let Some(pbr) = m.engine.as_ref() else {
            continue;
        };
        println!(
            "{}\n  spec={:?} rough={} metal={} spec_weight={} map={:?}\n  authored {:?}",
            m.name,
            g.material
                .parameter("g_fSpecularScale_fSpecularExponentMax_fMetalness"),
            pbr.roughness_factor,
            pbr.metallic_factor,
            pbr.specular_factor,
            pbr.specular_texture,
            g.material.parameters
        );
    }
    Ok(())
}
