// SPDX-License-Identifier: MPL-2.0
//! Evaluate a moc3 with parameter values and print the drawables as JSON
//! (ids, validity, opacity, draw/render order, colours, positions) for comparison
//! with other evaluations.
//!
//!     cargo run --release -p crysirror-puppet-live2d --example moc3_dump -- <model.moc3> ['{"ParamAngleX": 30}']
use crysirror_puppet_live2d::{cubism4::Model, moc3::Moc3};
use std::sync::Arc;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let moc = Arc::new(Moc3::parse(&std::fs::read(&args[1])?)?);
    let params: serde_json::Map<String, serde_json::Value> = match args.get(2) {
        Some(s) => serde_json::from_str(s)?,
        None => Default::default(),
    };
    let mut model = Model::new(moc.clone())?;
    for (i, id) in moc.parameters.ids.iter().enumerate() {
        if let Some(v) = params.get(id).and_then(|v| v.as_f64()) {
            model.parameters[i] = v as f32;
        }
    }
    for (i, id) in moc.parts.ids.iter().enumerate() {
        if let Some(v) = params.get(&format!("part:{id}")).and_then(|v| v.as_f64()) {
            model.part_opacities[i] = v as f32;
        }
    }
    model.update();
    let drawables: Vec<_> = model
        .drawables
        .iter()
        .enumerate()
        .map(|(i, d)| serde_json::json!({"id": moc.meshes.ids[i], "visible": d.visible(), "opacity": d.opacity, "order": d.draw_order, "render": d.render_order, "mul": d.multiply_color, "scr": d.screen_color, "blend": d.blend, "pos": d.positions}))
        .collect();
    let parts: Vec<_> = (0..moc.parts.ids.len()).map(|i| serde_json::json!([moc.parts.ids[i], model.part_computed_opacity[i]])).collect();
    let offscreens: Vec<_> = model.offscreens.iter().map(|o| serde_json::json!({"opacity": o.opacity, "mul": o.multiply_color, "scr": o.screen_color, "render": o.render_order})).collect();
    println!("{}", serde_json::json!({"drawables": drawables, "parts": parts, "offscreens": offscreens}));
    Ok(())
}
