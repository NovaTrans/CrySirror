// SPDX-License-Identifier: MPL-2.0
//! Common events: id, name, condition fields, argument settings; with an id, its commands.
use crysirror_wolf::data::common_event::CommonEvents;
fn main() -> anyhow::Result<()> {
    let ce = CommonEvents::parse(&std::fs::read(std::env::args().nth(1).unwrap())?)?;
    let only = std::env::args().nth(2).map(|s| s.parse::<u32>().unwrap());
    for e in &ce.events {
        if only.is_some_and(|o| o != e.id) {
            continue;
        }
        if e.commands.len() <= 1 && only.is_none() {
            continue;
        }
        println!("{} {:?} trig {:#x} var {} val {} n {}/{} args {:?} flags {:?} block {:02x?} ret {:?} tail {:?} cmds {}", e.id, e.name, e.trigger, e.variable, e.value, e.int_args, e.string_args, e.arg_names, e.arg_flags, e.arg_block, e.return_name, e.tail, e.commands.len());
        if only.is_some() {
            for c in &e.commands {
                println!("   {}{} {:?} {:?}", " ".repeat(c.indent as usize), c.code, c.args, c.strings);
            }
        }
    }
    Ok(())
}
