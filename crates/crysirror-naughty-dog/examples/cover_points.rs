// SPDX-License-Identifier: MPL-2.0
//! List usable retail cover anchors, for pairing input replays with the camera/controller.
use anyhow::Result;
use crysirror_core::service::MemoryAssetReader;
use crysirror_naughty_dog::{collision, mesh::Loaded, nav};
fn main() -> Result<()> {
    for f in std::env::args().skip(1) {
        let p=Loaded::read(&MemoryAssetReader(std::fs::read(&f)?.into()),1<<30)?;
        for c in collision::level_object(&p)?.features.corners.iter().filter_map(nav::cover).filter(|c|c.player) {
            println!("{f} {} {:.4} {:.4} {:.4} {:.4} {:.4}",c.kind,c.position.x,c.position.y,c.position.z,c.direction.x,c.direction.z);
        }
    }
    Ok(())
}
