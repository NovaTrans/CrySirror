// SPDX-License-Identifier: MPL-2.0
//! Prints an effect's version, resource paths and each node's kind and
//! renderer state: `efk_info <file>`. `EFK_V152` reads the body the 1.52
//! runtime reads; `EFK_NODES` also prints each node's transform parameters.
//! For an `.efkmat` file it prints the generated material fragment stage;
//! `EFK_PROCEDURAL` prints the generated procedural models instead.
fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).unwrap_or_default();
    let data = std::fs::read(&path)?;
    if path.ends_with(".efkmat") {
        let m = crysirror_effekseer::material::MaterialFile::load(&data)?;
        print!("{}", crysirror_effekseer::shaders::material_fragment(&m));
        return Ok(());
    }
    let e = if std::env::var_os("EFK_V152").is_some() { crysirror_effekseer::Effect::load_up_to(&data, 1.0, 1600)? } else { crysirror_effekseer::Effect::load(&data, 1.0)? };
    if std::env::var_os("EFK_PROCEDURAL").is_some() {
        // The generated procedural models, in the local harness format.
        for (i, p) in e.procedural_models.iter().enumerate() {
            let m = crysirror_effekseer::procedural::generate(p);
            let f = &m.frames[0];
            println!("P {i} {} {}", f.vertices.len(), f.faces.len());
            for v in &f.vertices {
                let (a, n, b, t, c) = (v.position, v.normal, v.binormal, v.tangent, v.color.0);
                println!("v {} {} {} n {} {} {} b {} {} {} t {} {} {} uv {} {} c {} {} {} {}", a.x, a.y, a.z, n.x, n.y, n.z, b.x, b.y, b.z, t.x, t.y, t.z, v.uv.x, v.uv.y, c[0], c[1], c[2], c[3]);
            }
            for q in &f.faces {
                println!("f {} {} {}", q[0], q[1], q[2]);
            }
        }
        return Ok(());
    }
    println!("version {} nodes {}", e.version, e.nodes.len());
    println!("{:#?}", e.paths);
    for (i, n) in e.nodes.iter().enumerate() {
        let rc = &n.renderer;
        let kind = format!("{:?}", n.kind);
        println!("node {i}: {} material {:?} blend {:?} textures {:?} z {}/{}", kind.split([' ', '{', '(']).next().unwrap_or(""), rc.material, rc.blend, rc.textures, rc.z_test, rc.z_write);
        if std::env::var_os("EFK_NODES").is_some() {
            let c = &n.common;
            println!("  bind {}/{}/{} spawn {:?}\n  translation {:?}\n  rotation {:?}\n  scaling {:?}", c.translation_bind, c.rotation_bind, c.scaling_bind, n.spawn, n.translation, n.rotation, n.scaling);
        }
    }
    Ok(())
}
