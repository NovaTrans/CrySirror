// SPDX-License-Identifier: MPL-2.0
//! Distinct tile values per layer of a map.
use crysirror_wolf::data::map::Map;
fn main() -> anyhow::Result<()> {
    let m = Map::parse(&std::fs::read(std::env::args().nth(1).unwrap())?)?;
    println!("{}x{} tileset {} layers {}", m.width, m.height, m.tileset, m.layer_count);
    for l in 0..m.layer_count {
        let mut v: Vec<u32> = (0..m.width).flat_map(|x| (0..m.height).map(move |y| (x, y))).map(|(x, y)| m.tile(l, x, y)).collect();
        v.sort();
        v.dedup();
        println!("layer {l}: {} distinct: {:?}", v.len(), &v[..v.len().min(60)]);
    }
    for l in 0..m.layer_count {
        println!("layer {l}:");
        for y in 0..m.height {
            let row: String = (0..m.width).map(|x| match m.tile(l, x, y) { 0 => '.', v if v >= 100_000 => char::from(b'a' + (v / 100_000) as u8 - 1), _ => '#' }).collect();
            println!("  {row}");
        }
    }
    for l in 0..m.layer_count {
        println!("layer {l} row 10: {:?}", (0..m.width).map(|x| m.tile(l, x, 10)).collect::<Vec<_>>());
    }
    println!("row0 layer0: {:?}", (0..m.width.min(20)).map(|x| m.tile(0, x, 0)).collect::<Vec<_>>());
    Ok(())
}
