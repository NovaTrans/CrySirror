// SPDX-License-Identifier: MPL-2.0
//! Command usage of a game's data: code, argument and string count shapes.
//!
//!     cargo run --release -p crysirror-wolf --example survey -- <Data folder>...
use crysirror_wolf::data::{command::Command, common_event::CommonEvents, map::Map};
use std::collections::BTreeMap;

fn main() -> anyhow::Result<()> {
    let mut uses: BTreeMap<u32, (usize, BTreeMap<(usize, usize), usize>)> = BTreeMap::new();
    let mut routes: BTreeMap<u8, usize> = BTreeMap::new();
    let mut add = |c: &Command| {
        let e = uses.entry(c.code).or_default();
        e.0 += 1;
        *e.1.entry((c.args.len(), c.strings.len())).or_default() += 1;
        if let Some((_, r)) = &c.movement {
            for s in &r.commands {
                *routes.entry(s.code).or_default() += 1;
            }
        }
    };
    for root in std::env::args().skip(1) {
        let root = std::path::Path::new(&root);
        for e in CommonEvents::parse(&std::fs::read(root.join("BasicData/CommonEvent.dat"))?)?.events {
            e.commands.iter().for_each(&mut add);
        }
        for f in std::fs::read_dir(root.join("MapData"))? {
            let m = Map::parse(&std::fs::read(f?.path())?)?;
            for ev in &m.events {
                for p in &ev.pages {
                    p.commands.iter().for_each(&mut add);
                }
            }
        }
    }
    for (code, (n, shapes)) in &uses {
        println!("{code:5} {n:6} {shapes:?}");
    }
    println!("route codes {routes:?}");
    Ok(())
}
