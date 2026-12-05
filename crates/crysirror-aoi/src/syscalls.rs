//! Decode one Aoi image and prepare the shared scene command for it.
//!
//! The adapter owns no decoder: [`crate::media::load_image`] dispatches to the
//! shared `aoi/iph`/`aoi/agf` decoders in `crysirror-formats-arc`. This module
//! only resolves the asset through the mount and reports what the shared
//! decoder produced, so a draw syscall can be checked without a GPU.
//!
//! Native position/size operands are *not* interpreted yet: `0x52` passes
//! three integers whose meaning is not established (see `docs/native-api/aoi.md`),
//! so they are recorded verbatim and the surface extent comes from the decoder.

use anyhow::Result;
use crysirror_core::path::{Mount as Capability, VfsPath};
use crysirror_core::state::{Color, Rect, Sprite, Visual, VisualNode};

use crate::archive::Mount;

/// One observed image draw, with the decoded extent for evidence.
#[derive(Clone, Debug)]
pub struct DrawCall {
    pub asset: String,
    /// Raw native operands, meaning unestablished.
    pub args: [i32; 3],
    pub width: u32,
    pub height: u32,
    /// Distinct RGBA values in the decoded surface (bounded sample).
    pub colours: usize,
}

impl DrawCall {
    /// Shared scene command for this draw.
    pub fn command(&self, z: i32) -> VisualNode {
        VisualNode {
            z,
            visual: Visual::Sprite(Sprite {
                asset: VfsPath::new(Capability::Asset, &self.asset)
                    .expect("decoded asset name is a valid capability path"),
                bounds: Rect {
                    x: 0,
                    y: 0,
                    width: self.width,
                    height: self.height,
                },
                tint: Color([255, 255, 255, 255]),
            }),
        }
    }
}

/// Decode `asset` through the shared image decoders behind [`crate::media`].
///
/// Fails visibly when the entry is missing, larger than the mount limit or not
/// an image this profile's shared decoders understand.
pub fn draw_image(mount: &Mount, asset: &str, args: [i32; 3]) -> Result<DrawCall> {
    let bytes = mount.read(asset)?;
    let surface = crate::media::load_image(asset, &bytes)?;
    let colours = distinct_colours(&surface);
    Ok(DrawCall {
        asset: asset.to_string(),
        args,
        width: surface.width,
        height: surface.height,
        colours,
    })
}

/// Number of distinct RGBA values, capped so a huge surface stays bounded.
fn distinct_colours(surface: &crysirror_image::ImageSurface) -> usize {
    let mut seen: Vec<u32> = Vec::new();
    for pixel in surface.rgba.chunks_exact(4) {
        let value = u32::from_le_bytes([pixel[0], pixel[1], pixel[2], pixel[3]]);
        if !seen.contains(&value) {
            seen.push(value);
            if seen.len() > 64 {
                break;
            }
        }
    }
    seen.len()
}
