// SPDX-License-Identifier: MPL-2.0
//! Distinct tile flag values per tileset.
use crysirror_wolf::data::tileset::Tilesets;
fn main() -> anyhow::Result<()> {
    let t = Tilesets::parse(&std::fs::read(std::env::args().nth(1).unwrap())?)?;
    for s in &t.sets {
        let mut c = std::collections::BTreeMap::new();
        for f in &s.flags {
            *c.entry(*f).or_insert(0) += 1;
        }
        println!("{} base {:?} autos {:?}: {:x?}", s.name, s.base, s.autotiles, c);
    }
    Ok(())
}
