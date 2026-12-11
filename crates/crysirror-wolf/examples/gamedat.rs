// SPDX-License-Identifier: MPL-2.0
//! Prints a Game.dat's settings.
use crysirror_wolf::data::game_dat::GameDat;
fn main() -> anyhow::Result<()> {
    let g = GameDat::parse(&std::fs::read(std::env::args().nth(1).unwrap())?)?;
    println!("title {:?} font {:?} subs {:?} party {:?}", g.title, g.font, g.sub_fonts, g.default_party_graphic);
    println!("settings {:?}", g.settings);
    println!("words {:?}", g.words);
    println!("size {} {} offsets {:?} tail {:02x?}", g.file_size, g.size2, g.offsets, g.tail);
    Ok(())
}
