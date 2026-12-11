//! Offline, fixed-clock capture of a Live2D model with the desktop renderer:
//! a model3.json (Cubism 4) or model.json (Cubism 2), an optional motion (`<group>_<index>`,
//! `expression:<name>`, or a JSON object of parameter values held from the first frame), a
//! frame count at 60 Hz and an output PNG.
//!
//!     cargo run --release -p crysirror-wgpu --example live2d_trace -- MODEL.model3.json [MOTION] FRAMES OUT.png
use anyhow::{Context, Result, ensure};
use crysirror_core::service::InputFrame;
use crysirror_puppet::{PlayOptions, PuppetSource};
use crysirror_puppet_live2d::{puppet::Live2dPuppet, user_model::UserModel, user_model2::{Live2dPuppet2, UserModel2}};
use crysirror_runtime::Runtime;
use crysirror_wgpu::{Gpu, Renderer};
use serde_json::json;
use std::{fs, path::Path, sync::Arc};

const CANVAS: [u32; 2] = [1280, 720];

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    ensure!(args.len() == 3 || args.len() == 4, "usage: live2d_trace MODEL.model3.json [MOTION] FRAMES OUT.png");
    let settings = Path::new(&args[0]);
    let dir = settings.parent().context("model directory")?.to_owned();
    let (motion, frames, out) = if args.len() == 4 { (Some(&args[1]), &args[2], &args[3]) } else { (None, &args[1], &args[2]) };
    let frames: u32 = frames.parse()?;
    // Cubism 2 (`*.model.json`) or Cubism 4 (`*.model3.json`).
    let mut puppet: Box<dyn PuppetSource> = if settings.to_string_lossy().ends_with(".model3.json") {
        Box::new(Live2dPuppet::new(UserModel::load(&fs::read(settings)?, &mut |p: &str| Ok(fs::read(dir.join(p))?))?))
    } else {
        Box::new(Live2dPuppet2::new(UserModel2::load(&fs::read(settings)?, &mut |p: &str| Ok(fs::read(dir.join(p))?))?))
    };
    if let Some(m) = motion.filter(|m| m.starts_with('{')) {
        let values: serde_json::Map<String, serde_json::Value> = serde_json::from_str(m)?;
        for (id, v) in values {
            puppet.set_parameter(&id, v.as_f64().context("parameter value")? as f32, 0.)?;
        }
    } else if let Some(m) = motion {
        puppet.play(m, PlayOptions::default())?;
    }
    for _ in 0..frames {
        puppet.advance(1000. / 60.)?;
    }
    let frame = puppet.frame()?;
    let tmp = tempfile::tempdir()?;
    let assets = tmp.path().join("assets");
    for name in &frame.textures {
        let target = assets.join(name);
        fs::create_dir_all(target.parent().context("texture directory")?)?;
        fs::copy(dir.join(name), target)?;
    }
    let rect = [0., 0., CANVAS[0] as f32, CANVAS[1] as f32];
    let project = json!({"schema":2,"name":"trace","content_revision":"1","canvas":CANVAS,"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"trace","systems":{"layers":[
            {"id":1,"rect":rect,"blend":{"stored_byte":{"mode":"alpha_over255"}},"paint":{"kind":"solid","color":[0,0,0,0]}}
        ]}}]});
    let project_path = tmp.path().join("project.json");
    fs::write(&project_path, serde_json::to_vec(&project)?)?;
    let mut rt = Runtime::load(&project_path, &tmp.path().join("state"))?;
    rt.tick(0, InputFrame::default())?;
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None))?);
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let client = rt.client_id("game")?;
    rt.host.engine.layers.set_dynamic_puppet(client.0, 1, Arc::new(frame))?;
    renderer.set_engine_frame(rt.host.engine.frame(CANVAS)?)?;
    renderer.capture(&rt.host.scene, &mut rt.assets, CANVAS, [96, 110, 128, 255])?.save(out)?;
    Ok(())
}
