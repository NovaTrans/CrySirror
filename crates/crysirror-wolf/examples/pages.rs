// SPDX-License-Identifier: MPL-2.0
//! Event pages of a map: graphic, conditions, movement, flags.
use crysirror_wolf::data::map::Map;
fn main() -> anyhow::Result<()> {
    let m = Map::parse(&std::fs::read(std::env::args().nth(1).unwrap())?)?;
    for e in &m.events {
        for (i, p) in e.pages.iter().enumerate() {
            println!("ev{} {:?} ({},{}) p{i} gfx {:?} dir{} fr{} op{} rm{} cond {:02x?} mv {:?} fl {:#x} route {} cmds {} feat {} shadow {} col {:?} pt {:?}", e.id, e.name, e.x, e.y, p.graphic, p.direction, p.frame, p.opacity, p.render_mode, p.conditions, p.movement, p.flags, p.route.commands.len(), p.commands.len(), p.features, p.shadow, p.collision, p.page_transfer);
            if std::env::args().nth(2).is_some_and(|id| id == e.id.to_string()) {
                for c in &p.commands {
                    println!("   {}{} {:?} {:?}", " ".repeat(c.indent as usize), c.code, c.args, c.strings);
                }
            }
        }
    }
    Ok(())
}
