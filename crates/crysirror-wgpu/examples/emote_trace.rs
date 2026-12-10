//! Offline, fixed-clock E-mote comparison using the desktop renderer.
use anyhow::{Context, Result, ensure};
use crysirror_core::service::InputFrame;
use crysirror_puppet::{PuppetFrame, PuppetSource};
use crysirror_puppet_eluna::{ElunaPuppet, emote_key_from_header};
use crysirror_runtime::Runtime;
use crysirror_wgpu::{Gpu, Renderer};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{BufWriter, Write},
    path::Path,
    sync::Arc,
};

#[derive(Deserialize)]
struct Plan {
    #[serde(default)]
    background_rgba: [u8; 4],
    scale: f32,
    coord: [f32; 2],
    physics_scale: Option<f32>,
    physics_gains: Option<[f32; 3]>,
    tick_ms: Option<std::num::NonZeroU16>,
    update_times_ms: Option<Vec<u64>>,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
struct Step {
    packed_color: Option<u32>,
    coord: Option<[f32; 2]>,
    scale: Option<f32>,
    action: Option<usize>,
    #[serde(default)]
    stop_previous: bool,
    overlays: Option<Vec<usize>>,
    #[serde(default)]
    set: BTreeMap<String, f32>,
    #[serde(default)]
    update_zero: bool,
    frames: u32,
    samples: BTreeSet<u32>,
    #[serde(default)]
    images: BTreeSet<u32>,
}

const CANVAS: [u32; 2] = [1280, 720];

fn write_source_draws(puppet: &ElunaPuppet, path: &Path) -> Result<()> {
    let Some(scene) = puppet.presented_scene() else {
        return Ok(());
    };
    let draws: Vec<_> = scene
        .sprites
        .iter()
        .map(|s| {
            json!({
                "key":s.draw_frame_info.native_draw_key, "texture":s.texture_resource_index,
                "uv":[s.uv_left, s.uv_top, s.uv_right, s.uv_bottom],
                "blend_mode":s.blend_mode, "blend_parameter":s.blend_parameter,
                "visible":s.visible, "opacity":s.opacity,
                "pass":format!("{:?}", s.draw_frame_info.pass),
                "clip":s.draw_frame_info.clip_rect,
                "stencil_parent":s.draw_frame_info.stencil_parent_native_key,
                "stencil_phase":s.draw_frame_info.stencil_phase,
            })
        })
        .collect();
    serde_json::to_writer(
        BufWriter::new(File::create(path.with_extension("draws.json"))?),
        &draws,
    )?;
    let layers: Vec<_> = scene.layer_states.iter().map(|s| {
        let l = &s.draw_frame_info;
        json!({"key":l.native_draw_key,"type":l.layer_type,"path":l.path,
            "ready":l.ready_to_draw,"parent_mask_path":l.parent_mask_path,
            "stencil_parent":l.stencil_parent_native_key,"phase":l.stencil_phase,
            "stencil_type":l.stencil_type,"sources":scene.composite_mask_sources_by_key.get(&l.native_draw_key)})
    }).collect();
    serde_json::to_writer(
        BufWriter::new(File::create(path.with_extension("layers.json"))?),
        &layers,
    )?;
    Ok(())
}

fn capture(
    renderer: &mut Renderer,
    rt: &mut Runtime,
    mut frame: PuppetFrame,
    background: [u8; 4],
    target: &Path,
    through_part: Option<usize>,
) -> Result<()> {
    frame.stored_rgb = true;
    frame.coverage_masks = true;
    for path in &mut frame.textures {
        path.push_str(".png");
    }
    if let Some(index) = through_part {
        ensure!(index < frame.parts.len(), "diagnostic part index outside sampled frame");
        // Later slots can still provide a mask for an earlier color draw.
        // Retain their geometry and indices when hiding their color passes.
        for part in &mut frame.parts[index + 1..] {
            part.visible = false;
        }
    }
    let mut mesh_log = BufWriter::new(File::create(target.with_extension("json"))?);
    serde_json::to_writer(&mut mesh_log, &frame)?;
    mesh_log.flush()?;
    let client = rt.client_id("game")?;
    rt.host
        .engine
        .layers
        .set_dynamic_puppet(client.0, 1, Arc::new(frame))?;
    renderer.set_engine_frame(rt.host.engine.frame(CANVAS)?)?;
    renderer
        .capture(&rt.host.scene, &mut rt.assets, CANVAS, background)?
        .save(target)?;
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    ensure!(args.len() >= 3, "usage: emote_trace MODEL.psb PLAN.json NEW_OUTPUT_DIR [--textures] [--profile-animation] [--through-part=INDEX]");
    let mut export_atlases = false;
    let mut profile_animation = false;
    let mut through_part = None;
    for arg in &args[3..] {
        let arg = arg.to_str().context("invalid trace option")?;
        match arg {
            "--textures" => export_atlases = true,
            "--profile-animation" => profile_animation = true,
            _ => {
                let index = arg.strip_prefix("--through-part=").context("unknown trace option")?;
                ensure!(through_part.is_none(), "duplicate diagnostic part index");
                through_part = Some(index.parse::<usize>().context("invalid diagnostic part index")?);
            }
        }
    }
    let bytes = fs::read(&args[0])?;
    let plan: Plan = serde_json::from_slice(&fs::read(&args[1])?)?;
    let recorded = plan.update_times_ms.as_deref();
    if let Some(times) = recorded {
        let updates: u64 = plan.steps.iter().map(|step| u64::from(step.frames)).sum();
        ensure!(
            plan.tick_ms.is_none()
                && times.first() == Some(&0)
                && times.len() as u64 == updates + 1
                && times.windows(2).all(|pair| pair[1]
                    .checked_sub(pair[0])
                    .is_some_and(|dt| dt <= i32::MAX as u64)),
            "update_times_ms must start at zero and supply one monotone timestamp per update, without tick_ms"
        );
    }
    ensure!(
        plan.scale.is_finite() && plan.scale > 0. && plan.coord.iter().all(|v| v.is_finite()),
        "invalid placement"
    );
    let mut puppet = ElunaPuppet::from_psb(&[&bytes], emote_key_from_header(&bytes))?;
    let size = CANVAS.map(|n| n as f32);
    let mut coord = plan.coord;
    let mut scale = plan.scale;
    let rect = [0., 0., size[0], size[1]];
    puppet.set_placement(plan.coord, plan.scale)?;
    ensure!(plan.physics_scale.is_none() || plan.physics_gains.is_none(),
        "choose one common physics scale or three independent gains");
    if let Some([hair, bust, parts]) = plan.physics_gains.or(plan.physics_scale.map(|s| [s; 3])) {
        puppet.set_physics_gains(hair, bust, parts)?;
    }
    let out = Path::new(&args[2]);
    fs::create_dir(out).context("trace output must be a new directory")?;
    if let Some(index) = through_part {
        fs::write(out.join("draw-prefix.json"), serde_json::to_vec(&json!({"last_color_part":index}))?)?;
    }
    let tmp = tempfile::tempdir()?;
    let assets = tmp.path().join("assets");
    fs::create_dir(&assets)?;
    let atlases = out.join("textures");
    if export_atlases {
        fs::create_dir(&atlases)?;
    }
    for (i, name) in puppet.texture_names().iter().enumerate() {
        let (w, h, bytes) = puppet
            .texture_rgba(i as u32)
            .context("missing puppet texture")?;
        let filename = format!("{name}.png");
        image::RgbaImage::from_raw(w, h, bytes)
            .context("invalid puppet texture")?
            .save(assets.join(&filename))?;
        if export_atlases {
            fs::copy(assets.join(&filename), atlases.join(&filename))?;
        }
    }
    let project = json!({"schema":2,"name":"trace","content_revision":"1","canvas":CANVAS,"assets":"assets",
    "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"trace","systems":{"layers":[
        {"id":1,"rect":rect,"blend":{"stored_byte":{"mode":"alpha_over255"}},"paint":{"kind":"solid","color":[0,0,0,0]}}
    ]}}]});
    let project_path = tmp.path().join("project.json");
    fs::write(&project_path, serde_json::to_vec(&project)?)?;
    let mut rt = Runtime::load(&project_path, &tmp.path().join("state"))?;
    rt.tick(0, InputFrame::default())?;
    let gpu = Arc::new(pollster::block_on(Gpu::request(
        &wgpu::Instance::default(),
        None,
    ))?);
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let mut log = BufWriter::new(File::create(out.join("trace.jsonl"))?);
    let parameters = puppet.parameters();
    let mut action: Option<String> = None;
    let mut overlays = Vec::<String>::new();
    let mut elapsed = 0u64;
    let time_ms = |tick: u64| {
        if let Some(times) = recorded {
            return times[tick as usize];
        }
        plan.tick_ms
            .map_or_else(|| tick * 1000 / 60, |ms| tick * u64::from(ms.get()))
    };
    puppet.stop_sdk_timeline("")?;
    for (stage, step) in plan.steps.into_iter().enumerate() {
        if step.coord.is_some() || step.scale.is_some() {
            coord = step.coord.unwrap_or(coord);
            scale = step.scale.unwrap_or(scale);
            puppet.set_placement(coord, scale)?;
        }
        let origin = [size[0] / 2. + coord[0], size[1] / 2. + coord[1]];
        ensure!(
            step.samples.iter().all(|n| *n <= step.frames) && step.images.is_subset(&step.samples),
            "invalid samples"
        );
        if let Some(index) = step.action {
            if step.stop_previous
                && let Some(old) = action.take()
            {
                puppet.stop_sdk_timeline(&old)?;
            }
            action = Some(puppet.crossfade_indexed_action(action.as_deref(), index, 24., 1.)?);
        }
        if let Some(indices) = step.overlays {
            for old in overlays.drain(..) {
                puppet.stop_sdk_timeline(&old)?;
            }
            for index in indices {
                overlays.push(puppet.play_indexed_overlay(index)?);
            }
        }
        if let Some(packed) = step.packed_color {
            let [r,g,b,a] = packed.to_be_bytes();
            ensure!(a == 255, "the Windows player RGB probe requires an opaque driver colour");
            puppet.set_windows_player_rgb([r,g,b]);
        }
        for (key, value) in step.set {
            puppet.set_sdk_variable(&key, value)?;
        }
        if step.update_zero {
            puppet.advance_windows_sdk_ms(0)?;
        }
        for frame in 0..=step.frames {
            let tick = elapsed + u64::from(frame);
            let ms = time_ms(tick);
            if frame > 0 {
                let _span = profile_animation.then(|| rt.profiler.span(tick, "emote.sdk_update"));
                puppet.advance_windows_sdk_ms(ms - time_ms(tick - 1))?;
            }
            let profiled_frame = if profile_animation && frame > 0 {
                let _span = rt.profiler.span(tick, "emote.canvas_mesh");
                Some(puppet.frame_on_canvas(size)?)
            } else {
                None
            };
            if !step.samples.contains(&frame) {
                continue;
            }
            let values: BTreeMap<_, _> = parameters
                .iter()
                .map(|p| (&p.id, puppet.parameter_value(&p.id)))
                .collect();
            serde_json::to_writer(
                &mut log,
                &json!({"stage":stage,"frame":frame,"elapsed_ms":ms,
                "action":action,"values":values,"rect":rect,"origin":origin,
                "weights":puppet.playing_timeline_weights(),"evaluated":puppet.evaluated_variables()}),
            )?;
            writeln!(log)?;
            if step.images.contains(&frame) {
                write_source_draws(&puppet, &out.join(format!("{stage}-{frame}")))?;
                capture(
                    &mut renderer,
                    &mut rt,
                    match profiled_frame {
                        Some(mesh) => mesh,
                        None => puppet.frame_on_canvas(size)?,
                    },
                    plan.background_rgba,
                    &out.join(format!("{stage}-{frame}.png")),
                    through_part,
                )?;
            }
        }
        elapsed += u64::from(step.frames);
    }
    log.flush()?;
    if profile_animation {
        fs::write(out.join("animation-profile.json"), serde_json::to_vec_pretty(&rt.profiler.snapshot())?)?;
    }
    Ok(())
}
