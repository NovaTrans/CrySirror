// SPDX-License-Identifier: MPL-2.0
//! Prints the per-frame renderer parameters of an effect in the text format
//! of the local reference harness: `efk_dump <file> <frames>`. `EFK_MUSL`
//! seeds plays from musl's `rand()`; `EFK_V152` follows the 1.52 runtime and
//! omits the 1.6 sprite fields (flipbook rate, alpha threshold).
use crysirror_effekseer::Effect;
use crysirror_effekseer::manager::{LoadedEffect, Manager, Runtime, SeedSource};
use std::sync::Arc;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let v152 = std::env::var_os("EFK_V152").is_some();
    // `EFK_LH` plays in the left-handed system.
    let coordinate = if std::env::var_os("EFK_LH").is_some() { crysirror_effekseer::coordinate::CoordinateSystem::Lh } else { crysirror_effekseer::coordinate::CoordinateSystem::Rh };
    let data = std::fs::read(&args[1])?;
    let effect = if v152 { Effect::load_up_to(&data, 1.0, 1500)? } else { Effect::load(&data, 1.0)? };
    let frames: i32 = args.get(2).map_or(Ok(60), |s| s.parse())?;
    let mut m = Manager::new(4000);
    m.set_coordinate_system(coordinate);
    if std::env::var_os("EFK_MUSL").is_some() {
        m.set_seed_source(SeedSource::Musl, 0);
    }
    if v152 {
        m.set_runtime(Runtime::V152);
    }
    let h = m.play(Arc::new(LoadedEffect::with_coordinate_system(effect, coordinate)), glam::Vec3::ZERO, 0);
    for i in 0..frames {
        m.update(1.0);
        println!("F {i} {}", m.instance_count(h));
        let text = m.debug_draw_text(h);
        for line in text.lines() {
            // The 1.52 harness prints no flipbook rate or alpha threshold.
            if v152 && line.starts_with('S') {
                println!("{}", line.rsplitn(3, ' ').nth(2).unwrap_or(line));
            } else {
                println!("{line}");
            }
        }
        if !m.exists(h) {
            break;
        }
    }
    Ok(())
}
