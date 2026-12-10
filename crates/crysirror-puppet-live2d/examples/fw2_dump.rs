// SPDX-License-Identifier: MPL-2.0
//! Run a Cubism 2 model with one motion, its pose and physics on a fixed
//! clock (16 ms steps from 1000 ms) and print parameter values and mesh
//! points as JSON, for comparison with other evaluations.
//!
//!     cargo run --release -p crysirror-puppet-live2d --example fw2_dump -- <model dir> <motion.mtn> <frames>
use crysirror_puppet_live2d::{cubism2::Model2, framework2::{Motion2, Physics2, Pose2, Queue2}, moc2::Moc2};
use std::{fs, path::Path, sync::Arc};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let dir = Path::new(&args[1]);
    let settings_file = fs::read_dir(dir)?.filter_map(|e| e.ok()).find(|e| e.file_name().to_string_lossy().ends_with(".model.json")).unwrap().path();
    let settings: serde_json::Value = serde_json::from_slice(&fs::read(settings_file)?)?;
    let file = |k: &str| settings.get(k).and_then(|v| v.as_str()).map(|f| fs::read(dir.join(f))).transpose();
    let mut model = Model2::new(Arc::new(Moc2::parse(&file("model")?.unwrap())?));
    let mut physics = file("physics")?.map(|b| Physics2::parse(&b, 1000.)).transpose()?;
    let mut pose = file("pose")?.map(|b| Pose2::parse(&b)).transpose()?;
    let mut motion = Motion2::mtn(&fs::read(&args[2])?)?;
    motion.fade_in_ms = 500.;
    let mut queue = Queue2::default();
    queue.start(1, 1000., &|_| Some(motion.fade_out_ms));
    for f in 1..=args[3].parse::<u32>()? {
        let now = 1000. + f64::from(f) * 16.;
        model.load_params();
        queue.update(&mut model, now, &|_| Some(motion.clone()));
        model.save_params();
        if let Some(p) = &mut pose {
            p.update(&mut model, now);
        }
        if let Some(p) = &mut physics {
            p.update(&mut model, now);
        }
        model.update();
    }
    let params: serde_json::Map<String, serde_json::Value> = model.param_ids.iter().enumerate().map(|(i, id)| (id.clone(), serde_json::json!(model.values[i]))).collect();
    let draws: Vec<_> = (0..model.meshes.len()).map(|i| serde_json::json!({"pts": model.meshes[i].positions(), "out": model.meshes[i].out_of_range})).collect();
    println!("{}", serde_json::json!({"params": params, "draws": draws}));
    Ok(())
}
