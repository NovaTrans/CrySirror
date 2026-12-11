// SPDX-License-Identifier: MPL-2.0
//! Retained layer presentation for frame-based adapters (RPG Maker XP/VX/Ace
//! and 2000/2003): bitmap versions become client image resources, draws become
//! layer puts/removals, plus frozen-screen transitions with an optional rule
//! mask, a brightness overlay and detached snapshots.
use anyhow::Result;
use crysirror_core::{
    image_processing::{ImageJob, ImageProcessState, ImageResource, RgbaImage},
    service::HostServices,
    state::ClientId,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Clone)]
pub struct Draw {
    pub id: u32,
    pub bitmap: u32,
    pub version: u64,
    pub pixels: Arc<RgbaImage>,
    pub rect: [i32; 4],
    pub uv: [f32; 4],
    pub order: [i32; 2],
    pub opacity: u8,
    pub style: Option<Value>,
    /// Further images a projected mesh part program samples, published like
    /// `bitmap` and named `$image:<bitmap>` in its program images.
    pub extra: Vec<ExtraImage>,
}
#[derive(Clone)]
pub struct ExtraImage {
    pub bitmap: u32,
    pub version: u64,
    pub pixels: Arc<RgbaImage>,
}
pub struct RuleFrame {
    pub id: u32,
    pub pixels: Arc<RgbaImage>,
    pub progress: f32,
    pub vague: u16,
}
pub struct Frame {
    pub rule: Option<RuleFrame>,
    pub size: [u32; 2],
    pub freeze: bool,
    pub frozen_alpha: u8,
    pub brightness: u8,
    pub rate: u32,
    pub draws: Vec<Draw>,
}
pub type SnapshotReply = std::sync::mpsc::SyncSender<Arc<dyn ImageResource>>;
struct Snapshot {
    job: ImageJob,
    reply: SnapshotReply,
    resources: Vec<String>,
}
#[derive(Default)]
pub struct Presenter {
    freeze_job: Option<ImageJob>,
    snapshot: Option<Snapshot>,
    frozen: Option<String>,
    rule: Option<(u32, String)>,
    images: BTreeMap<u32, (u64, String)>,
    layers: BTreeMap<u32, Value>,
    /// Draws owning a render target (style key `render_target`: [w, h]).
    targets: BTreeMap<u32, [u32; 2]>,
    /// Draws routed into another draw's target (style key `output`: id).
    outputs: BTreeMap<u32, u32>,
}
/// Removes the presenter routing keys of a layer: the render target it
/// owns (`render_target`: [w, h]) and the draw it renders into (`output`).
fn routing(layer: &mut Value) -> (Option<[u32; 2]>, Option<u32>) {
    let fields = layer.as_object_mut().expect("layer object");
    let target = fields.remove("render_target").and_then(|v| serde_json::from_value::<[u32; 2]>(v).ok());
    let output = fields.remove("output").and_then(|v| v.as_u64()).map(|v| v as u32);
    (target, output)
}
/// A draw's layer. A style `paint` replaces the image paint; a projected
/// mesh part textured `$bitmap` samples the draw's own published image, and
/// a part program image `$image:<bitmap>` one of its extra images; a mesh
/// paint's texture table names its images the same way.
fn layer(d: &Draw, path: &str, published: &dyn Fn(u32) -> Option<String>) -> Value {
    let mut value = json!({"id":d.id,"rect":d.rect,"uv":d.uv,"order":d.order,"opacity":d.opacity,"paint":{"kind":"image","asset":path}});
    if let Some(fields) = d.style.as_ref().and_then(Value::as_object) {
        for (k, v) in fields {
            value[k] = v.clone();
        }
    }
    // A layer filter program's further images, named like mesh part images.
    if let Some(images) = value.pointer_mut("/filter/program/images").and_then(Value::as_array_mut) {
        for image in images {
            let Some(asset) = image.as_str() else { continue };
            if asset == "$bitmap" {
                *image = json!(path);
            } else if let Some(p) = asset.strip_prefix("$image:").and_then(|v| v.parse().ok()).and_then(published) {
                *image = json!(p);
            }
        }
    }
    // A mesh paint's texture table, named like mesh part images.
    if value["paint"]["kind"] == "mesh"
        && let Some(textures) = value["paint"]["frame"]["textures"].as_array_mut()
    {
        for texture in textures {
            let Some(asset) = texture.as_str() else { continue };
            if asset == "$bitmap" {
                *texture = json!(path);
            } else if let Some(p) = asset.strip_prefix("$image:").and_then(|v| v.parse().ok()).and_then(published) {
                *texture = json!(p);
            }
        }
    }
    if value["paint"]["kind"] == "projected_mesh"
        && let Some(parts) = value["paint"]["frame"]["parts"].as_array_mut()
    {
        for part in parts {
            if part["texture"] == "$bitmap" {
                part["texture"] = json!(path);
            }
            if let Some(images) = part["program"]["images"].as_array_mut() {
                for image in images {
                    let Some(asset) = image["asset"].as_str() else { continue };
                    if asset == "$bitmap" {
                        image["asset"] = json!(path);
                    } else if let Some(id) = asset.strip_prefix("$image:").and_then(|v| v.parse().ok())
                        && let Some(p) = published(id)
                    {
                        image["asset"] = json!(p);
                    }
                }
            }
        }
    }
    value
}

impl Presenter {
    pub fn begin_snapshot(
        &mut self,
        client: ClientId,
        h: &mut dyn HostServices,
        frame: Frame,
        reply: SnapshotReply,
    ) -> Result<()> {
        // Detached composition can inspect a new scene while the previously
        // frozen image is still on screen. The live layer graph stays intact.
        let mut paths = BTreeMap::new();
        let result = (|| -> Result<ImageJob> {
            let mut ops = vec![
                json!({"op":"put","layer":{"id":0,"rect":[0,0,frame.size[0],frame.size[1]],"order":[i32::MIN,i32::MIN],"paint":{"kind":"solid","color":[0,0,0,255]}}}),
            ];
            let (mut targets, mut routes) = (Vec::new(), Vec::new());
            for d in frame.draws {
                for (bitmap, pixels) in std::iter::once((d.bitmap, &d.pixels)).chain(d.extra.iter().map(|e| (e.bitmap, &e.pixels))) {
                    if let std::collections::btree_map::Entry::Vacant(e) = paths.entry(bitmap) {
                        let scratch = 0x8000_0000 | bitmap;
                        let image = h.publish_image_resource(client, scratch, pixels.clone())?;
                        e.insert(image.path.relative().to_owned());
                    }
                }
                let mut layer = layer(&d, &paths[&d.bitmap], &|id| paths.get(&id).cloned());
                let (target, output) = routing(&mut layer);
                ops.push(json!({"op":"put","layer":layer}));
                if let Some(size) = target {
                    targets.push(json!({"op":"create_render_target","id":d.id,"spec":{"size":size,"clear":[0,0,0,0]}}));
                }
                if let Some(o) = output {
                    routes.push(json!({"op":"set_output","id":d.id,"target":o}));
                }
            }
            ops.extend(targets);
            ops.extend(routes);
            if frame.brightness < 255 {
                ops.push(json!({"op":"put","layer":{"id":u32::MAX,"rect":[0,0,frame.size[0],frame.size[1]],"order":[i32::MAX,0],"opacity":255-frame.brightness,"paint":{"kind":"solid","color":[0,0,0,255]}}}));
            }
            Ok(h.begin_detached_layers_image(
                client,
                frame.size,
                [i32::MAX, i32::MAX],
                &serde_json::to_vec(&ops)?,
            )?)
        })();
        let resources = paths.into_values().collect::<Vec<_>>();
        match result {
            Ok(job) => {
                self.snapshot = Some(Snapshot {
                    job,
                    reply,
                    resources,
                })
            }
            Err(error) => {
                for path in resources {
                    h.release_image_resource(client, &path)?;
                }
                return Err(error);
            }
        }
        Ok(())
    }
    pub fn finish_snapshot(&mut self, client: ClientId, h: &mut dyn HostServices) -> Result<bool> {
        let Some(pending) = self.snapshot.as_mut() else {
            return Ok(true);
        };
        let outcome = pending.job.poll();
        if matches!(outcome, Ok(ImageProcessState::Pending)) {
            return Ok(false);
        }
        let snapshot = self.snapshot.take().unwrap();
        for path in snapshot.resources {
            h.release_image_resource(client, &path)?;
        }
        match outcome? {
            ImageProcessState::Ready(image) => snapshot
                .reply
                .send(image)
                .map_err(|_| anyhow::anyhow!("snapshot receiver closed"))?,
            ImageProcessState::Failed(message) => anyhow::bail!("{message}"),
            ImageProcessState::Pending => unreachable!(),
        }
        Ok(true)
    }
    pub fn finish_freeze(&mut self, client: ClientId, h: &mut dyn HostServices) -> Result<bool> {
        let Some(job) = &mut self.freeze_job else {
            return Ok(true);
        };
        match job.poll()? {
            ImageProcessState::Pending => Ok(false),
            ImageProcessState::Failed(error) => anyhow::bail!("freeze capture: {error}"),
            ImageProcessState::Ready(image) => {
                let path = h.publish_image_resource(client, u32::MAX, image)?.path;
                if let Some(old) = self.frozen.replace(path.relative().into()) {
                    h.release_image_resource(client, &old)?;
                }
                self.freeze_job = None;
                Ok(true)
            }
        }
    }
    pub fn present(
        &mut self,
        client: ClientId,
        h: &mut dyn HostServices,
        frame: Frame,
    ) -> Result<()> {
        let mut keep = BTreeSet::new();
        let mut retired = Vec::new();
        let mut current = BTreeMap::new();
        let mut ops = Vec::new();
        let mut targets = BTreeMap::new();
        let mut outputs = BTreeMap::new();
        for d in frame.draws {
            for (bitmap, version, pixels) in std::iter::once((d.bitmap, d.version, &d.pixels)).chain(d.extra.iter().map(|e| (e.bitmap, e.version, &e.pixels))) {
                keep.insert(bitmap);
                if self.images.get(&bitmap).is_none_or(|(v, _)| *v != version) {
                    let image = h.publish_image_resource(client, bitmap, pixels.clone())?;
                    let path = image.path.relative().to_owned();
                    if let Some((_, old)) = self.images.insert(bitmap, (version, path.clone()))
                        && old != path
                    {
                        retired.push(old);
                    }
                }
            }
            let images = &self.images;
            let mut layer = layer(&d, &images[&d.bitmap].1, &|id| images.get(&id).map(|(_, p)| p.clone()));
            // Routing keys are presenter state, not layer fields.
            let (target, output) = routing(&mut layer);
            if self.layers.get(&d.id) != Some(&layer) {
                ops.push(json!({"op":"put","layer":layer}));
            }
            current.insert(d.id, layer);
            if let Some(size) = target {
                targets.insert(d.id, size);
            }
            if let Some(o) = output {
                outputs.insert(d.id, o);
            }
        }
        let mut rule_filter = None;
        if let Some(rule) = frame.rule {
            if self.rule.as_ref().is_none_or(|(id, _)| *id != rule.id) {
                let handle = h.publish_image_resource(client, u32::MAX - 2, rule.pixels)?;
                if let Some((_, old)) = self
                    .rule
                    .replace((rule.id, handle.path.relative().to_owned()))
                {
                    retired.push(old);
                }
            }
            let (p, feather) = rule_coverage(rule.progress, rule.vague);
            rule_filter = Some(
                json!({"mask":{"asset":self.rule.as_ref().unwrap().1,"channel":"red","coverage":{"progress":p,"feather":feather}}}),
            );
        } else if let Some((_, old)) = self.rule.take() {
            retired.push(old);
        }
        let mut overlay = |id: u32,
                           order: i32,
                           opacity: u8,
                           paint: Value,
                           filter: Option<Value>| {
            let mut layer = json!({"id":id,"rect":[0,0,frame.size[0],frame.size[1]],"order":[i32::MAX,order],"opacity":opacity,"paint":paint});
            if let Some(filter) = filter {
                layer["filter"] = filter;
            }
            if self.layers.get(&id) != Some(&layer) {
                ops.push(json!({"op":"put","layer":layer}));
            }
            current.insert(id, layer);
        };
        if frame.frozen_alpha > 0 {
            let path = self
                .frozen
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("transition without frozen image"))?;
            overlay(
                u32::MAX - 1,
                0,
                frame.frozen_alpha,
                json!({"kind":"image","asset":path}),
                rule_filter,
            );
        } else if let Some(old) = self.frozen.take() {
            retired.push(old);
        }
        if frame.brightness < 255 {
            overlay(
                u32::MAX,
                1,
                255 - frame.brightness,
                json!({"kind":"solid","color":[0,0,0,255]}),
                None,
            );
        }
        for id in self.layers.keys().filter(|id| !current.contains_key(id)) {
            ops.push(json!({"op":"remove","id":id}));
        }
        // Targets after their owners' puts, routes after both ends exist.
        // A put keeps an owner's target (same paint) and a source's route;
        // a removed layer drops both.
        for (&id, size) in &targets {
            if self.targets.get(&id) != Some(size) || !self.layers.contains_key(&id) {
                ops.push(json!({"op":"create_render_target","id":id,"spec":{"size":size,"clear":[0,0,0,0]}}));
            }
        }
        for (&id, &target) in &outputs {
            let fresh = !self.layers.contains_key(&id) || !self.layers.contains_key(&target);
            if self.outputs.get(&id) != Some(&target) || fresh {
                ops.push(json!({"op":"set_output","id":id,"target":target}));
            }
        }
        for id in self.outputs.keys() {
            if !outputs.contains_key(id) && current.contains_key(id) && self.layers.contains_key(id) {
                ops.push(json!({"op":"set_output","id":id,"target":null}));
            }
        }
        self.targets = targets;
        self.outputs = outputs;
        if !ops.is_empty() {
            // The layer system accepts at most 4096 commands per submission.
            for batch in ops.chunks(4000) {
                h.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":batch}))?)?;
            }
        }
        self.layers = current;
        self.images.retain(|id, (_, path)| {
            if keep.contains(id) {
                true
            } else {
                retired.push(path.clone());
                false
            }
        });
        for path in retired {
            h.release_image_resource(client, &path)?;
        }
        if frame.freeze {
            self.freeze_job = Some(h.begin_layer_prefix_image_over(
                client,
                frame.size,
                [i32::MAX, i32::MAX],
                [0, 0, 0, 255],
            )?);
        }
        Ok(())
    }
}

/// Shared mask coverage is (p - texel * (1 - f)) / f. The rule's red channel
/// is inverted on load; remap the time and width for the old scene.
fn rule_coverage(progress: f32, vague: u16) -> (f32, f32) {
    let width = f32::from(vague) / 256.;
    ((1. - progress) / (1. + width), width / (1. + width))
}

#[cfg(test)]
mod tests {
    use super::rule_coverage;
    use super::{Draw, layer};
    use crysirror_core::{image_processing::RgbaImage, state::ClientId};
    use serde_json::json;
    use std::sync::Arc;

    fn draw(style: serde_json::Value) -> Draw {
        let pixels = Arc::new(RgbaImage::new(ClientId(1), [1, 1], vec![0; 4].into()).unwrap());
        Draw { id: 1, bitmap: 7, version: 0, pixels, rect: [0, 0, 1, 1], uv: [0., 0., 1., 1.], order: [0, 0], opacity: 255, style: Some(style), extra: Vec::new() }
    }

    #[test]
    fn filter_program_images_resolve_to_published_paths() {
        let published = |id: u32| (id == 9).then(|| "images/9".to_owned());
        let d = draw(json!({"filter": {"program": {"glsl": "", "params": [], "images": ["$image:9", "$bitmap"]}}}));
        let value = layer(&d, "images/7", &published);
        assert_eq!(value["filter"]["program"]["images"], json!(["images/9", "images/7"]));
        // A layer without a program gains no filter fields.
        let value = layer(&draw(json!({})), "images/7", &published);
        assert!(value.get("filter").is_none());
    }
    #[test]
    fn transition_reveals_black_before_white_with_interpolated_feather() {
        for vague in [1, 40, 100, 256] {
            for frame in 0..40 {
                let t = frame as f32 / 40.;
                let (p, f) = rule_coverage(t, vague);
                for byte in 0..=255 {
                    let red = byte as f32 / 255.;
                    let shared = ((p - (1. - red) * (1. - f)) / f).clamp(0., 1.);
                    let expected = ((red - t) * 256. / f32::from(vague)).clamp(0., 1.);
                    assert!((shared - expected).abs() < 0.00005);
                }
            }
        }
    }
}
