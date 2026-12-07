// SPDX-License-Identifier: MPL-2.0
//! Built-in Windows Camera serialization in the 2017.4, 2018.2 and 2019.4
//! release profiles. SolidColor clears of the primary backbuffer are retained
//! rectangles in CrySirror's existing layer compositor.
use crate::{Reader, SerializedFile, class_id, player_scene::StartupScene};
use anyhow::{Context, Result, ensure};
use std::collections::HashMap;

struct Camera {
    owner: i64,
    enabled: bool,
    clear_flags: u32,
    color: [f32; 4],
    viewport: [f32; 4],
    depth: f32,
    primary: bool,
}
impl Camera {
    fn read(bytes: &[u8], physical_fields: usize) -> Result<Self> {
        let mut r = Reader::new(bytes);
        let owner = r.pptr64()?;
        ensure!(
            owner.file_id == 0 && !owner.is_null(),
            "invalid scene Camera owner"
        );
        let enabled = r.bool()?;
        r.align()?;
        let clear_flags = r.u32()?;
        ensure!(
            (1..=4).contains(&clear_flags),
            "unsupported Camera clear flags {clear_flags}"
        );
        let color = r.f32s::<4>()?;
        // Projection mode, optional gate fit, sensor size, lens shift and focal length.
        r.take(physical_fields)?;
        let viewport = r.f32s::<4>()?;
        r.take(3 * 4)?; // near, far, field of view
        r.bool()?; // orthographic
        r.align()?;
        r.f32()?; // orthographic size
        let depth = r.f32()?;
        r.take(8)?; // culling mask and rendering path
        let texture = r.pptr64()?;
        let display = r.i32()?;
        ensure!(
            color.iter().chain(&viewport).all(|v| v.is_finite()) && depth.is_finite(),
            "non-finite Camera clear geometry"
        );
        Ok(Self {
            owner: owner.path_id,
            enabled,
            clear_flags,
            color,
            viewport,
            depth,
            primary: texture.is_null() && display == 0,
        })
    }
}

/// Data for the visible display only; depth-only and nothing preserve earlier
/// camera colors. A skybox requires its material and is reported separately.
#[derive(Default)]
pub(super) struct DisplayClears {
    pub count: usize,
    pub skyboxes: usize,
    pub batch: Option<Vec<u8>>,
}
impl DisplayClears {
    pub fn read(level: &SerializedFile, scene: &StartupScene, canvas: [u32; 2]) -> Result<Self> {
        let infos = level
            .objects
            .iter()
            .filter(|o| o.class_id == class_id::CAMERA);
        if infos.clone().next().is_none() {
            return Ok(Self::default());
        }
        let mut cameras = Vec::new();
        let owners: HashMap<_, _> = scene.game_objects.iter().map(|o| (o.id, o)).collect();
        for entry in infos {
            let fields = match (level.format, level.unity_version.as_str()) {
                (17, "2017.4.24f1") => 0,
                (17, "2018.2.21f1") => 24,
                (21, "2019.4.9f1") => 28,
                _ => anyhow::bail!(
                    "unsupported serialized Camera layout {} (format {})",
                    level.unity_version,
                    level.format
                ),
            };
            ensure!(entry.size <= 512, "oversized Camera {}", entry.path_id);
            let camera = Camera::read(&level.bytes(entry)?, fields)
                .with_context(|| format!("Camera {}", entry.path_id))?;
            let owner = owners
                .get(&camera.owner)
                .context("Camera references unknown GameObject")?;
            ensure!(
                owner.components.contains(&entry.path_id),
                "Camera absent from its owning GameObject"
            );
            if camera.enabled && owner.active_in_hierarchy && camera.primary {
                ensure!(
                    cameras.len() < crysirror_scene::layer::MAX_LAYERS,
                    "too many active display cameras"
                );
                cameras.push(camera);
            }
        }
        if cameras.iter().any(|c| c.clear_flags == 1) {
            // With Skybox clear flags, Unity clears to the camera background
            // when neither its Skybox component nor RenderSettings has a material.
            let mut global = None;
            let mut overrides = std::collections::HashSet::new();
            for entry in &level.objects {
                match entry.class_id {
                    class_id::RENDER_SETTINGS => {
                        ensure!(
                            global.is_none() && entry.size <= 4096,
                            "invalid scene RenderSettings"
                        );
                        let bytes = level.bytes(entry)?;
                        let mut r = Reader::new(&bytes);
                        // The three release profiles share this prefix: fog
                        // settings, ambient colors/mode/intensity, subtractive shadow.
                        r.take(108)?;
                        global = Some(r.pptr64()?);
                    }
                    45 => {
                        // Skybox : Behaviour
                        ensure!(entry.size == 28, "invalid scene Skybox component");
                        let bytes = level.bytes(entry)?;
                        let mut r = Reader::new(&bytes);
                        let owner = r.pptr64()?;
                        let enabled = r.bool()?;
                        r.align()?;
                        let material = r.pptr64()?;
                        let go = owners.get(&owner.path_id).context("Skybox owner missing")?;
                        ensure!(
                            owner.file_id == 0 && go.components.contains(&entry.path_id),
                            "Skybox ownership mismatch"
                        );
                        if enabled && !material.is_null() {
                            overrides.insert(owner.path_id);
                        }
                    }
                    _ => (),
                }
            }
            if global.is_some_and(|material| material.is_null()) {
                for cam in &mut cameras {
                    if cam.clear_flags == 1 && !overrides.contains(&cam.owner) {
                        cam.clear_flags = 2;
                    }
                }
            }
        }
        Self::compose(cameras, canvas)
    }

    fn compose(mut cameras: Vec<Camera>, [width, height]: [u32; 2]) -> Result<Self> {
        cameras.sort_by(|a, b| a.depth.total_cmp(&b.depth));
        let mut out = Self::default();
        let mut layers = Vec::new();
        for camera in cameras {
            match camera.clear_flags {
                1 => {
                    out.skyboxes += 1;
                    continue;
                }
                2 => (),
                _ => continue,
            }
            let [x, y, w, h] = camera.viewport;
            let edge = |v: f32, size: u32| v.clamp(0., 1.) * size as f32;
            let x0 = edge(x, width);
            let x1 = edge(x + w, width);
            let y0 = edge(1. - (y + h), height);
            let y1 = edge(1. - y, height);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let mut color = camera.color.map(|v| (255. * v.clamp(0., 1.)).round() as u8);
            // Display backbuffer clears replace RGB, including colors authored
            // with alpha zero. No render-texture alpha is represented here.
            color[3] = 255;
            let id = layers.len() as u32 + 1;
            layers.push(serde_json::json!({"op":"put","layer":{"id":id,"order":[-10000,id],"rect":[x0,y0,x1-x0,y1-y0],"paint":{"kind":"solid","color":color}}}));
        }
        out.count = layers.len();
        if !layers.is_empty() {
            out.batch = Some(serde_json::to_vec(&serde_json::json!({"layers":layers}))?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::{service::MemoryAssetReader, state::ClientId};
    use crysirror_scene::{EngineSystems, ServiceBatch, layer::Paint};
    use std::{fs, path::PathBuf, sync::Arc};

    #[test]
    fn ordered_display_clears_flip_and_clip_unity_viewports() -> Result<()> {
        let camera = |clear_flags, depth, color, viewport| Camera {
            owner: 1,
            enabled: true,
            primary: true,
            clear_flags,
            depth,
            color,
            viewport,
        };
        let clears = DisplayClears::compose(
            vec![
                camera(2, 7., [0., 1., 0., 0.], [-0.1, 0.5, 0.6, 0.75]),
                camera(3, 8., [1.; 4], [0., 0., 1., 1.]),
                camera(2, -3., [1., 0., 0., 1.], [0., 0., 1., 1.]),
            ],
            [100, 80],
        )?;
        let batch: ServiceBatch =
            serde_json::from_slice(clears.batch.as_deref().context("missing clears")?)?;
        let mut systems = EngineSystems::default();
        let owner = ClientId(1);
        systems.submit(owner, &batch)?;
        let base = systems.layers.get(owner, 1).context("base layer")?;
        let inset = systems.layers.get(owner, 2).context("inset layer")?;
        assert_eq!(clears.count, 2);
        assert_eq!(base.rect, [0., 0., 100., 80.]);
        assert_eq!(inset.rect, [0., 0., 50., 40.]);
        assert!(base.order < inset.order);
        assert!(matches!(
            base.paint,
            Paint::Solid {
                color: [255, 0, 0, 255]
            }
        ));
        assert!(matches!(
            inset.paint,
            Paint::Solid {
                color: [0, 255, 0, 255]
            }
        ));
        Ok(())
    }

    #[test]
    #[ignore = "set UNITY_FIXTURE_DOWNLOADS to the directory containing the installed Windows players"]
    fn installed_cameras_match_their_three_native_layouts() -> Result<()> {
        let root = PathBuf::from(
            std::env::var_os("UNITY_FIXTURE_DOWNLOADS").context("UNITY_FIXTURE_DOWNLOADS")?,
        );
        // EmotionCreators level10 renders to an external texture; KKS level3
        // has a primary clear with alpha zero. AI's level7 camera clears black.
        let cases = [
            (
                "game-illusion-Emotion-Creators/EmotionCreators_Data/level10",
                362,
                0,
                24,
                false,
                0.,
                [0.8014706, 0.85212976, 1., 1.],
            ),
            (
                "game-illusion-AI-Syoujyo/AI-Syoujyo_Data/level7",
                11,
                24,
                8,
                true,
                0.,
                [0., 0., 0., 1.],
            ),
            (
                "game-illusion-Koikatsu-Sunshine/KoikatsuSunshine_Data/level3",
                16145,
                28,
                481,
                true,
                -30.,
                [0.32413816, 1., 0., 0.],
            ),
        ];
        for (name, id, physical, owner, primary, depth, color) in cases {
            let file = SerializedFile::open(Arc::new(MemoryAssetReader(
                fs::read(root.join(name))?.into(),
            )))?;
            let entry = file.object(id).context("missing original Camera")?;
            assert_eq!(entry.class_id, class_id::CAMERA);
            let cam = Camera::read(&file.bytes(entry)?, physical)?;
            assert!(cam.enabled);
            assert_eq!(cam.owner, owner);
            assert_eq!(cam.primary, primary);
            assert_eq!(cam.clear_flags, 2);
            assert_eq!(cam.depth, depth);
            assert_eq!(cam.color, color);
            assert_eq!(cam.viewport, [0., 0., 1., 1.]);
        }
        Ok(())
    }
}
