//! The native task layer above the scripts: `GameStart` and `Title`.
//!
//! SP.1 established that the title frame is **not** a script draw: `0x409d32`
//! calls `_AgsTaskAllocChild@20(work, "Title", 0x60, 0x409d74, &out)` and the
//! title images live in that routine's literal pool (`0x469b4`–`0x46b44`),
//! which no script string heap references. This module reproduces the two
//! native tasks that a boot needs, in the order the binary starts them:
//!
//! 1. `GameStart` — `0x422ce0` allocates the task and `0x422d72` calls
//!    `0x402334(work, "pro.box", 0, 0)`, so [`game_start`] opens
//!    `pro.box/pro00.txt` through the same mount a script call uses;
//! 2. `Title` — `0x409d74` deletes a territory and asks for transition `0xb`,
//!    and the task body loads the `tit_*`/`logoani.iph` entries from the
//!    literal pool. [`boot_title`] draws the first entry the copy carries
//!    through the shared `aoi/iph` decoder and hands the presenter one
//!    `PutVisual`, which is the smallest honest reproduction: the exact draw
//!    order inside `0x409d74` is not established, so nothing beyond "the first
//!    present title entry" is claimed.

use anyhow::{Context, Result, bail};
use crysirror_core::path::{Mount as Capability, VfsPath};
use crysirror_core::service::HostServices;
use crysirror_core::state::{ClientId, Color, Command, Rect, Sprite, Visual, VisualNode};

use crate::archive::{Mount, Script};

/// Title-task entries, in literal-pool order (`0x469b4`–`0x46b44`).
pub const TITLE_ENTRIES: [&str; 29] = [
    "tit_a00.iph",
    "tit_a01.iph",
    "tit_a02.iph",
    "tit_a03.iph",
    "tit_a04.iph",
    "tit_a05.iph",
    "tit_b00.iph",
    "tit_b01.iph",
    "tit_b02.iph",
    "tit_b03.iph",
    "tit_b04.iph",
    "tit_b05.iph",
    "tit_b06.iph",
    "tit_b07.iph",
    "tit_b08.iph",
    "tit_b09.iph",
    "tit_b10.iph",
    "tit_b11.iph",
    "tit_b12.iph",
    "tit_b13.iph",
    "tit_b14.iph",
    "tit_b15.iph",
    "tit_b16.iph",
    "tit_b17.iph",
    "tit_b18.iph",
    "tit_b19.iph",
    "tit_b20.iph",
    "tit_b21.iph",
    "logoani.iph",
];

/// Container and entry the `GameStart` task opens (`0x422d72`).
pub const BOOT_CONTAINER: &str = "pro.box";
pub const BOOT_ENTRY: &str = "pro00.txt";

/// One drawn title frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TitleFrame {
    pub entry: String,
    pub width: u32,
    pub height: u32,
}

/// `GameStart`: the script `0x422ce0` allocates the task for.
pub fn game_start(mount: &Mount) -> Result<Script> {
    mount.script(BOOT_CONTAINER, BOOT_ENTRY)
}

/// `Title`: draw the first present title entry through the shared decoder.
///
/// Fails by name when the copy carries none of the literal-pool entries, so a
/// missing title is never reported as a drawn one.
pub fn boot_title(
    mount: &Mount,
    host: &mut dyn HostServices,
    client: ClientId,
) -> Result<TitleFrame> {
    let mut missing = Vec::new();
    for entry in TITLE_ENTRIES {
        let bytes = match mount.read(entry) {
            Ok(bytes) => bytes,
            Err(_) => {
                missing.push(entry);
                continue;
            }
        };
        let surface = crate::media::load_image(entry, &bytes)
            .with_context(|| format!("title entry {entry}"))?;
        let node = VisualNode {
            z: 0,
            visual: Visual::Sprite(Sprite {
                asset: VfsPath::new(Capability::Asset, entry)
                    .expect("title entry name is a valid capability path"),
                bounds: Rect {
                    x: 0,
                    y: 0,
                    width: surface.width,
                    height: surface.height,
                },
                tint: Color([255, 255, 255, 255]),
            }),
        };
        host.submit(client, &[Command::PutVisual { id: 1, node }])?;
        return Ok(TitleFrame {
            entry: entry.to_string(),
            width: surface.width,
            height: surface.height,
        });
    }
    bail!(
        "the title task found none of its {} literal-pool entries (first: {})",
        TITLE_ENTRIES.len(),
        missing.first().copied().unwrap_or("none")
    )
}
