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
}
fn layer(d: &Draw, path: &str) -> Value {
    let mut value = json!({"id":d.id,"rect":d.rect,"uv":d.uv,"order":d.order,"opacity":d.opacity,"paint":{"kind":"image","asset":path}});
    if let Some(fields) = d.style.as_ref().and_then(Value::as_object) {
        for (k, v) in fields {
            value[k] = v.clone();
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
            for d in frame.draws {
                if let std::collections::btree_map::Entry::Vacant(e) = paths.entry(d.bitmap) {
                    let scratch = 0x8000_0000 | d.bitmap;
                    let image = h.publish_image_resource(client, scratch, d.pixels.clone())?;
                    e.insert(image.path.relative().to_owned());
                }
                ops.push(json!({"op":"put","layer":layer(&d, &paths[&d.bitmap])}));
            }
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
        for d in frame.draws {
            keep.insert(d.bitmap);
            if self
                .images
                .get(&d.bitmap)
                .is_none_or(|(v, _)| *v != d.version)
            {
                let image = h.publish_image_resource(client, d.bitmap, d.pixels.clone())?;
                let path = image.path.relative().to_owned();
                if let Some((_, old)) = self.images.insert(d.bitmap, (d.version, path.clone()))
                    && old != path
                {
                    retired.push(old);
                }
            }
            let layer = layer(&d, &self.images[&d.bitmap].1);
            if self.layers.get(&d.id) != Some(&layer) {
                ops.push(json!({"op":"put","layer":layer}));
            }
            current.insert(d.id, layer);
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
