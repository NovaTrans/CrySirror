// SPDX-License-Identifier: MPL-2.0
//! Evaluate a Cubism 2 `.moc` with parameter values and print each mesh's
//! transformed points (canvas pixels) as JSON, for comparison with other
//! evaluations.
//!
//!     cargo run --release -p crysirror-puppet-live2d --example moc2_dump -- <model.moc> ['{"PARAM_ANGLE_X": 30}']
use crysirror_puppet_live2d::{cubism2::Model2, moc2::Moc2};
use std::sync::Arc;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let moc = Arc::new(Moc2::parse(&std::fs::read(&args[1])?)?);
    let params: serde_json::Map<String, serde_json::Value> = match args.get(2) {
        Some(s) => serde_json::from_str(s)?,
        None => Default::default(),
    };
    let mut model = Model2::new(moc.clone());
    for (id, v) in &params {
        let i = model.param_index(id);
        model.set_param(i, v.as_f64().unwrap_or(0.));
    }
    model.update();
    let draws: Vec<_> = (0..model.meshes.len())
        .map(|i| {
            let (p, j) = model.mesh_refs[i];
            let m = &model.meshes[i];
            serde_json::json!({"id": moc.parts[p].meshes[j].id, "pts": m.positions(), "order": m.draw_order, "out": m.out_of_range})
        })
        .collect();
    println!("{}", serde_json::json!({"draws": draws}));
    Ok(())
}
