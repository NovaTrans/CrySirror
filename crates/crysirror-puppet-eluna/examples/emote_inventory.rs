//! Inspect model structure and exercise the same decoder and frame publisher as the player.
//! Writes one JSON record per input. Textures and mesh buffers stay local to the process.
use anyhow::{Context, Result, ensure};
use crysirror_puppet::{PlayOptions, PuppetSource};
use crysirror_puppet_eluna::ElunaPuppet;
use eluna::{
    PhysicsControl, PsbDecryptionKey, PsbFile, PsbNormalizeOptions, PsbValue,
    collect_emote_runtime_pipeline, collect_emote_timelines, emote_key_from_header,
    load_emote_static_scene,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};

fn count_blends(
    value: &PsbValue,
    counts: &mut BTreeMap<i64, usize>,
    parameters: &mut BTreeMap<i64, Vec<f32>>,
) {
    match value {
        PsbValue::Object(fields) => {
            for (name, child) in fields {
                if name == "bm"
                    && let PsbValue::Int(mode) = child
                {
                    *counts.entry(*mode).or_default() += 1;
                    if let Some(bp) = value.field_f32("bp") {
                        let values = parameters.entry(*mode).or_default();
                        if bp.is_finite() && !values.contains(&bp) {
                            values.push(bp);
                        }
                    }
                }
                count_blends(child, counts, parameters);
            }
        }
        PsbValue::List(items) => {
            for item in items {
                count_blends(item, counts, parameters);
            }
        }
        _ => {}
    }
}

fn inspect(path: &Path) -> Result<Value> {
    ensure!(
        fs::metadata(path)?.len() <= 256 << 20,
        "PSB exceeds probe input limit"
    );
    let bytes = fs::read(path)?;
    let key = emote_key_from_header(&bytes);
    let options = PsbNormalizeOptions {
        decrypt_key: key.map(PsbDecryptionKey::emote_key),
        ..Default::default()
    };
    let (_, psb) = PsbFile::parse_normalized(&bytes, &options)?;
    let (schema, _) = load_emote_static_scene(&psb)?;
    let mut blends = BTreeMap::new();
    let mut parameters = BTreeMap::new();
    count_blends(&psb.root, &mut blends, &mut parameters);
    let timelines = collect_emote_timelines(&psb);
    let mains: Vec<_> = timelines
        .iter()
        .filter(|t| !t.is_difference)
        .map(|t| t.name.as_str())
        .collect();
    let diff_count = timelines.len() - mains.len();
    let tracks: Vec<_> = timelines
        .iter()
        .map(|t| {
            json!({
                "name":t.name, "difference":t.is_difference, "last_tick":t.last_time_ticks,
                "loop_begin":t.loop_begin_ticks, "loop_end":t.loop_end_ticks,
                "variables":t.variables.iter().map(|v| &v.name).collect::<Vec<_>>(),
            })
        })
        .collect();
    let textures: Vec<_> = schema
        .textures
        .values()
        .map(|t| {
            let node = psb
                .root
                .field("source")
                .and_then(|v| v.field(&t.name))
                .and_then(|v| v.field("texture"));
            let reference = node.and_then(|v| {
                ["pixel", "data", "resource"]
                    .iter()
                    .find_map(|k| v.field(k))
            });
            let (pool, ranges) = match reference {
                Some(PsbValue::ExtraResource(_)) => ("extra", &psb.extra_resources),
                Some(PsbValue::Resource(_)) => ("ordinary", &psb.resources),
                _ => ("numeric", &psb.resources),
            };
            json!({"name":t.name, "width":t.width, "height":t.height, "format":t.format,
            "compress":t.compress, "bit_count":t.bit_count, "pool":pool,
            "resource_bytes":ranges.get(t.resource_index as usize).map(|r| r.length),
            "resource":t.resource_index, "icons":t.icons.len()})
        })
        .collect();
    let physics: Vec<_> = collect_emote_runtime_pipeline(&psb)
        .physics_controls
        .iter()
        .map(|control| {
            let (kind, def) = match control {
                PhysicsControl::Hair(def) => ("hair", def),
                PhysicsControl::Bust(def) => ("bust", def),
                PhysicsControl::Parts(def) => ("parts", def),
            };
            json!({"kind":kind,"label":def.label,"enabled":def.enabled,"base":def.base_layer,
            "lr":def.var_lr,"ud":def.var_ud,"lrm":def.var_lrm})
        })
        .collect();
    let mut model = json!({"version":psb.version,"resources":psb.resources.len(),"extra_resources":psb.extra_resources.len(),
        "object":schema.base_object,"spec":schema.spec,"tracks":tracks,"textures":textures,"authored_blends":blends,
        "authored_blend_parameters":parameters,"physics":physics});
    match sample(&bytes, key, &mains, diff_count) {
        Ok(frames) => model["frame_samples"] = Value::Array(frames),
        Err(e) => model["frame_error"] = Value::String(format!("{e:#}")),
    }
    Ok(model)
}

fn sample(bytes: &[u8], key: Option<u32>, mains: &[&str], diff_count: usize) -> Result<Vec<Value>> {
    ensure!(!mains.is_empty(), "no main timeline to sample");
    let mut puppet = ElunaPuppet::from_psb(&[bytes], key)?;
    puppet.set_placement([0., 0.], 1.)?;
    let initial = puppet.checkpoint();
    let mut samples = Vec::new();
    for (main, name) in mains.iter().enumerate() {
        for diff in 0..diff_count.max(1) {
            puppet.restore_checkpoint(&initial);
            puppet.play(name, PlayOptions::default())?;
            if diff_count > 0 {
                puppet.play_indexed_overlay(diff)?;
            }
            puppet.advance_windows_sdk_ms(0)?;
            puppet.advance_windows_sdk_ms(17)?;
            let f = puppet.frame_on_canvas([1280., 720.])?;
            f.validate()?;
            let diag = puppet.diagnostics();
            ensure!(
                diag.missing_textures == 0,
                "main {main} difference {diff} referenced missing textures"
            );
            ensure!(
                !f.parts.is_empty() && !f.textures.is_empty(),
                "empty frame on main {main} difference {diff}"
            );
            samples.push(json!({
                "main":main, "diff":(diff_count > 0).then_some(diff),
                "parts":f.parts.len(), "visible":f.parts.iter().filter(|p| p.visible).count(),
                "vertices":f.parts.iter().map(|p| p.positions.len()).sum::<usize>(),
                "masked_parts":f.parts.iter().filter(|p| !p.masks.is_empty()).count(),
                "textures":f.textures.len(), "missing_textures":diag.missing_textures,
                "feedback_sprites":diag.feedback_sprites, "mixed_mask_chains":diag.mixed_mask_chains,
            }));
        }
    }
    Ok(samples)
}

fn main() -> Result<()> {
    let files: Vec<_> = std::env::args_os().skip(1).collect();
    ensure!(!files.is_empty(), "usage: emote_inventory MODEL.psb ...");
    let mut failures = 0;
    for file in files {
        let path = Path::new(&file);
        let name = path
            .file_name()
            .context("missing model filename")?
            .to_string_lossy();
        let record = match inspect(path) {
            Ok(model) => {
                failures += usize::from(model.get("frame_error").is_some());
                json!({"file":name,"model":model})
            }
            Err(e) => {
                failures += 1;
                json!({"file":name,"error":format!("{e:#}")})
            }
        };
        println!("{}", serde_json::to_string(&record)?);
    }
    ensure!(failures == 0, "{failures} models failed inspection");
    Ok(())
}
