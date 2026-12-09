// SPDX-License-Identifier: MPL-2.0
//! Prints the generated vertices of an effect per frame (sprites, rings,
//! ribbons and tracks) with a camera at z = 10 looking down -Z, in the text
//! format of the local reference harness: `efk_vdump <file> <frames>`.
//! `EFK_V152` follows the 1.52 runtime, `EFK_MUSL` seeds plays from musl's
//! `rand()`, `EFK_SEED` fixes the seed and `EFK_TRIS` expands indices;
//! `EFK_MODELS` includes model batches. Lit and material batches append
//! their normal, tangent and binormal, material batches their UV2.
use crysirror_effekseer::Effect;
use crysirror_effekseer::draw::g6;
use crysirror_effekseer::manager::{LoadedEffect, Manager};
use crysirror_effekseer::node::Kind;
use std::sync::Arc;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let v152 = std::env::var_os("EFK_V152").is_some();
    // `EFK_LH` plays in the left-handed system.
    let coordinate = if std::env::var_os("EFK_LH").is_some() { crysirror_effekseer::coordinate::CoordinateSystem::Lh } else { crysirror_effekseer::coordinate::CoordinateSystem::Rh };
    let data = std::fs::read(&args[1])?;
    let effect = if v152 { Effect::load_up_to(&data, 1.0, 1600)? } else { Effect::load(&data, 1.0)? };
    let frames: i32 = args.get(2).map_or(Ok(60), |s| s.parse())?;
    let mut loaded = LoadedEffect::with_coordinate_system(effect, coordinate);
    // Models beside the effect, as a host resolves them (spawning on a model).
    let dir = std::path::Path::new(&args[1]).parent().unwrap_or(std::path::Path::new("."));
    for (i, p) in loaded.effect.paths.models.clone().iter().enumerate() {
        if let Ok(m) = std::fs::read(dir.join(p.replace('\\', "/"))).map_err(anyhow::Error::from).and_then(|b| crysirror_effekseer::model::Model::load(&b)) {
            loaded.models[i] = Some(Arc::new(m));
        }
    }
    for (i, p) in loaded.effect.paths.materials.clone().iter().enumerate() {
        if let Ok(m) = std::fs::read(dir.join(p.replace('\\', "/"))).map_err(anyhow::Error::from).and_then(|b| crysirror_effekseer::material::MaterialFile::load(&b)) {
            loaded.materials[i] = Some(Arc::new(m));
        }
    }
    let loaded = Arc::new(loaded);
    let mut m = Manager::new(4000);
    m.set_coordinate_system(coordinate);
    if v152 {
        m.set_runtime(crysirror_effekseer::manager::Runtime::V152);
    }
    if std::env::var_os("EFK_MUSL").is_some() {
        m.set_seed_source(crysirror_effekseer::manager::SeedSource::Musl, 0);
    }
    if let Some(n) = std::env::var("EFK_SEED").ok().and_then(|s| s.parse::<i32>().ok()) {
        m.set_seed_override(Some(n));
    }
    let mut view = [[0f32; 4]; 4];
    for (i, row) in view.iter_mut().enumerate() {
        row[i] = 1.;
    }
    view[3][2] = -10.;
    m.set_camera(view, view);
    let h = m.play(loaded.clone(), glam::Vec3::ZERO, 0);
    for i in 0..frames {
        m.update(1.0);
        let batches = m.render(h);
        println!("F {i}");
        for b in batches {
            let model = matches!(loaded.effect.nodes[b.node].kind, Kind::Model { .. });
            if model && std::env::var_os("EFK_MODELS").is_none() {
                continue;
            }
            // Distortion needs a background texture, which RPG Maker MZ
            // never sets: its renderer skips these batches.
            if v152 && b.unsupported.distortion {
                continue;
            }
            println!("C {}{}{}", b.vertices.len(), if model { " model" } else { "" }, if b.dynamic() { " lit" } else { "" });
            let verts: Box<dyn Iterator<Item = &u32>> = if std::env::var_os("EFK_TRIS").is_some() { Box::new(b.indices.iter()) } else { Box::new([].iter()) };
            let list: Vec<_> = if std::env::var_os("EFK_TRIS").is_some() { verts.map(|&i| &b.vertices[i as usize]).collect() } else { b.vertices.iter().collect() };
            for v in list {
                let p = v.position;
                let c = v.color;
                let mut line = format!("v {} {} {} {},{},{},{} {} {}", g6(p.x), g6(p.y), g6(p.z), c[0], c[1], c[2], c[3], g6(v.uv[0]), g6(v.uv[1]));
                if b.dynamic() {
                    for d in [v.normal, v.tangent, v.binormal] {
                        line += &format!(" {},{},{}", g6(d.x), g6(d.y), g6(d.z));
                    }
                }
                if let Some(mat) = &b.material {
                    let uv2 = if mat.model { v.uv } else { v.uv2 };
                    line += &format!(" {},{}", g6(uv2[0]), g6(uv2[1]));
                }
                println!("{line}");
            }
        }
        if !m.exists(h) {
            break;
        }
    }
    Ok(())
}
