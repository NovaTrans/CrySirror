// SPDX-License-Identifier: MPL-2.0
//! Compares stored autotile values with the recomputed ones (one map).
//!
//! cargo run --release -p crysirror-wolf --example autotile_diff -- MAP.mps
use crysirror_wolf::data::map::Map;
fn main() -> anyhow::Result<()> {
    let map = Map::parse(&std::fs::read(std::env::args().nth(1).unwrap())?)?;
    let mut kinds = std::collections::BTreeMap::new();
    let mut shown = 0;
    for layer in 0..map.layer_count {
        for y in 0..map.height as i32 {
            for x in 0..map.width as i32 {
                let stored = map.tile(layer, x as u32, y as u32);
                if let Some(v) = crysirror_wolf::game::autotile_value(&map, layer, x, y)
                    && v != stored
                {
                    *kinds.entry((stored % 100_000, v % 100_000)).or_insert(0) += 1;
                    if shown < 6 {
                        shown += 1;
                        let around: Vec<Vec<u32>> = (-1..=1).map(|dy| (-1..=1).map(|dx| map.tile(layer, (x + dx).max(0) as u32, (y + dy).max(0) as u32)).collect()).collect();
                        println!("L{layer} ({x},{y}) stored {stored} computed {v} around {around:?}");
                    }
                }
            }
        }
    }
    for (k, n) in kinds.iter().take(30) {
        println!("{k:?} x{n}");
    }
    Ok(())
}
